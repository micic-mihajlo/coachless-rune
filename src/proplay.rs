//! Worlds series with their replays, and the 100 games ladder. Fetching blocks on the network and
//! runs on a worker thread.
//!
//! Coachless publishes Worlds as static files next to its site: one index, one file of
//! highlights, and one replay per game. Every probability in them is the blue side's.

use std::collections::HashMap;
use std::sync::Arc;
use std::thread;

use serde_json::Value;

use crate::account::Account;
use crate::api::{ApiError, OFFLINE, array, fetch, float, get, ids, int, string};
use crate::assets::WORLDS_DATA;
use crate::coachless::Role;

/// `[milliseconds, value]` points in time order.
pub type Curve = Arc<[[f32; 2]]>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Blue,
    Red,
}

impl Side {
    fn parse(team: &Value) -> Side {
        if int(team) == 200 { Side::Red } else { Side::Blue }
    }

    pub fn other(self) -> Side {
        match self {
            Side::Blue => Side::Red,
            Side::Red => Side::Blue,
        }
    }

    /// This side's share of a blue side probability.
    pub fn chance(self, blue: f32) -> f32 {
        match self {
            Side::Blue => blue,
            Side::Red => 1.0 - blue,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Worlds overview
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct GameInfo {
    pub series: String,
    pub number: i64,
    pub blue: String,
    pub red: String,
    pub winner: Side,
}

impl GameInfo {
    fn parse(v: &Value) -> GameInfo {
        GameInfo {
            series: string(&v["seriesId"]),
            number: int(&v["gameNumber"]),
            blue: string(&v["blueTeam"]),
            red: string(&v["redTeam"]),
            winner: Side::parse(&v["winner"]),
        }
    }

    pub fn team(&self, side: Side) -> &str {
        match side {
            Side::Blue => &self.blue,
            Side::Red => &self.red,
        }
    }
}

pub struct Game {
    pub info: GameInfo,
    pub duration: i64,
    /// Blue side's chance from the power rankings alone.
    pub before_draft: f32,
    /// Blue side's chance once both teams have picked.
    pub after_draft: f32,
    blue_champions: Vec<i64>,
    red_champions: Vec<i64>,
}

impl Game {
    pub fn champions(&self, side: Side) -> &[i64] {
        match side {
            Side::Blue => &self.blue_champions,
            Side::Red => &self.red_champions,
        }
    }
}

pub struct Series {
    pub id: String,
    pub best_of: i64,
    pub started: i64,
    pub teams: [String; 2],
    pub score: [i64; 2],
    pub games: Vec<Game>,
}

/// A stretch of a game that moved the win probability a lot.
pub struct Swing {
    pub game: GameInfo,
    /// `early`, `mid` or `late`.
    pub phase: String,
    pub start: i64,
    pub end: i64,
    /// Where the change starts on the curve, which can be before the first kill.
    pub band_start: f32,
    /// The side that gained, and its chance before and after.
    pub side: Side,
    pub before: f32,
    pub after: f32,
    pub player: String,
    pub champion: i64,
    pub kills: i64,
    pub deaths: i64,
    /// `dragon`, `2 towers`.
    pub objectives: Vec<String>,
    pub curve: Curve,
}

pub struct Comeback {
    pub game: GameInfo,
    pub at: i64,
    /// The winner's lowest chance.
    pub low: f32,
    pub curve: Curve,
}

pub struct StarPlayer {
    pub name: String,
    pub team: String,
    pub role: Role,
    pub games: i64,
    pub wins: i64,
    pub losses: i64,
    pub champion: i64,
    pub impact: f32,
}

pub struct Worlds {
    pub series: Vec<Series>,
    /// Team name to logo address.
    pub logos: HashMap<String, String>,
    pub swings: Vec<Swing>,
    pub comebacks: Vec<Comeback>,
    pub players: Vec<StarPlayer>,
}

pub fn fetch_worlds() -> Result<Worlds, String> {
    let [index, highlights, logos] = thread::scope(|s| {
        ["index.json", "highlights.json", "logos/logos.json"]
            .map(|file| s.spawn(move || worlds_file(file)))
            .map(crate::api::joined)
    });
    Ok(parse_worlds(&index?, &highlights?, &logos?))
}

fn worlds_file(path: &str) -> Result<Value, String> {
    get(&format!("{WORLDS_DATA}{path}")).map_err(|_| OFFLINE.into())
}

pub fn parse_worlds(index: &Value, highlights: &Value, logos: &Value) -> Worlds {
    let curves: HashMap<&str, Curve> = highlights["curves"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(file, points)| (file.as_str(), parse_curve(points)))
        .collect();
    let curve = |v: &Value| {
        let file = v["game"]["file"].as_str().unwrap_or_default();
        curves.get(file).filter(|c| c.len() > 1).cloned()
    };
    Worlds {
        series: array(index).iter().map(parse_series).collect(),
        logos: logos
            .as_object()
            .into_iter()
            .flatten()
            .map(|(team, file)| {
                (team.clone(), format!("{WORLDS_DATA}logos/{}", file.as_str().unwrap_or_default()))
            })
            .collect(),
        swings: array(&highlights["swings"])
            .iter()
            .filter_map(|v| Some(parse_swing(v, curve(v)?)))
            .collect(),
        comebacks: array(&highlights["comebacks"])
            .iter()
            .filter_map(|v| {
                Some(Comeback {
                    game: GameInfo::parse(&v["game"]),
                    at: int(&v["timestamp"]),
                    low: float(&v["winnerWinProb"]) as f32,
                    curve: curve(v)?,
                })
            })
            .collect(),
        players: array(&highlights["leaderboard"])
            .iter()
            .map(|v| StarPlayer {
                name: string(&v["name"]),
                team: string(&v["team"]),
                role: Role::from_api_id(int(&v["role"])),
                games: int(&v["games"]),
                wins: int(&v["wins"]),
                losses: int(&v["losses"]),
                champion: int(&v["mostPlayedChampionId"]),
                impact: float(&v["contributionPerGame"]) as f32,
            })
            .collect(),
    }
}

fn parse_curve(points: &Value) -> Curve {
    array(points)
        .iter()
        .map(|p| [float(&p[0]) as f32, float(&p[1]) as f32])
        .collect()
}

fn parse_series(v: &Value) -> Series {
    Series {
        id: string(&v["seriesId"]),
        best_of: int(&v["bestOf"]),
        started: epoch_ms(&v["startedAt"]),
        teams: [0, 1].map(|i| string(&v["teams"][i])),
        score: [0, 1].map(|i| int(&v["score"][i])),
        games: array(&v["games"])
            .iter()
            .map(|g| Game {
                info: GameInfo::parse(g),
                duration: int(&g["durationMs"]),
                before_draft: float(&g["beforeDraftBlueWinProb"]) as f32,
                after_draft: float(&g["preGameBlueWinProb"]) as f32,
                blue_champions: ids(&g["blueChampionIds"]),
                red_champions: ids(&g["redChampionIds"]),
            })
            .collect(),
    }
}

fn parse_swing(v: &Value, curve: Curve) -> Swing {
    let side = Side::parse(&v["gainTeam"]);
    let blue_before = float(&v["blueWinProbBefore"]) as f32;
    let start = int(&v["startTimestamp"]);
    let (blue, red) = (int(&v["blueKills"]), int(&v["redKills"]));
    let (kills, deaths) = if side == Side::Blue { (blue, red) } else { (red, blue) };
    let mut taken: Vec<(String, usize)> = Vec::new();
    for o in array(&v["objectives"]).iter().filter(|o| Side::parse(&o["team"]) == side) {
        let name = string(&o["name"]).to_lowercase();
        match taken.iter_mut().find(|(n, _)| *n == name) {
            Some((_, n)) => *n += 1,
            None => taken.push((name, 1)),
        }
    }
    Swing {
        game: GameInfo::parse(&v["game"]),
        phase: string(&v["phase"]),
        start,
        end: int(&v["endTimestamp"]),
        band_start: curve
            .iter()
            .rev()
            .find(|p| p[0] <= start as f32 && (p[1] - blue_before).abs() < 0.002)
            .map_or(start as f32, |p| p[0]),
        side,
        before: side.chance(blue_before),
        after: side.chance(float(&v["blueWinProbAfter"]) as f32),
        player: string(&v["carry"]["name"]),
        champion: int(&v["carry"]["championId"]),
        kills,
        deaths,
        objectives: taken
            .into_iter()
            .map(|(name, n)| if n > 1 { format!("{n} {name}s") } else { name })
            .collect(),
        curve,
    }
}

/// The short name on a team's jersey, or the full one when it has none.
pub fn team_tag(team: &str) -> &str {
    match team {
        "Karmine Corp" => "KC",
        "Cloud9 Kia" => "C9",
        "MVK Esports" => "MVK",
        "FURIA" => "FUR",
        "Invictus Gaming" => "IG",
        "Gen.G Esports" => "GEN",
        "TOP ESPORTS" => "TES",
        "Hanwha Life Esports" => "HLE",
        "Movistar KOI" => "MKOI",
        "BILIBILI GAMING" => "BLG",
        "Anyone's Legend" => "AL",
        "Dplus KIA" => "DK",
        "G2 Esports" => "G2",
        "Team Liquid Alienware" => "TL",
        "CTBC Flying Oyster" => "CFO",
        "Team Secret Whales" => "TSW",
        other => other,
    }
}

/// Milliseconds since 1970 for `2026-11-14T19:53:19.8Z`, to the second. 0 when unreadable.
pub fn epoch_ms(iso: &Value) -> i64 {
    let parse = |iso: &str| {
        let n = |from: usize, to: usize| iso.get(from..to)?.parse::<i64>().ok();
        let (year, month, day) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
        let (hour, minute, second) = (n(11, 13)?, n(14, 16)?, n(17, 19)?);
        // Days since 1970, counting years from March so the leap day comes last.
        let year = year - i64::from(month <= 2);
        let (era, year_of_era) = (year.div_euclid(400), year.rem_euclid(400));
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        let days = era * 146_097 + day_of_era - 719_468;
        Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000)
    };
    iso.as_str().and_then(parse).unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// One game
// ---------------------------------------------------------------------------------------------

pub struct Player {
    pub name: String,
    pub side: Side,
    pub role: Role,
    pub champion: i64,
    /// Win probability this player has added or lost so far.
    pub impact: Curve,
}

pub struct Pick {
    pub number: usize,
    pub side: Side,
    pub champion: i64,
    pub player: Option<usize>,
    /// Change in the picking team's own chance.
    pub gain: f32,
}

pub struct Moment {
    pub label: String,
    pub start: i64,
    pub end: i64,
    /// Blue side's chance once it was over.
    pub after: f32,
    pub side: Side,
    pub gain: f32,
}

pub enum Act {
    /// `killer` is `None` for an execution. The numbers index [`Replay::players`].
    Kill { killer: Option<usize>, victim: usize, assists: usize },
    Objective(String),
    Item { player: usize, item: i64 },
}

pub struct Event {
    pub at: i64,
    pub side: Side,
    pub act: Act,
    /// Who gained win probability, and how much. `None` for items.
    pub gain: Option<(Side, f32)>,
    /// Each involved player's part of it.
    pub shares: Vec<(usize, f32)>,
}

pub struct Standing {
    pub kills: i64,
    pub deaths: i64,
    pub assists: i64,
    pub cs: i64,
    pub gold: i64,
    pub level: i64,
    pub items: [i64; 6],
    /// When a dead player returns.
    pub respawn: Option<i64>,
    /// Map position from the bottom left corner, 0 to 1.
    pub place: [f32; 2],
    pub impact: f32,
}

#[derive(Default)]
pub struct Totals {
    pub kills: i64,
    pub gold: i64,
    pub towers: i64,
    pub dragons: i64,
    pub barons: i64,
    pub grubs: i64,
}

/// The state of the game from `at` until the next frame.
pub struct Frame {
    pub at: i64,
    /// In the order of [`Replay::players`].
    pub players: Vec<Standing>,
    blue: Totals,
    red: Totals,
}

impl Frame {
    pub fn totals(&self, side: Side) -> &Totals {
        match side {
            Side::Blue => &self.blue,
            Side::Red => &self.red,
        }
    }
}

pub struct Replay {
    pub info: GameInfo,
    pub best_of: i64,
    pub started: i64,
    pub duration: i64,
    pub before_draft: f32,
    pub after_draft: f32,
    pub best_player: String,
    pub best_champion: i64,
    pub best_impact: f32,
    pub vod: Option<String>,
    /// Blue side first, each side from top to support.
    pub players: Vec<Player>,
    pub picks: Vec<Pick>,
    pub bans: Vec<(Side, i64)>,
    pub moments: Vec<Moment>,
    pub events: Vec<Event>,
    /// Never empty.
    pub frames: Vec<Frame>,
    pub curve: Curve,
}

impl Replay {
    pub fn frame_at(&self, at: i64) -> &Frame {
        let next = self.frames.partition_point(|f| f.at <= at);
        &self.frames[next.saturating_sub(1)]
    }

    pub fn biggest_moment(&self) -> Option<usize> {
        (0..self.moments.len()).max_by(|&a, &b| self.moments[a].gain.total_cmp(&self.moments[b].gain))
    }
}

pub fn fetch_replay(series: &str, number: i64) -> Result<Replay, String> {
    let data = worlds_file(&format!("{series}_g{number}.json"))?;
    parse_replay(&data).ok_or_else(|| "Coachless has no replay for this game.".into())
}

/// Riot's map coordinates at the far corner of Summoner's Rift.
const MAP_CORNER: [f32; 2] = [14_820.0, 14_881.0];

pub fn parse_replay(data: &Value) -> Option<Replay> {
    let game = &data["worlds"];
    let states = array(&data["analysis"]["gameStates"]);
    let mut roster: Vec<&Value> = array(&game["players"]).iter().collect();
    if states.is_empty() || roster.is_empty() {
        return None;
    }
    roster.sort_by_key(|p| (int(&p["team"]), int(&p["role"])));
    let seats: Vec<i64> = roster.iter().map(|p| int(&p["participantId"])).collect();
    let sides: Vec<Side> = roster.iter().map(|p| Side::parse(&p["team"])).collect();
    let seat = |id: &Value| seats.iter().position(|s| Some(*s) == id.as_i64());

    let frames: Vec<Frame> = states.iter().map(|state| parse_frame(state, &seats, &sides)).collect();
    let players = roster
        .iter()
        .enumerate()
        .map(|(i, p)| Player {
            name: string(&p["name"]),
            side: sides[i],
            role: Role::from_api_id(int(&p["role"])),
            champion: int(&p["championId"]),
            impact: frames.iter().map(|f| [f.at as f32, f.players[i].impact]).collect(),
        })
        .collect();

    let picks = array(&game["draft"])
        .iter()
        .filter(|d| d["type"] == "pick")
        .enumerate()
        .map(|(i, d)| {
            let side = Side::parse(&d["team"]);
            let blue = float(&d["delta"]) as f32;
            Pick {
                number: i + 1,
                side,
                champion: int(&d["championId"]),
                player: seat(&d["participantId"]),
                gain: if side == Side::Blue { blue } else { -blue },
            }
        })
        .collect();
    let bans = array(&game["draft"])
        .iter()
        .filter(|d| d["type"] == "ban" && int(&d["championId"]) > 0)
        .map(|d| (Side::parse(&d["team"]), int(&d["championId"])))
        .collect();

    let mut events: Vec<Event> = array(&game["events"])
        .iter()
        .filter_map(|e| {
            let act = if e["type"] == "kill" {
                Act::Kill {
                    killer: seat(&e["killerId"]),
                    victim: seat(&e["victimId"])?,
                    assists: array(&e["assistIds"]).len(),
                }
            } else {
                Act::Objective(objective(&e["type"], &e["subtype"]))
            };
            let state = states.get(usize::try_from(int(&e["stateIndex"])).ok()?);
            Some(Event {
                at: int(&e["timestamp"]),
                side: Side::parse(&e["team"]),
                act,
                gain: Some(gain(e)),
                shares: state
                    .map(|s| array(&s["players"]))
                    .unwrap_or_default()
                    .iter()
                    .map(|p| (seat(&p["participantId"]), float(&p["pContribution"]) as f32))
                    .filter(|(_, share)| *share != 0.0)
                    .filter_map(|(player, share)| Some((player?, share)))
                    .collect(),
            })
        })
        .collect();
    events.extend(array(&game["itemPurchases"]).iter().filter_map(|e| {
        let player = seat(&e["participantId"])?;
        Some(Event {
            at: int(&e["timestamp"]),
            side: sides[player],
            act: Act::Item { player, item: int(&e["itemId"]) },
            gain: None,
            shares: Vec::new(),
        })
    }));
    events.sort_by_key(|e| e.at);

    Some(Replay {
        info: GameInfo::parse(game),
        best_of: int(&game["bestOf"]),
        started: epoch_ms(&game["startedAt"]),
        duration: int(&game["durationMs"]).max(1),
        before_draft: float(&game["beforeDraftBlueWinProb"]) as f32,
        after_draft: float(&game["preGameBlueWinProb"]) as f32,
        best_player: string(&game["mvp"]["name"]),
        best_champion: int(&game["mvp"]["championId"]),
        best_impact: float(&game["mvp"]["contribution"]) as f32,
        vod: vod(&game["vod"]),
        players,
        picks,
        bans,
        moments: array(&game["replayPOIs"])
            .iter()
            .map(|m| {
                let (side, gain) = gain(m);
                Moment {
                    label: sentence_case(m["label"].as_str().unwrap_or_default()),
                    start: int(&m["startTimestamp"]),
                    end: int(&m["endTimestamp"]),
                    after: float(&m["blueWinProbAfter"]) as f32,
                    side,
                    gain,
                }
            })
            .collect(),
        events,
        curve: states
            .iter()
            .map(|s| [int(&s["timestamp"]) as f32, float(&s["blueWinProbability"]) as f32])
            .collect(),
        frames,
    })
}

fn parse_frame(state: &Value, seats: &[i64], sides: &[Side]) -> Frame {
    let rows = array(&state["players"]);
    let players: Vec<Standing> = seats
        .iter()
        .map(|seat| {
            let p = rows.iter().find(|p| int(&p["participantId"]) == *seat).unwrap_or(&Value::Null);
            Standing {
                kills: int(&p["k"]),
                deaths: int(&p["d"]),
                assists: int(&p["a"]),
                cs: int(&p["creepScore"]),
                gold: int(&p["gold"]),
                level: int(&p["level"]),
                items: [0, 1, 2, 3, 4, 5].map(|slot| int(&p["inventory"][slot])),
                respawn: p["isDead"].as_bool().unwrap_or(false).then(|| int(&p["nextRespawnTime"])),
                place: [
                    float(&p["xPos"]) as f32 / MAP_CORNER[0],
                    float(&p["yPos"]) as f32 / MAP_CORNER[1],
                ],
                impact: float(&p["cumulativePContribution"]) as f32,
            }
        })
        .collect();
    let totals = |side: Side, monsters: &Value| {
        let own = || players.iter().zip(sides).filter(move |(_, s)| **s == side).map(|(p, _)| p);
        Totals {
            kills: own().map(|p| p.kills).sum(),
            gold: own().map(|p| p.gold).sum(),
            // Structures carry the team that lost them. Type 1 is an inhibitor.
            towers: array(&state["destroyedStructures"])
                .iter()
                .filter(|t| Side::parse(&t["team"]) != side && int(&t["type"]) == 0)
                .count() as i64,
            dragons: int(&monsters["totalDragons"]),
            barons: int(&monsters["nashors"]),
            grubs: int(&monsters["grubs"]),
        }
    };
    let blue = totals(Side::Blue, &state["blueEliteMonsterKills"]);
    let red = totals(Side::Red, &state["redEliteMonsterKills"]);
    Frame { at: int(&state["timestamp"]), players, blue, red }
}

/// The side whose chance went up, and by how much.
fn gain(v: &Value) -> (Side, f32) {
    let change = (float(&v["blueWinProbAfter"]) - float(&v["blueWinProbBefore"])) as f32;
    (if change < 0.0 { Side::Red } else { Side::Blue }, change.abs())
}

fn objective(kind: &Value, subtype: &Value) -> String {
    let subtype = subtype.as_str().unwrap_or_default();
    let name = match kind.as_str().unwrap_or_default() {
        "grubs" => "void grub",
        "herald" => "rift herald",
        other => other,
    };
    sentence_case(format!("{subtype} {name}").trim())
}

fn sentence_case(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect())
        .unwrap_or_default()
}

fn vod(v: &Value) -> Option<String> {
    let id = v["youtubeId"].as_str().filter(|id| {
        !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    })?;
    let seconds = float(&v["clockZeroSeconds"]) as i64;
    Some(format!("https://www.youtube.com/watch?v={id}&t={seconds}s"))
}

// ---------------------------------------------------------------------------------------------
// Curves
// ---------------------------------------------------------------------------------------------

/// The curve's value at `t`, on a straight line between its points.
pub fn sample(curve: &[[f32; 2]], t: f32) -> f32 {
    let next = curve.partition_point(|p| p[0] < t);
    match (next.checked_sub(1).and_then(|i| curve.get(i)), curve.get(next)) {
        (Some(a), Some(b)) => a[1] + (t - a[0]) / (b[0] - a[0]) * (b[1] - a[1]),
        (Some(p), None) | (None, Some(p)) => p[1],
        (None, None) => 0.5,
    }
}

/// The part of the curve between two times, with its ends cut exactly there.
pub fn window(curve: &[[f32; 2]], from: f32, to: f32) -> Vec<[f32; 2]> {
    let first = curve.partition_point(|p| p[0] <= from);
    let last = curve.partition_point(|p| p[0] < to).max(first);
    let mut out = Vec::with_capacity(last - first + 2);
    out.push([from, sample(curve, from)]);
    out.extend_from_slice(&curve[first..last]);
    out.push([to, sample(curve, to)]);
    out
}

/// Cuts a drawn line where it crosses `mid`. `true` marks the pieces above it on screen.
pub fn split_at(points: &[[f32; 2]], mid: f32) -> Vec<(bool, Vec<[f32; 2]>)> {
    let mut runs: Vec<(bool, Vec<[f32; 2]>)> = Vec::new();
    for &q in points {
        let above = q[1] <= mid;
        match runs.last_mut() {
            Some((side, run)) if *side == above => run.push(q),
            Some((_, run)) => {
                let a = run[run.len() - 1];
                let cross = [a[0] + (q[0] - a[0]) * (mid - a[1]) / (q[1] - a[1]), mid];
                run.push(cross);
                runs.push((above, vec![cross, q]));
            }
            None => runs.push((above, vec![q])),
        }
    }
    runs
}

// ---------------------------------------------------------------------------------------------
// Ladder
// ---------------------------------------------------------------------------------------------

pub struct Entrant {
    pub place: i64,
    pub name: String,
    pub riot_id: String,
    pub puuid: String,
    pub picture: String,
    pub twitch: Option<String>,
    pub youtube: Option<String>,
    pub twitter: Option<String>,
    pub live: bool,
    pub in_game: bool,
    pub region: i64,
    pub tier: i64,
    pub division: i64,
    pub lp: i64,
    pub lp_history: Arc<[f32]>,
    pub wins: i64,
    pub losses: i64,
    pub lp_per_win: f64,
    /// Negative.
    pub lp_per_loss: f64,
    pub boosted: i64,
    /// Champion, wins, losses. Most played first.
    pub champions: Vec<(i64, i64, i64)>,
}

#[derive(Clone)]
pub struct LadderMatch {
    pub id: String,
    pub at: i64,
    pub won: bool,
    pub remake: bool,
    pub lp: i64,
    /// Aegis of Valor doubled the gain.
    pub boosted: bool,
    pub detail: Option<MatchDetail>,
}

#[derive(Clone)]
pub struct MatchDetail {
    pub seconds: i64,
    pub team_kills: i64,
    pub champion: i64,
    pub role: Role,
    pub opponent: i64,
    pub keystone: i64,
    pub spells: [i64; 2],
    pub kills: i64,
    pub deaths: i64,
    pub assists: i64,
    /// Six items, then the trinket.
    pub items: [i64; 7],
}

pub fn fetch_ladder(auth: &Account) -> Result<Vec<Entrant>, String> {
    fetch::<Value>("HardResetLeaderboard/GetAllParticipants", auth)
        .map(|v| parse_ladder(&v))
        .map_err(ApiError::message)
}

/// The player's games with details for the newest `count`. `known` keeps what was loaded before.
pub fn fetch_matches(
    puuid: &str,
    known: Vec<LadderMatch>,
    count: usize,
    auth: &Account,
) -> Result<Vec<LadderMatch>, String> {
    let mut games = known;
    if games.is_empty() {
        let path = format!("HardResetLeaderboard/GetMatchHistory/{puuid}");
        games = parse_matches(&fetch(&path, auth).map_err(ApiError::message)?);
    }
    thread::scope(|s| {
        for game in games.iter_mut().take(count).filter(|g| g.detail.is_none()) {
            s.spawn(move || {
                let path = format!("HardResetLeaderboard/GetMatchPreview/{puuid}/{}", game.id);
                game.detail = fetch(&path, auth).ok().and_then(|v| parse_detail(&v));
            });
        }
    });
    Ok(games)
}

pub fn parse_ladder(rows: &Value) -> Vec<Entrant> {
    let link = |v: &Value| v.as_str().filter(|url| url.starts_with("https://")).map(str::to_string);
    array(rows)
        .iter()
        .map(|v| Entrant {
            place: int(&v["leaderboardPosition"]),
            name: string(&v["displayName"]),
            riot_id: format!("{}#{}", string(&v["gameName"]), string(&v["tagLine"])),
            puuid: string(&v["puuid"]),
            picture: string(&v["displayImage"]),
            twitch: link(&v["twitchLink"]),
            youtube: link(&v["youtubeLink"]),
            twitter: link(&v["twitterLink"]),
            live: v["isLiveOnTwitch"].as_bool().unwrap_or(false),
            in_game: v["isInGame"].as_bool().unwrap_or(false),
            region: int(&v["region"]),
            tier: int(&v["currentTier"]),
            division: int(&v["currentDivision"]),
            lp: int(&v["currentLp"]),
            lp_history: array(&v["lpHistory"]).iter().map(|lp| float(lp) as f32).collect(),
            wins: int(&v["wins"]),
            losses: int(&v["losses"]),
            lp_per_win: float(&v["averageLPGain"]),
            lp_per_loss: float(&v["averageLPLoss"]),
            boosted: int(&v["aegisOfValorCount"]),
            champions: array(&v["topChampions"])
                .iter()
                .map(|c| (int(&c["championId"]), int(&c["wins"]), int(&c["losses"])))
                .collect(),
        })
        .collect()
}

pub fn parse_matches(rows: &Value) -> Vec<LadderMatch> {
    array(rows)
        .iter()
        .map(|v| LadderMatch {
            id: string(&v["matchUniqueId"]),
            at: int(&v["timestamp"]),
            won: v["won"].as_bool().unwrap_or(false),
            remake: v["isRemake"].as_bool().unwrap_or(false),
            lp: int(&v["matchLpGain"]),
            boosted: v["isAegisOfValor"].as_bool().unwrap_or(false),
            detail: None,
        })
        .collect()
}

pub fn parse_detail(v: &Value) -> Option<MatchDetail> {
    let me = &v["participantInfo"];
    let champion = me["championId"].as_i64()?;
    Some(MatchDetail {
        seconds: int(&v["matchDuration"]),
        team_kills: int(&v["totalKills"]),
        champion,
        role: Role::from_api_id(int(&me["role"])),
        opponent: int(&v["opponentInfo"]["championId"]),
        keystone: int(&me["keystone"]),
        spells: [int(&me["summonerSpell1Id"]), int(&me["summonerSpell2Id"])],
        kills: int(&me["kills"]),
        deaths: int(&me["deaths"]),
        assists: int(&me["assists"]),
        items: ["item0", "item1", "item2", "item3", "item4", "item5", "item6"].map(|k| int(&me[k])),
    })
}

/// `EUW`. Empty for a region Coachless adds later.
pub fn region_label(region: i64) -> &'static str {
    const NAMES: [&str; 17] = [
        "BR", "EUNE", "EUW", "JP", "KR", "LAN", "LAS", "ME", "NA", "OCE", "PH", "RU", "SG", "TH", "TR",
        "TW", "VN",
    ];
    usize::try_from(region).ok().and_then(|i| NAMES.get(i)).copied().unwrap_or_default()
}

/// `Challenger`, or `Diamond II` below Master.
pub fn rank_label(tier: i64, division: i64) -> String {
    const TIERS: [&str; 10] = [
        "Iron", "Bronze", "Silver", "Gold", "Platinum", "Emerald", "Diamond", "Master", "Grandmaster",
        "Challenger",
    ];
    let name = usize::try_from(tier).ok().and_then(|i| TIERS.get(i)).copied().unwrap_or("Unranked");
    match ["I", "II", "III", "IV"].get(usize::try_from(division).unwrap_or(usize::MAX)) {
        Some(division) if tier < 7 => format!("{name} {division}"),
        _ => name.into(),
    }
}

/// Recorded responses for scenes and tests.
pub mod recorded {
    use super::*;

    fn read(raw: &str) -> Value {
        serde_json::from_str(raw).expect("fixture is valid JSON")
    }

    pub fn worlds() -> Worlds {
        let v = read(include_str!("fixtures/proplay_worlds.json"));
        parse_worlds(&v["index"], &v["highlights"], &v["logos"])
    }

    pub fn replay() -> Replay {
        parse_replay(&read(include_str!("fixtures/proplay_game.json"))).expect("fixture has a replay")
    }

    pub fn ladder() -> (Vec<Entrant>, Vec<LadderMatch>) {
        let v = read(include_str!("fixtures/proplay_ladder.json"));
        let mut games = parse_matches(&v["matches"]);
        for game in &mut games {
            game.detail = parse_detail(&v["previews"][&game.id]);
        }
        (parse_ladder(&v["participants"]), games)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dates_convert_across_leap_days_and_year_ends() {
        assert_eq!(epoch_ms(&json!("1970-01-01T00:00:00Z")), 0);
        assert_eq!(epoch_ms(&json!("2024-02-29T01:57:25Z")), 1_709_171_845_000);
        assert_eq!(epoch_ms(&json!("2026-11-14T19:53:19.8Z")), 1_794_685_999_000);
        assert_eq!(epoch_ms(&json!("soon")), 0);
    }

    #[test]
    fn series_scores_match_the_games_won() {
        let worlds = recorded::worlds();
        assert!(!worlds.series.is_empty());
        for s in &worlds.series {
            for (team, score) in s.teams.iter().zip(s.score) {
                let won = s.games.iter().filter(|g| g.info.team(g.info.winner) == team).count();
                assert_eq!(won as i64, score, "{} in {}", team, s.id);
            }
        }
    }

    #[test]
    fn swings_are_told_from_the_side_that_gained() {
        let worlds = recorded::worlds();
        assert!(!worlds.swings.is_empty());
        for s in &worlds.swings {
            assert!(s.after > s.before);
            assert!(s.band_start <= s.start as f32);
        }
    }

    #[test]
    fn replay_frames_follow_time_and_add_up() {
        let r = recorded::replay();
        assert_eq!(r.players.len(), 10);
        assert!(r.players[..5].iter().all(|p| p.side == Side::Blue));
        assert_eq!(r.players.iter().map(|p| p.role).take(5).collect::<Vec<_>>(), Role::ALL_PLAYABLE);
        assert_eq!(r.frame_at(-1).at, r.frames[0].at);
        assert_eq!(r.frame_at(i64::MAX).at, r.frames.last().unwrap().at);
        let mid = &r.frames[r.frames.len() / 2];
        assert!(r.frame_at(mid.at).at == mid.at);
        // The game ends with the winner at 100%.
        let end = r.curve.last().unwrap()[1];
        assert!(r.info.winner.chance(end) > 0.99);
        let last = r.frames.last().unwrap();
        for side in [Side::Blue, Side::Red] {
            let kills = r.events.iter().filter(|e| e.side == side && matches!(e.act, Act::Kill { .. })).count();
            assert_eq!(kills as i64, last.totals(side).kills);
        }
    }

    #[test]
    fn a_kill_costs_the_victim_what_the_killers_gained() {
        let r = recorded::replay();
        let kill = r.events.iter().find(|e| matches!(e.act, Act::Kill { killer: Some(_), .. })).unwrap();
        let Act::Kill { victim, .. } = kill.act else { unreachable!() };
        let (gained, lost): (Vec<_>, Vec<_>) = kill.shares.iter().partition(|(_, share)| *share > 0.0);
        assert_eq!(lost.iter().map(|(p, _)| *p).collect::<Vec<_>>(), [victim]);
        let sum: f32 = gained.iter().map(|(_, s)| s).sum();
        assert!((sum - kill.gain.unwrap().1).abs() < 0.001);
    }

    #[test]
    fn a_line_changes_colour_exactly_where_it_crosses() {
        let runs = split_at(&[[0.0, 0.0], [10.0, 20.0], [20.0, 20.0], [20.0, 5.0]], 10.0);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0], (true, vec![[0.0, 0.0], [5.0, 10.0]]));
        assert_eq!(runs[1].1.last(), Some(&[20.0, 10.0]));
        assert_eq!(runs[2], (true, vec![[20.0, 10.0], [20.0, 5.0]]));
        assert!(split_at(&[], 10.0).is_empty());
    }

    #[test]
    fn a_window_is_cut_at_its_ends_and_sampling_survives_jumps() {
        let curve = [[0.0, 0.0], [10.0, 1.0], [10.0, 0.5], [20.0, 0.5]];
        assert_eq!(window(&curve, 5.0, 15.0), [[5.0, 0.5], [10.0, 1.0], [10.0, 0.5], [15.0, 0.5]]);
        assert_eq!(sample(&curve, 10.0), 1.0);
        assert_eq!(sample(&curve, 99.0), 0.5);
        assert_eq!(sample(&curve, -1.0), 0.0);
    }

    #[test]
    fn ranks_show_a_division_only_below_master() {
        assert_eq!(rank_label(6, 1), "Diamond II");
        assert_eq!(rank_label(9, 0), "Challenger");
        assert_eq!(rank_label(42, 0), "Unranked");
        assert_eq!((region_label(2), region_label(8), region_label(-1)), ("EUW", "NA", ""));
    }

    #[test]
    fn links_must_be_https() {
        let rows = json!([{ "twitchLink": "https://www.twitch.tv/x", "youtubeLink": "file:///c:/x", "twitterLink": null }]);
        let e = &parse_ladder(&rows)[0];
        assert!(e.twitch.is_some() && e.youtube.is_none() && e.twitter.is_none());
        assert!(vod(&json!({ "youtubeId": "a b&c", "clockZeroSeconds": 3 })).is_none());
    }
}
