//! Match history and per-game analysis, from the League client and Coachless.
//!
//! The League client has every player's own games, with a gold and event timeline. Coachless adds
//! win probability, but only for Riot accounts linked to the signed-in Coachless account. The two
//! give the same player different IDs, so linked accounts are matched by Riot ID (`Name#TAG`).
//!
//! Riot doesn't document the client's match format, so every field of it is optional here.

use std::collections::{HashMap, HashSet};
use std::thread;

use serde_json::{Value, json};

use crate::account::Account;
use crate::api::{self, ApiError, array, fetch, float, int, post, string};
use crate::coachless::{BuildReport, DDragonData, Role, Slot, Stat};
use crate::lcu::read_client;

const PROFILE: &str = "/lol-summoner/v1/current-summoner";
const MATCHES: &str =
    "/lol-match-history/v1/products/lol/current-summoner/matches?begIndex=0&endIndex=49";

const BLUE: i64 = 100;
const RED: i64 = 200;
/// A game that ends this early was a remake.
const REMAKE_SECONDS: i64 = 300;
const SUMMARY_GAMES: usize = 20;
const MINUTE: i64 = 60_000;
const SMITE: i64 = 11;
/// World Atlas and everything it upgrades into.
const SUPPORT_ITEMS: std::ops::RangeInclusive<i64> = 3865..=3877;
/// Role quest markers, which sit in an item slot but aren't items.
const QUEST_MARKERS: std::ops::RangeInclusive<i64> = 1200..=1229;

// ---------------------------------------------------------------------------------------------
// Queues
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QueueFilter {
    #[default]
    All,
    Solo,
    Flex,
    Normal,
    Aram,
}

impl QueueFilter {
    pub const OPTIONS: [Self; 5] = [Self::All, Self::Solo, Self::Flex, Self::Normal, Self::Aram];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Solo => "Solo",
            Self::Flex => "Flex",
            Self::Normal => "Normal",
            Self::Aram => "ARAM",
        }
    }

    pub fn matches(self, queue: i64) -> bool {
        match self {
            Self::All => true,
            Self::Solo => queue == 420,
            Self::Flex => queue == 440,
            Self::Normal => matches!(queue, 400 | 430 | 480 | 490),
            Self::Aram => matches!(queue, 450 | 720 | 2400),
        }
    }
}

pub fn queue_name(queue: i64) -> &'static str {
    match queue {
        0 => "Custom",
        400 => "Draft",
        420 => "Ranked solo",
        430 => "Blind",
        440 => "Ranked flex",
        450 => "ARAM",
        480 => "Swiftplay",
        490 => "Quickplay",
        700 => "Clash",
        720 => "ARAM Clash",
        830..=890 => "Against bots",
        900 | 1900 => "URF",
        1700..=1750 => "Arena",
        2400 => "ARAM Mayhem",
        _ => "Other mode",
    }
}

/// Whether the queue is played on Summoner's Rift with one player per role.
fn has_lanes(queue: i64) -> bool {
    matches!(queue, 400 | 420 | 430 | 440 | 480 | 490 | 700)
}

// ---------------------------------------------------------------------------------------------
// Games
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Win,
    Loss,
    Remake,
}

impl Outcome {
    fn new(win: bool, secs: i64, remade: bool) -> Self {
        match (remade || secs < REMAKE_SECONDS, win) {
            (true, _) => Self::Remake,
            (_, true) => Self::Win,
            (_, false) => Self::Loss,
        }
    }
}

/// One player's result in one game.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// The participant number events refer to, from 1.
    pub id: usize,
    pub team: i64,
    pub champion: i64,
    /// Empty when the source doesn't name players.
    pub name: String,
    pub role: Option<Role>,
    pub kills: i64,
    pub deaths: i64,
    pub assists: i64,
    pub cs: i64,
    pub gold: i64,
    pub damage: i64,
    pub items: Vec<i64>,
    /// These are 0 when the source doesn't say.
    pub trinket: i64,
    pub level: i64,
    pub spells: [i64; 2],
    pub keystone: i64,
    pub secondary_tree: i64,
}

impl Line {
    /// Kills and assists per death.
    pub fn kda(&self) -> f64 {
        (self.kills + self.assists) as f64 / self.deaths.max(1) as f64
    }
}

/// A game as it appears in the history list.
#[derive(Clone, Debug, PartialEq)]
pub struct GameRow {
    /// Riot's match ID, such as `EUW1_8058598804`.
    pub id: String,
    /// The number the League client knows the game by. `None` when it came from Coachless.
    pub client_id: Option<i64>,
    pub queue: i64,
    /// Unix milliseconds.
    pub ended: i64,
    pub secs: i64,
    pub outcome: Outcome,
    pub me: Line,
    /// Lane opponent's champion. The client's list doesn't say.
    pub opponent: Option<i64>,
}

impl GameRow {
    pub fn cs_per_minute(&self) -> f64 {
        self.me.cs as f64 * 60.0 / self.secs.max(1) as f64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    Kill,
    Dragon(&'static str),
    Baron,
    Herald,
    Grub,
    Atakhan,
    Tower,
    Inhibitor,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub ms: i64,
    pub kind: EventKind,
    /// Participant numbers. 0 means nobody, such as a tower falling to minions.
    pub actor: usize,
    pub victim: usize,
    pub helpers: Vec<usize>,
    /// The team it was good for.
    pub team: i64,
    /// Change in the player's chance to win, 0 to 1. Only Coachless knows it.
    pub swing: Option<f64>,
}

impl Event {
    pub fn involves(&self, id: usize) -> bool {
        self.actor == id || self.victim == id || self.helpers.contains(&id)
    }
}

/// Total gold earned by each participant at one moment, by participant number minus one.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub ms: i64,
    pub gold: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub players: Vec<Line>,
    /// Index of the local player in `players`.
    me: usize,
    pub frames: Vec<Frame>,
    pub events: Vec<Event>,
    /// Items the player bought, in order, with the time.
    bought: Vec<(i64, i64)>,
}

impl Game {
    pub fn me(&self) -> &Line {
        &self.players[self.me]
    }

    pub fn player(&self, id: usize) -> Option<&Line> {
        self.players.iter().find(|l| l.id == id)
    }

    pub fn is_ours(&self, l: &Line) -> bool {
        l.team == self.me().team
    }

    /// Two teams of up to five. Arena has more, so there is nothing to compare.
    pub fn has_two_sides(&self) -> bool {
        let ours = self.players.iter().filter(|l| self.is_ours(l)).count();
        ours <= 5 && (1..=5).contains(&(self.players.len() - ours))
    }

    pub fn opponent(&self) -> Option<&Line> {
        let role = self.me().role?;
        self.players.iter().find(|l| !self.is_ours(l) && l.role == Some(role))
    }

    fn gold_of(frame: &Frame, l: &Line) -> i64 {
        frame.gold.get(l.id.wrapping_sub(1)).copied().unwrap_or(0)
    }

    /// The player's team's gold minus the enemy's.
    pub fn gold_lead(&self, frame: &Frame) -> i64 {
        self.players
            .iter()
            .map(|l| {
                let gold = Self::gold_of(frame, l);
                if self.is_ours(l) { gold } else { -gold }
            })
            .sum()
    }

    pub fn knows_purchases(&self) -> bool {
        !self.bought.is_empty()
    }
}

fn participant(v: &Value) -> usize {
    usize::try_from(int(v)).unwrap_or(0)
}

/// Drops empty slots and quest markers, and adds the role quest's item if it isn't listed twice.
fn real_items(slots: impl Iterator<Item = i64>, quest: i64) -> Vec<i64> {
    let mut items: Vec<i64> = slots.filter(|&id| id > 0 && !QUEST_MARKERS.contains(&id)).collect();
    if quest > 0 && !QUEST_MARKERS.contains(&quest) && !items.contains(&quest) {
        items.push(quest);
    }
    items
}

/// Reads `item0` to `item5`, the shape Riot and Coachless previews share.
fn numbered_items(v: &Value) -> Vec<i64> {
    real_items((0..6).map(|i| int(&v[format!("item{i}")])), int(&v["roleBoundItem"]))
}

// ---------------------------------------------------------------------------------------------
// League client
// ---------------------------------------------------------------------------------------------

/// The player signed in to the League client.
#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    /// `Name#TAG`.
    pub riot_id: String,
    pub icon: i64,
    pub level: i64,
    puuid: String,
}

fn parse_profile(v: &Value) -> Player {
    Player {
        riot_id: riot_id(v),
        icon: int(&v["profileIconId"]),
        level: int(&v["summonerLevel"]),
        puuid: string(&v["puuid"]),
    }
}

fn riot_id(v: &Value) -> String {
    let named = |key: &str| v[key].as_str().filter(|s| !s.is_empty());
    let name = named("gameName").or(named("displayName")).or(named("summonerName")).unwrap_or_default();
    named("tagLine").map_or_else(|| name.into(), |tag| format!("{name}#{tag}"))
}

/// The signed-in player's recent games, newest first. `Ok(None)` when League isn't open.
pub fn load_client_history() -> Result<Option<(Player, Vec<GameRow>)>, String> {
    let Ok(profile) = read_client(PROFILE) else {
        return Ok(None);
    };
    Ok(Some((parse_profile(&profile), parse_history(&read_client(MATCHES)?))))
}

pub fn parse_history(v: &Value) -> Vec<GameRow> {
    let mut rows: Vec<GameRow> = array(&v["games"]["games"]).iter().filter_map(client_row).collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.ended));
    rows
}

fn client_row(g: &Value) -> Option<GameRow> {
    let p = array(&g["participants"]).first()?;
    let client_id = g["gameId"].as_i64()?;
    let (queue, secs) = (int(&g["queueId"]), int(&g["gameDuration"]));
    let mut me = client_line(p);
    if has_lanes(queue) {
        let hint = lane_hint(p);
        me.role = if hint.smite {
            Some(Role::Jungle)
        } else if carries_support_item(&me) {
            Some(Role::Support)
        } else {
            hint.lane
        };
    }
    let stats = &p["stats"];
    let remade = stats["gameEndedInEarlySurrender"].as_bool().unwrap_or(false);
    Some(GameRow {
        id: format!("{}_{client_id}", string(&g["platformId"])),
        client_id: Some(client_id),
        queue,
        ended: int(&g["gameCreation"]) + secs * 1000,
        secs,
        outcome: Outcome::new(won(p, g), secs, remade),
        me,
        opponent: None,
    })
}

/// The result is on the player, and also on their team as the text `"Win"`.
fn won(p: &Value, g: &Value) -> bool {
    p["stats"]["win"].as_bool().unwrap_or_else(|| {
        array(&g["teams"]).iter().any(|t| t["teamId"] == p["teamId"] && t["win"] == "Win")
    })
}

fn client_line(p: &Value) -> Line {
    let s = &p["stats"];
    Line {
        id: participant(&p["participantId"]),
        team: int(&p["teamId"]),
        champion: int(&p["championId"]),
        kills: int(&s["kills"]),
        deaths: int(&s["deaths"]),
        assists: int(&s["assists"]),
        cs: int(&s["totalMinionsKilled"]) + int(&s["neutralMinionsKilled"]),
        gold: int(&s["goldEarned"]),
        damage: int(&s["totalDamageDealtToChampions"]),
        items: numbered_items(s),
        trinket: int(&s["item6"]),
        level: int(&s["champLevel"]),
        spells: [int(&p["spell1Id"]), int(&p["spell2Id"])],
        keystone: int(&s["perk0"]),
        secondary_tree: int(&s["perkSubStyle"]),
        ..Line::default()
    }
}

struct Hint {
    lane: Option<Role>,
    smite: bool,
}

/// Riot's own guess at the lane, which is often wrong or missing, and whether they took Smite.
fn lane_hint(p: &Value) -> Hint {
    let lane = p["timeline"]["lane"].as_str().unwrap_or_default();
    let duty = p["timeline"]["role"].as_str().unwrap_or_default();
    Hint {
        lane: match Role::from_lcu_position(lane) {
            Some(Role::Bot) if duty.contains("SUPPORT") => Some(Role::Support),
            // Both bot laners share a lane, so without a duty this could be either.
            Some(Role::Bot) if !duty.contains("CARRY") => None,
            role => role,
        },
        smite: int(&p["spell1Id"]) == SMITE || int(&p["spell2Id"]) == SMITE,
    }
}

fn carries_support_item(l: &Line) -> bool {
    l.items.iter().any(|id| SUPPORT_ITEMS.contains(id))
}

/// Gives each of a team's five players a different role, whichever arrangement fits best.
fn assign_roles(players: &mut [Line], hints: &[Hint], team: i64) {
    let members: Vec<usize> = (0..players.len()).filter(|&i| players[i].team == team).collect();
    if members.len() != 5 {
        return;
    }
    let fewest_cs = members.iter().copied().min_by_key(|&i| players[i].cs);
    let mut score = [[0; 5]; 5];
    for (n, &i) in members.iter().enumerate() {
        for (lane, role) in Role::ALL_PLAYABLE.into_iter().enumerate() {
            // Teams are usually listed from top to support, which settles ties.
            let mut fit = i64::from(n == lane);
            fit += if hints[i].lane == Some(role) { 4 } else { 0 };
            fit += match role {
                Role::Jungle if hints[i].smite => 8,
                Role::Support if carries_support_item(&players[i]) => 8,
                Role::Support if fewest_cs == Some(i) => 2,
                _ => 0,
            };
            score[n][lane] = fit;
        }
    }
    let (_, lanes) = best_lanes(&score, 0, 0);
    for (n, i) in members.into_iter().enumerate() {
        players[i].role = Some(Role::ALL_PLAYABLE[lanes[n]]);
    }
}

fn best_lanes(score: &[[i64; 5]; 5], player: usize, taken: u8) -> (i64, [usize; 5]) {
    if player == 5 {
        return (0, [0; 5]);
    }
    let mut best = (i64::MIN, [0; 5]);
    for lane in (0..5).filter(|lane| taken & (1 << lane) == 0) {
        let (rest, mut lanes) = best_lanes(score, player + 1, taken | (1 << lane));
        let total = rest + score[player][lane];
        if total > best.0 {
            lanes[player] = lane;
            best = (total, lanes);
        }
    }
    best
}

/// Loads a finished game from the client. Old games can lack a timeline, so that part is optional.
pub fn load_client_game(player: &Player, row: &GameRow, client_id: i64) -> Result<Game, String> {
    let (game, timeline) = thread::scope(|s| {
        let timeline = s.spawn(|| read_client(&format!("/lol-match-history/v1/game-timelines/{client_id}")));
        let game = read_client(&format!("/lol-match-history/v1/games/{client_id}"));
        (game, api::joined(timeline))
    });
    parse_game(&game?, timeline.as_ref().unwrap_or(&Value::Null), &player.puuid, row)
        .ok_or_else(|| "League's record of this game is incomplete.".into())
}

/// `timeline` is `Null` when the client has none.
pub fn parse_game(game: &Value, timeline: &Value, puuid: &str, row: &GameRow) -> Option<Game> {
    let participants = array(&game["participants"]);
    let mut players: Vec<Line> = participants.iter().map(client_line).collect();
    let mut me = None;
    for identity in array(&game["participantIdentities"]) {
        let id = participant(&identity["participantId"]);
        if let Some(i) = players.iter().position(|l| l.id == id) {
            players[i].name = riot_id(&identity["player"]).split('#').next().unwrap_or_default().into();
            if !puuid.is_empty() && identity["player"]["puuid"] == puuid {
                me = Some(i);
            }
        }
    }
    let me = me.or_else(|| players.iter().position(|l| l.champion == row.me.champion))?;
    if has_lanes(row.queue) {
        let hints: Vec<Hint> = participants.iter().map(lane_hint).collect();
        for team in [BLUE, RED] {
            assign_roles(&mut players, &hints, team);
        }
    }
    let mut out = Game { players, me, frames: Vec::new(), events: Vec::new(), bought: Vec::new() };
    read_timeline(&mut out, timeline);
    Some(out)
}

fn read_timeline(game: &mut Game, timeline: &Value) {
    let size = game.players.iter().map(|l| l.id).max().unwrap_or(0);
    let my_id = game.me().id;
    for frame in array(&timeline["frames"]) {
        let mut gold = vec![0; size];
        for p in frame["participantFrames"].as_object().into_iter().flat_map(|o| o.values()) {
            if let Some(slot) = gold.get_mut(participant(&p["participantId"]).wrapping_sub(1)) {
                *slot = int(&p["totalGold"]);
            }
        }
        if gold.iter().any(|&g| g > 0) {
            game.frames.push(Frame { ms: int(&frame["timestamp"]), gold });
        }
        for e in array(&frame["events"]) {
            match e["type"].as_str().unwrap_or_default() {
                "ITEM_PURCHASED" if participant(&e["participantId"]) == my_id => {
                    game.bought.push((int(&e["timestamp"]), int(&e["itemId"])));
                }
                // Undoing a purchase names it as the item held before, with nothing after.
                "ITEM_UNDO" if participant(&e["participantId"]) == my_id && int(&e["afterId"]) == 0 => {
                    if let Some(i) = game.bought.iter().rposition(|b| b.1 == int(&e["beforeId"])) {
                        game.bought.remove(i);
                    }
                }
                _ => {
                    let event = client_event(game, e);
                    game.events.extend(event);
                }
            }
        }
    }
}

fn client_event(game: &Game, e: &Value) -> Option<Event> {
    let (actor, victim) = (participant(&e["killerId"]), participant(&e["victimId"]));
    let team_of = |id| game.player(id).map(|l| l.team);
    let (kind, team) = match e["type"].as_str()? {
        "CHAMPION_KILL" => (EventKind::Kill, rival(team_of(victim)?)),
        "ELITE_MONSTER_KILL" => {
            let kind = match e["monsterType"].as_str()? {
                "DRAGON" => EventKind::Dragon(match e["monsterSubType"].as_str().unwrap_or_default() {
                    "EARTH_DRAGON" => "Mountain",
                    "FIRE_DRAGON" => "Infernal",
                    "WATER_DRAGON" => "Ocean",
                    "AIR_DRAGON" => "Cloud",
                    "ELDER_DRAGON" => "Elder",
                    "CHEMTECH_DRAGON" => "Chemtech",
                    "HEXTECH_DRAGON" => "Hextech",
                    _ => "",
                }),
                "BARON_NASHOR" => EventKind::Baron,
                "RIFTHERALD" => EventKind::Herald,
                "HORDE" => EventKind::Grub,
                "ATAKHAN" => EventKind::Atakhan,
                _ => return None,
            };
            (kind, team_of(actor).or(e["killerTeamId"].as_i64())?)
        }
        "BUILDING_KILL" => {
            let kind = match e["buildingType"].as_str()? {
                "TOWER_BUILDING" => EventKind::Tower,
                "INHIBITOR_BUILDING" => EventKind::Inhibitor,
                _ => return None,
            };
            // The event names the team that lost the building.
            (kind, rival(e["teamId"].as_i64()?))
        }
        _ => return None,
    };
    Some(event(e, kind, actor, victim, team))
}

fn event(e: &Value, kind: EventKind, actor: usize, victim: usize, team: i64) -> Event {
    Event {
        ms: int(&e["timestamp"]),
        kind,
        actor,
        victim,
        helpers: array(&e["assistingParticipantIds"]).iter().map(participant).collect(),
        team,
        swing: None,
    }
}

fn rival(team: i64) -> i64 {
    if team == BLUE { RED } else { BLUE }
}

// ---------------------------------------------------------------------------------------------
// Coachless
// ---------------------------------------------------------------------------------------------

/// A Riot account the player linked to their Coachless account.
#[derive(Clone, Debug, PartialEq)]
pub struct Linked {
    pub riot_id: String,
    pub icon: i64,
    pub level: i64,
    puuid: String,
}

impl Linked {
    pub fn is(&self, player: &Player) -> bool {
        same_riot_id(&self.riot_id, &player.riot_id)
    }
}

/// Riot IDs keep the capitals they were typed with but ignore them when compared.
pub fn same_riot_id(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

pub fn load_linked(auth: &Account) -> Result<Vec<Linked>, String> {
    let rows: Value = fetch("User/GetConnectedSummoners", auth).map_err(ApiError::message)?;
    Ok(parse_linked(&rows))
}

/// Coachless adds demo accounts of other players to this list, which aren't the player's own.
pub fn parse_linked(rows: &Value) -> Vec<Linked> {
    array(rows)
        .iter()
        .filter(|r| r["freeTierSummoner"] != true)
        .map(|r| Linked {
            riot_id: riot_id(r),
            icon: int(&r["profileIconId"]),
            level: int(&r["summonerLevel"]),
            puuid: string(&r["puuid"]),
        })
        .collect()
}

fn ask_for_update(linked: &Linked, auth: &Account) -> Result<(), ApiError> {
    post::<Value>("Review/UpdateSummonerData", &json!({ "puuid": linked.puuid }), auth).map(drop)
}

/// A linked account's games from Coachless, for when League isn't open.
pub fn load_coachless_history(linked: &Linked, auth: &Account, update: bool) -> Result<Vec<GameRow>, String> {
    if update {
        ask_for_update(linked, auth).map_err(ApiError::message)?;
    }
    let body = json!({ "puuid": linked.puuid, "update": update });
    let history: Value = post("Review/GetMatchHistory", &body, auth).map_err(ApiError::message)?;
    let ids: Vec<&str> = array(&history["matchIds"]).iter().filter_map(Value::as_str).collect();
    let previews: Vec<Result<Option<GameRow>, String>> = thread::scope(|s| {
        ids.iter()
            .map(|id| {
                s.spawn(move || {
                    fetch::<Value>(&format!("Review/GetMatchPreviewForId/{}/{id}", linked.puuid), auth)
                        .map(|v| parse_preview(&v, id))
                        .map_err(ApiError::message)
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(api::joined)
            .collect()
    });
    // One unreadable game shouldn't hide the others.
    if let Some(Err(e)) = previews.iter().find(|_| previews.iter().all(Result::is_err)) {
        return Err(e.clone());
    }
    Ok(previews.into_iter().flatten().flatten().collect())
}

pub fn parse_preview(v: &Value, id: &str) -> Option<GameRow> {
    let p = &v["playerData"];
    let champion = p["championId"].as_i64()?;
    let (queue, secs) = (int(&v["queueId"]), int(&v["gameDuration"]));
    Some(GameRow {
        id: id.into(),
        client_id: None,
        queue,
        ended: int(&v["gameEndTime"]),
        secs,
        outcome: Outcome::new(p["win"].as_bool().unwrap_or(false), secs, false),
        me: Line {
            champion,
            role: has_lanes(queue).then(|| Role::from_api_id(int(&p["role"]))),
            kills: int(&p["kills"]),
            deaths: int(&p["deaths"]),
            assists: int(&p["assists"]),
            cs: int(&p["creepScore"]),
            items: numbered_items(p),
            trinket: int(&p["item6"]),
            level: int(&p["champLevel"]),
            spells: [int(&p["summoner1Id"]), int(&p["summoner2Id"])],
            keystone: int(&p["keystone"]),
            secondary_tree: int(&p["secondaryTree"]),
            ..Line::default()
        },
        opponent: v["opponentChampionId"].as_i64().filter(|&id| id > 0),
    })
}

/// The player's position at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Odds {
    pub ms: i64,
    /// Their team's chance to win, 0 to 1.
    pub win: f64,
    /// Every change in that chance so far from plays they were part of, added up.
    pub mine: f64,
}

/// A stretch of the game Coachless picked out as decisive.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyMoment {
    pub ms: i64,
    pub label: &'static str,
    /// Change in the chance to win between `start` and `end`.
    pub delta: f64,
    pub start: i64,
    pub end: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Analysis {
    /// The same game as the client's, but without player names.
    pub game: Game,
    pub odds: Vec<Odds>,
    pub key: Vec<KeyMoment>,
}

pub fn load_analysis(linked: &Linked, match_id: &str, auth: &Account, update: bool) -> Result<Analysis, String> {
    let run = || {
        if update {
            ask_for_update(linked, auth)?;
        }
        fetch::<Value>(&format!("Review/GetMatchAnalysisForId/{}/{match_id}", linked.puuid), auth)
    };
    match run() {
        Ok(v) => parse_analysis(&v).ok_or_else(|| "Coachless has no win probability for this game.".into()),
        Err(ApiError::Locked) => Err("Coachless won't share this game with your account.".into()),
        Err(ApiError::Other(m)) if m == api::OFFLINE => Err(m),
        // It answers with a server error for games it hasn't collected yet.
        Err(ApiError::Other(_)) => Err("Coachless doesn't have this game yet.".into()),
    }
}

pub fn parse_analysis(v: &Value) -> Option<Analysis> {
    let states = array(&v["gameStates"]);
    let last = states.last()?;
    let my_id = participant(&v["participantToAnalyze"]);
    let has_roles = has_lanes(int(&v["queueId"]));
    let statics = array(&v["participantStaticInfos"]);
    let players: Vec<Line> = array(&last["players"])
        .iter()
        .map(|p| {
            let id = participant(&p["participantId"]);
            let info = statics.iter().find(|s| participant(&s["participantId"]) == id);
            Line {
                id,
                team: if id <= 5 { BLUE } else { RED },
                champion: info.map_or(0, |s| int(&s["championId"])),
                name: String::new(),
                // Each team is listed from top to support.
                role: has_roles.then(|| Role::from_api_id(((id.max(1) - 1) % 5) as i64)),
                kills: int(&p["k"]),
                deaths: int(&p["d"]),
                assists: int(&p["a"]),
                cs: int(&p["creepScore"]),
                gold: int(&p["gold"]),
                damage: int(&p["totalDamageDoneToChampions"]),
                items: inventory(p),
                ..Line::default()
            }
        })
        .collect();
    let me = players.iter().position(|l| l.id == my_id)?;
    let mut game = Game { players, me, frames: Vec::new(), events: Vec::new(), bought: Vec::new() };

    let chance = if game.me().team == BLUE { "blueWinProbability" } else { "redWinProbability" };
    let mut odds: Vec<Odds> = Vec::with_capacity(states.len());
    let mut seen = HashSet::new();
    for state in states {
        let ms = int(&state["timestamp"]);
        let win = float(&state[chance]);
        let mut gold = vec![0; game.players.len()];
        let mut mine = 0.0;
        for p in array(&state["players"]) {
            let id = participant(&p["participantId"]);
            if let Some(slot) = gold.get_mut(id.wrapping_sub(1)) {
                *slot = int(&p["gold"]);
            }
            if id == my_id {
                mine = float(&p["cumulativePContribution"]);
                game.bought.extend(inventory(p).into_iter().filter(|&i| seen.insert(i)).map(|i| (ms, i)));
            }
        }
        if let Some(mut event) = coachless_event(&state["eventData"]) {
            event.ms = ms;
            event.swing = odds.last().map(|before| win - before.win);
            game.events.push(event);
        }
        game.frames.push(Frame { ms, gold });
        odds.push(Odds { ms, win, mine });
    }
    let mut key: Vec<KeyMoment> = array(&v["replayPOIs"]).iter().filter_map(key_moment).collect();
    key.sort_by_key(|k| k.ms);
    Some(Analysis { game, odds, key })
}

/// The first seven slots hold items. A trinket and a counter follow.
fn inventory(p: &Value) -> Vec<i64> {
    real_items(array(&p["inventory"]).iter().take(7).map(int), int(&p["roleSpecificItem"]))
}

fn coachless_event(e: &Value) -> Option<Event> {
    let kind = match int(&e["Type"]) {
        7 => EventKind::Kill,
        12 => match int(&e["monsterType"]) {
            0 => EventKind::Baron,
            2 => EventKind::Dragon(match int(&e["monsterSubType"]) {
                0 => "Mountain",
                1 => "Infernal",
                2 => "Ocean",
                3 => "Cloud",
                4 => "Elder",
                5 => "Chemtech",
                6 => "Hextech",
                _ => "",
            }),
            4 => EventKind::Herald,
            6 => EventKind::Grub,
            7 => EventKind::Atakhan,
            _ => return None,
        },
        13 if int(&e["structureType"]) == 1 => EventKind::Inhibitor,
        13 => EventKind::Tower,
        _ => return None,
    };
    let (actor, victim) = (participant(&e["killerId"]), participant(&e["victimId"]));
    let team = match kind {
        EventKind::Kill if victim <= 5 => RED,
        EventKind::Kill => BLUE,
        _ => int(&e["killerTeamId"]),
    };
    Some(event(e, kind, actor, victim, team))
}

fn key_moment(v: &Value) -> Option<KeyMoment> {
    let delta = v["deltaWinprob"].as_f64()?;
    let won = delta > 0.0;
    let label = match int(&v["poiType"]) {
        0 if won => "Kill",
        0 => "Death",
        1 => "Kill trade",
        2 if won => "Kill for an objective",
        2 => "Death for an objective",
        3 if won => "Objective taken",
        3 => "Objective lost",
        4 if won => "Tower taken",
        4 => "Tower lost",
        5 => "Objective trade",
        6 => "Split objectives",
        7 => "Great play",
        _ => return None,
    };
    Some(KeyMoment {
        ms: int(&v["timestamp"]),
        label,
        delta,
        start: int(&v["startTimestamp"]),
        end: int(&v["endTimestamp"]),
    })
}

// ---------------------------------------------------------------------------------------------
// Items against the recommended build
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ItemKind {
    /// A completed item that fills a slot of the build.
    Finished,
    Boots,
    /// What World Atlas turns into.
    Support,
}

/// Which items count as a build slot, and which are upgrades of another item.
#[derive(Debug, Default)]
pub struct ItemBook(HashMap<i64, (ItemKind, i64)>);

impl ItemBook {
    pub fn load(version: &str) -> Result<Self, String> {
        let url = format!("https://ddragon.leagueoflegends.com/cdn/{version}/data/en_US/item.json");
        api::get::<Value>(&url).map(|v| Self::parse(&v))
    }

    pub fn parse(v: &Value) -> Self {
        /// Components cost less than any finished item.
        const FINISHED_GOLD: i64 = 2000;
        /// Plain Boots are a component too.
        const BOOTS_GOLD: i64 = 900;
        const SUPPORT_LAST_STEP: i64 = 3867;
        let data = &v["data"];
        let cost = |info: &Value| int(&info["gold"]["total"]);
        let is_boots = |info: &Value| cost(info) >= BOOTS_GOLD && array(&info["tags"]).iter().any(|t| t == "Boots");
        let mut out = HashMap::new();
        for (key, info) in data.as_object().into_iter().flatten() {
            // Longer IDs are copies for other game modes.
            let Some(id) = key.parse::<i64>().ok().filter(|id| *id < 10_000) else {
                continue;
            };
            let from = info["from"][0].as_str().unwrap_or_default();
            let entry = if is_boots(info) {
                (ItemKind::Boots, id)
            } else if is_boots(&data[from]) {
                (ItemKind::Boots, from.parse().unwrap_or(id))
            } else if from.parse() == Ok(SUPPORT_LAST_STEP) {
                (ItemKind::Support, id)
            } else if cost(info) >= FINISHED_GOLD {
                // Items that transform on their own, such as Muramana, count as what was bought.
                (ItemKind::Finished, info["specialRecipe"].as_i64().unwrap_or(id))
            } else {
                continue;
            };
            out.insert(id, entry);
        }
        Self(out)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    /// The best-scoring item, or as good as it.
    Match,
    /// WPA below the best-scoring item.
    Behind(f64),
    /// Too few people buy it here for a score.
    Unscored,
    NotBought,
}

/// What the player bought for one slot, next to what scores best there.
#[derive(Clone, Debug, PartialEq)]
pub struct SlotCheck {
    pub label: &'static str,
    pub built: Option<Stat>,
    /// Alternatives, the recommendation first unless that is what they built.
    pub others: Vec<Stat>,
    pub verdict: Verdict,
}

/// Compares purchases with the recommended build, slot by slot. Empty without a purchase history,
/// because the order decides the slot.
pub fn check_items(dd: &DDragonData, book: &ItemBook, game: &Game, report: &BuildReport) -> Vec<SlotCheck> {
    const LATE: [&str; 3] = ["4th item", "5th item", "6th item"];
    const START_MS: i64 = 2 * MINUTE;
    if !game.knows_purchases() {
        return Vec::new();
    }
    let mut finished: Vec<i64> = Vec::new();
    let mut boots = None;
    let mut support = None;
    // The support item can upgrade without a purchase, so the final items count as well.
    for id in game.bought.iter().map(|b| b.1).chain(game.me().items.iter().copied()) {
        match book.0.get(&id) {
            Some((ItemKind::Finished, base)) if !finished.contains(base) => finished.push(*base),
            Some((ItemKind::Boots, base)) => boots = boots.or(Some(*base)),
            Some((ItemKind::Support, base)) => support = support.or(Some(*base)),
            _ => {}
        }
    }
    let table = |slot: Slot| -> &[Stat] {
        report
            .slots
            .iter()
            .find(|s| s.slot == slot)
            .or_else(|| report.builds.first()?.slot(slot))
            .map(|s| s.items.as_slice())
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    let start = table(Slot::Starter);
    let opened = game.bought.iter().find(|(ms, id)| *ms <= START_MS && start.iter().any(|s| s.id == *id));
    if let Some((_, id)) = opened {
        out.push(check(dd, Slot::Starter.label(), Some(*id), start));
    }
    // Coachless counts a support's quest item as their first.
    let mut path: Vec<Option<i64>> = Vec::new();
    if game.me().role == Some(Role::Support) {
        path.push(support);
    }
    path.extend(finished.into_iter().map(Some));
    for (i, slot) in [Slot::First, Slot::Second, Slot::Third].into_iter().enumerate() {
        // One empty slot says the game ended there. More would say nothing new.
        if i <= path.len() {
            out.push(check(dd, slot.label(), path.get(i).copied().flatten(), table(slot)));
        }
        if slot == Slot::First {
            out.push(check(dd, Slot::Boots.label(), boots, table(Slot::Boots)));
        }
    }
    for (label, id) in LATE.into_iter().zip(path.iter().skip(3)) {
        out.push(check(dd, label, *id, table(Slot::Late)));
    }
    out.retain(|c| c.built.is_some() || !c.others.is_empty());
    out
}

fn check(dd: &DDragonData, label: &'static str, built: Option<i64>, table: &[Stat]) -> SlotCheck {
    /// Smaller differences are noise.
    const CLOSE: f64 = 0.1;
    const ALTERNATIVES: usize = 3;
    let best = recommended(table);
    let built = built.map(|id| {
        table.iter().find(|s| s.id == id).cloned().unwrap_or_else(|| Stat {
            id,
            name: dd.item_name(id),
            wpa: None,
            games: 0,
        })
    });
    let verdict = match (&built, best.and_then(|b| b.wpa)) {
        (None, _) => Verdict::NotBought,
        (Some(Stat { wpa: Some(got), .. }), Some(top)) if top - got <= CLOSE => Verdict::Match,
        (Some(Stat { wpa: Some(got), .. }), Some(top)) => Verdict::Behind(top - got),
        _ => Verdict::Unscored,
    };
    let taken = built.as_ref().map(|s| s.id);
    let rest = table.iter().filter(|s| best.is_none_or(|b| b.id != s.id));
    let others = best.into_iter().chain(rest).filter(|s| Some(s.id) != taken).take(ALTERNATIVES).cloned().collect();
    SlotCheck { label, built, others, verdict }
}

/// The best WPA among items at least a tenth of players buy, as the build page recommends.
fn recommended(table: &[Stat]) -> Option<&Stat> {
    let total: i64 = table.iter().map(|s| s.games).sum();
    table
        .iter()
        .filter(|s| s.wpa.is_some() && s.games * 10 >= total)
        .max_by(|a, b| a.wpa.unwrap_or(0.0).total_cmp(&b.wpa.unwrap_or(0.0)))
}

// ---------------------------------------------------------------------------------------------
// Summaries
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Played {
    pub champion: i64,
    pub games: usize,
    pub wins: usize,
}

/// Part of a total in percent, to the nearest whole number.
pub fn percent_of(part: i64, total: i64) -> i64 {
    let total = total.max(1);
    (part * 100 + total / 2) / total
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Averages {
    /// How many games these cover.
    pub games: usize,
    pub kda: f64,
    pub deaths: f64,
    pub cs_per_minute: f64,
}

impl Averages {
    fn new(rows: &[&GameRow]) -> Option<Self> {
        if rows.is_empty() {
            return None;
        }
        let n = rows.len() as f64;
        let deaths: i64 = rows.iter().map(|r| r.me.deaths).sum();
        let takedowns: i64 = rows.iter().map(|r| r.me.kills + r.me.assists).sum();
        Some(Self {
            games: rows.len(),
            kda: takedowns as f64 / deaths.max(1) as f64,
            deaths: deaths as f64 / n,
            cs_per_minute: rows.iter().map(|r| r.cs_per_minute()).sum::<f64>() / n,
        })
    }
}

/// The last 20 games that weren't remakes.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    /// Whether each game was won, newest first.
    pub form: Vec<bool>,
    /// With every queue shown, these cover Summoner's Rift only: deaths and CS in ARAM can't be
    /// averaged with it. `None` when that leaves no games.
    pub averages: Option<Averages>,
    /// Most played first.
    pub champions: Vec<Played>,
}

impl Summary {
    pub fn wins(&self) -> usize {
        self.form.iter().filter(|w| **w).count()
    }
}

/// Sums up the recent games in one queue, or in all of them.
pub fn summarize(rows: &[GameRow], queue: QueueFilter) -> Option<Summary> {
    let rows: Vec<&GameRow> = rows
        .iter()
        .filter(|r| r.outcome != Outcome::Remake && queue.matches(r.queue))
        .take(SUMMARY_GAMES)
        .collect();
    if rows.is_empty() {
        return None;
    }
    let comparable: Vec<&GameRow> =
        rows.iter().copied().filter(|r| queue != QueueFilter::All || has_lanes(r.queue)).collect();
    let mut champions: Vec<Played> = Vec::new();
    for r in &rows {
        let i = champions.iter().position(|p| p.champion == r.me.champion).unwrap_or_else(|| {
            champions.push(Played { champion: r.me.champion, games: 0, wins: 0 });
            champions.len() - 1
        });
        champions[i].games += 1;
        champions[i].wins += usize::from(r.outcome == Outcome::Win);
    }
    champions.sort_by_key(|p| std::cmp::Reverse((p.games, p.wins)));
    Some(Summary {
        form: rows.iter().map(|r| r.outcome == Outcome::Win).collect(),
        averages: Averages::new(&comparable),
        champions,
    })
}

/// The player's usual CS per minute in this game's role, from their other games.
pub fn usual_cs(rows: &[GameRow], row: &GameRow, role: Role) -> Option<f64> {
    const ENOUGH: usize = 3;
    let others: Vec<f64> = rows
        .iter()
        .filter(|r| r.id != row.id && r.outcome != Outcome::Remake && r.me.role == Some(role))
        .map(GameRow::cs_per_minute)
        .collect();
    (others.len() >= ENOUGH).then(|| others.iter().sum::<f64>() / others.len() as f64)
}

/// Something the player did well or badly, in words.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub good: bool,
    pub title: String,
    pub detail: String,
    /// The moment on the graph it happened.
    pub at: Option<i64>,
}

/// What stood out in a game, most decisive first.
pub fn takeaways(
    dd: &DDragonData,
    row: &GameRow,
    game: &Game,
    key: &[KeyMoment],
    usual_cs: Option<f64>,
    checks: &[SlotCheck],
) -> Vec<Note> {
    let me = game.me();
    let mut out = Vec::new();
    let mut note = |good: bool, title: String, detail: String, at: Option<i64>| {
        out.push(Note { good, title, detail, at });
    };

    let best = key.iter().filter(|k| k.delta > 0.0).max_by(|a, b| a.delta.total_cmp(&b.delta));
    let worst = key.iter().filter(|k| k.delta < 0.0).min_by(|a, b| a.delta.total_cmp(&b.delta));
    for k in best.into_iter().chain(worst) {
        let what = game
            .events
            .iter()
            .find(|e| e.ms == k.ms)
            .map_or_else(|| k.label.to_string(), |e| describe(dd, game, e));
        let moved = if k.delta > 0.0 { "rose" } else { "fell" };
        note(
            k.delta > 0.0,
            format!("{} at {}", k.label, clock(k.ms)),
            format!("{what}. Your chance to win {moved} {:.0} points.", k.delta.abs() * 100.0),
            Some(k.ms),
        );
    }

    if let Some((opponent, ms, lead)) = lane_lead(game)
        && lead.abs() >= 300
    {
        let name = dd.champ_name(opponent.champion);
        let (title, word) = if lead > 0 { ("Won lane", "ahead of") } else { ("Lost lane", "behind") };
        note(lead > 0, title.into(), format!("{} gold {word} {name} at {}.", short(lead.abs()), clock(ms)), Some(ms));
    }

    if game.has_two_sides() {
        for (from, to) in swings(game) {
            let (a, b) = (game.gold_lead(from), game.gold_lead(to));
            if (b - a).abs() < 3000 {
                continue;
            }
            let verb = if b > a { "Gained" } else { "Lost" };
            note(
                b > a,
                format!("{verb} {} gold in {} minutes", short((b - a).abs()), ((to.ms - from.ms) / MINUTE).max(1)),
                format!("Your team went from {} to {} by {}.", standing(a), standing(b), clock(to.ms)),
                Some(to.ms),
            );
        }

        let team: Vec<&Line> = game.players.iter().filter(|l| game.is_ours(l)).collect();
        let most_deaths = team.iter().all(|l| l.deaths <= me.deaths);
        let minutes = row.secs / 60;
        if me.deaths >= 7 && most_deaths {
            note(
                false,
                format!("{} deaths, the most on your team", me.deaths),
                format!("About one every {} minutes.", (minutes / me.deaths).max(1)),
                None,
            );
        } else if me.deaths <= 2 && minutes >= 20 {
            let count = match me.deaths {
                0 => "Never died".to_string(),
                1 => "Died only once".into(),
                n => format!("Died only {n} times"),
            };
            note(true, count, format!("In a {minutes} minute game."), None);
        }

        let kills: i64 = team.iter().map(|l| l.kills).sum();
        let part = me.kills + me.assists;
        if kills >= 8 && (part * 100 >= kills * 60 || part * 100 <= kills * 35) {
            note(
                part * 100 >= kills * 60,
                format!("In on {}% of your team's kills", percent_of(part, kills)),
                format!("{part} of {kills}."),
                None,
            );
        }
        if me.damage > 0 && team.len() > 1 && team.iter().all(|l| l.damage <= me.damage) {
            note(
                true,
                "Most damage on your team".into(),
                format!("{} dealt to champions.", short(me.damage)),
                None,
            );
        }
    }

    if let Some(usual) = usual_cs.filter(|u| (row.cs_per_minute() - u).abs() >= 0.8) {
        let now = row.cs_per_minute();
        let word = if now > usual { "above" } else { "below" };
        note(
            now > usual,
            if now > usual { "Farmed better than usual" } else { "Farmed less than usual" }.into(),
            format!("{now:.1} CS per minute, {:.1} {word} your average.", (now - usual).abs()),
            None,
        );
    }

    let scored = checks.iter().filter(|c| matches!(c.verdict, Verdict::Match | Verdict::Behind(_))).count();
    let matched = checks.iter().filter(|c| c.verdict == Verdict::Match).count();
    if matched >= 3 && matched * 4 >= scored * 3 {
        note(true, "Bought what works".into(), format!("{matched} of {scored} items match the best-scoring choice."), None);
    }
    let costly = checks
        .iter()
        .filter_map(|c| match c.verdict {
            Verdict::Behind(gap) if gap >= 0.3 => Some((gap, c)),
            _ => None,
        })
        .max_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((gap, c)) = costly
        && let (Some(built), Some(better)) = (&c.built, c.others.first())
    {
        note(
            false,
            format!("{}: {}", c.label, built.name),
            format!("{} adds {gap:.1} points more win probability there.", better.name),
            None,
        );
    }
    out
}

/// Gold ahead of the lane opponent at 15 minutes, or at the end of a game that finished in lane.
fn lane_lead(game: &Game) -> Option<(&Line, i64, i64)> {
    const LANE_ENDS: i64 = 15 * MINUTE;
    let opponent = game.opponent()?;
    // Frames land a little after the full minute.
    let frame = game.frames.iter().rfind(|f| f.ms <= LANE_ENDS + 5000).filter(|f| f.ms >= 8 * MINUTE)?;
    Some((opponent, frame.ms, Game::gold_of(frame, game.me()) - Game::gold_of(frame, opponent)))
}

/// The biggest gain and the biggest loss in the gold lead within any five minutes.
fn swings(game: &Game) -> Vec<(&Frame, &Frame)> {
    const WINDOW: i64 = 5 * MINUTE + 5000;
    let leads: Vec<i64> = game.frames.iter().map(|f| game.gold_lead(f)).collect();
    let (mut up, mut down) = ((0, 0, 0), (0, 0, 0));
    for (i, from) in game.frames.iter().enumerate() {
        for (j, _) in game.frames.iter().enumerate().skip(i + 1).take_while(|(_, to)| to.ms - from.ms <= WINDOW) {
            let change = leads[j] - leads[i];
            if change > up.0 {
                up = (change, i, j);
            }
            if change < down.0 {
                down = (change, i, j);
            }
        }
    }
    [up, down].into_iter().filter(|s| s.0 != 0).map(|(_, i, j)| (&game.frames[i], &game.frames[j])).collect()
}

// ---------------------------------------------------------------------------------------------
// Words
// ---------------------------------------------------------------------------------------------

/// `"Jax killed Ahri"`, `"The enemy team took Baron"`.
pub fn describe(dd: &DDragonData, game: &Game, e: &Event) -> String {
    let who = |id| game.player(id).map(|l| dd.champ_name(l.champion));
    let victim = who(e.victim).unwrap_or_default();
    let taker = who(e.actor);
    if e.kind == EventKind::Kill {
        return taker.map_or_else(|| format!("{victim} died"), |t| format!("{t} killed {victim}"));
    }
    let taker = taker.unwrap_or_else(|| {
        if e.team == game.me().team { "Your team" } else { "The enemy team" }.into()
    });
    let prize = match e.kind {
        EventKind::Dragon("") => "a dragon".into(),
        EventKind::Dragon(kind) => format!("the {kind} dragon"),
        EventKind::Baron => "Baron".into(),
        EventKind::Herald => "Rift Herald".into(),
        EventKind::Grub => "a void grub".into(),
        EventKind::Atakhan => "Atakhan".into(),
        EventKind::Inhibitor => "an inhibitor".into(),
        EventKind::Tower | EventKind::Kill => "a tower".into(),
    };
    format!("{taker} took {prize}")
}

/// `"24:05"`.
pub fn clock(ms: i64) -> String {
    let secs = ms.max(0) / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// `"840"`, `"4.2k"`, `"−1.3k"`.
pub fn short(n: i64) -> String {
    let sign = if n < 0 { "\u{2212}" } else { "" };
    match n.abs() {
        n @ 1000.. => format!("{sign}{:.1}k", n as f64 / 1000.0),
        n => format!("{sign}{n}"),
    }
}

/// `"1.2k ahead"`, `"800 behind"` or `"even"`.
pub fn standing(lead: i64) -> String {
    match lead {
        0 => "even".into(),
        1.. => format!("{} ahead", short(lead)),
        _ => format!("{} behind", short(-lead)),
    }
}

/// `"Just now"`, `"12 min ago"`, `"3 hours ago"`, `"5 days ago"`.
pub fn ago(then: i64, now: i64) -> String {
    let minutes = (now - then).max(0) / MINUTE;
    let count = |n: i64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match minutes {
        0..=1 => "Just now".into(),
        2..60 => format!("{minutes} min ago"),
        60..1440 => count(minutes / 60, "hour"),
        1440..20160 => count(minutes / 1440, "day"),
        20160..86400 => count(minutes / 10080, "week"),
        _ => count(minutes / 43200, "month"),
    }
}

/// Fixtures for scenes and tests.
pub mod sample {
    use super::*;
    use crate::api::{parse_builds, parse_slot};
    use std::sync::Arc;

    /// Just after the newest recorded game.
    pub const NOW: i64 = 1_795_803_000_000;

    fn json(raw: &str) -> Value {
        serde_json::from_str(raw).expect("fixture is valid JSON")
    }

    pub fn player() -> Player {
        Player { riot_id: "Example#EUNE".into(), icon: 4568, level: 214, puuid: String::new() }
    }

    /// Recorded Coachless previews with the player's identifiers removed.
    pub fn history() -> Vec<GameRow> {
        let v = json(include_str!("fixtures/review_previews.json"));
        array(&v["previews"]).iter().enumerate().filter_map(|(i, p)| parse_preview(p, &i.to_string())).collect()
    }

    /// The recorded analysis of the newest game in [`history`].
    pub fn analysis() -> Analysis {
        parse_analysis(&json(include_str!("fixtures/review_analysis.json"))).expect("fixture has a game")
    }

    /// Recorded builds for that game's champion, with the item data they need.
    pub fn build(dd: &DDragonData) -> (DDragonData, BuildReport, Arc<ItemBook>) {
        let v = json(include_str!("fixtures/review_garen_top.json"));
        let mut dd = dd.clone();
        for (id, info) in v["items"]["data"].as_object().into_iter().flatten() {
            dd.items_by_id.insert(id.parse().unwrap_or(0), string(&info["name"]));
        }
        let slots = [
            (Slot::Starter, "starter"),
            (Slot::First, "first"),
            (Slot::Boots, "boots"),
            (Slot::Second, "second"),
            (Slot::Third, "third"),
            (Slot::Late, "late"),
        ];
        let report = BuildReport {
            champion: "Garen".into(),
            champion_key: "Garen".into(),
            patch: "16.24".into(),
            rank: "Emerald+".into(),
            slots: slots.map(|(slot, key)| parse_slot(&dd, slot, &v["slots"][key])).into(),
            ..parse_builds(&dd, &v["builds"])
        };
        let book = Arc::new(ItemBook::parse(&v["items"]));
        (dd, report, book)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes::demo_metadata;

    /// Hand-written in the client's format: see the note inside the file.
    fn client() -> Value {
        serde_json::from_str(include_str!("fixtures/review_client.json")).unwrap()
    }

    fn client_game() -> Game {
        let v = client();
        let row = parse_history(&v["history"]).remove(0);
        parse_game(&v["game"], &v["timeline"], "me", &row).unwrap()
    }

    #[test]
    fn client_history_is_newest_first_and_spots_remakes_and_roles() {
        let rows = parse_history(&client()["history"]);
        let seen: Vec<_> = rows.iter().map(|r| (r.id.as_str(), r.outcome, r.me.role)).collect();
        assert_eq!(
            seen,
            [
                ("EUN1_103", Outcome::Loss, Some(Role::Top)),
                ("EUN1_102", Outcome::Remake, Some(Role::Jungle)),
                ("EUN1_101", Outcome::Win, None),
            ]
        );
        assert_eq!((rows[0].me.cs, rows[0].ended), (212, 1_795_001_800_000));
        assert_eq!((rows[2].me.spells, rows[2].me.trinket), ([4, 32], 3340));
    }

    #[test]
    fn a_preview_brings_the_players_loadout() {
        let me = &sample::history()[0].me;
        assert_eq!((me.level, me.spells, me.trinket), (20, [4, 14], 3364));
        assert_eq!((me.keystone, me.secondary_tree), (8230, 8400));
    }

    #[test]
    fn roles_survive_wrong_lane_guesses() {
        let game = client_game();
        let roles: Vec<_> = game.players.iter().filter(|l| game.is_ours(l)).map(|l| (l.champion, l.role.unwrap())).collect();
        // Listed out of order, with the support marked as a second carry and the jungler as mid.
        assert_eq!(
            roles,
            [(412, Role::Support), (24, Role::Top), (64, Role::Jungle), (222, Role::Bot), (103, Role::Mid)]
        );
        assert_eq!(game.opponent().unwrap().champion, 122);
        assert_eq!((game.me().champion, game.me().name.as_str()), (24, "Example"));
    }

    #[test]
    fn timeline_gives_gold_events_and_purchases_without_undone_ones() {
        let game = client_game();
        assert_eq!(game.frames.iter().map(|f| game.gold_lead(f)).collect::<Vec<_>>(), [0, -500, -3900]);
        assert_eq!(game.bought.iter().map(|b| b.1).collect::<Vec<_>>(), [1054, 3078, 3047]);
        let dd = demo_metadata();
        let ours: Vec<_> = game
            .events
            .iter()
            .map(|e| (describe(&dd, &game, e), e.team == game.me().team))
            .collect();
        assert_eq!(
            ours,
            [
                ("Darius killed Jax".to_string(), false),
                ("Lee Sin took the Infernal dragon".into(), true),
                ("The enemy team took a tower".into(), false),
            ]
        );
    }

    #[test]
    fn a_game_without_a_timeline_still_opens() {
        let v = client();
        let row = parse_history(&v["history"]).remove(0);
        let game = parse_game(&v["game"], &Value::Null, "", &row).unwrap();
        assert_eq!(game.me().champion, 24);
        assert!(game.frames.is_empty() && !game.knows_purchases());
        assert!(parse_game(&Value::Null, &Value::Null, "me", &row).is_none());
    }

    #[test]
    fn demo_accounts_are_never_treated_as_the_players_own() {
        let rows = json!([
            { "gameName": "Somebody", "tagLine": "EUW", "puuid": "x", "freeTierSummoner": true },
            { "gameName": "Example", "tagLine": "EUNE", "puuid": "y", "freeTierSummoner": false, "profileIconId": 29, "summonerLevel": 214 },
        ]);
        let linked = parse_linked(&rows);
        assert_eq!(linked.len(), 1);
        assert_eq!((linked[0].icon, linked[0].level), (29, 214));
        assert!(linked[0].is(&Player { riot_id: "example#eune".into(), icon: 0, level: 0, puuid: "other".into() }));
    }

    #[test]
    fn analysis_reads_the_players_side() {
        let a = sample::analysis();
        assert_eq!(a.game.players.len(), 10);
        let me = a.game.me();
        assert_eq!((me.champion, me.kills, me.deaths, me.assists, me.cs), (86, 12, 8, 7, 370));
        assert_eq!(a.game.opponent().unwrap().champion, 150);
        assert_eq!(a.odds.len(), a.game.frames.len());
        // They lost, so their chance ends near zero.
        assert!(a.odds.last().unwrap().win < 0.01);
        assert_eq!(a.key.len(), 5);
        assert!(a.key.is_sorted_by_key(|k| k.ms));
        assert!(a.game.events.iter().all(|e| e.swing.is_some()));
    }

    #[test]
    fn purchases_are_scored_in_the_slot_they_were_bought_for() {
        let (dd, report, book) = sample::build(&demo_metadata());
        let checks = check_items(&dd, &book, &sample::analysis().game, &report);
        let seen: Vec<_> = checks.iter().map(|c| (c.label, c.built.as_ref().unwrap().id, c.verdict)).collect();
        assert_eq!(seen[..4], [
            ("Start", 1055, Verdict::Match),
            ("1st item", 6631, Verdict::Match),
            ("Boots", 3009, Verdict::Match),
            ("2nd item", 3142, Verdict::Match),
        ]);
        assert_eq!((seen[4].0, seen[4].1), ("3rd item", 6699));
        assert!(matches!(seen[4].2, Verdict::Behind(gap) if (gap - 0.293).abs() < 0.001));
        assert_eq!(checks[4].others[0].id, 3046);
        assert_eq!((seen[5].0, seen[5].1, seen[6].1), ("4th item", 3036, 3031));
    }

    #[test]
    fn upgrades_count_as_the_item_that_was_bought() {
        let (_, _, book) = sample::build(&demo_metadata());
        assert_eq!(book.0[&3042], (ItemKind::Finished, 3004));
        assert_eq!(book.0[&3172], (ItemKind::Boots, 3006));
        assert_eq!(book.0[&3869], (ItemKind::Support, 3869));
        // Plain boots and components fill no slot.
        assert!(!book.0.contains_key(&1001) && !book.0.contains_key(&1036));
    }

    #[test]
    fn summary_leaves_out_remakes() {
        let rows = sample::history();
        assert_eq!(rows.iter().filter(|r| r.outcome == Outcome::Remake).count(), 1);
        let s = summarize(&rows, QueueFilter::All).unwrap();
        assert_eq!((s.form.len(), s.wins()), (rows.len() - 1, 7));
        assert_eq!(s.champions[0], Played { champion: 86, games: 8, wins: 3 });
        assert_eq!(summarize(&[], QueueFilter::All), None);
    }

    #[test]
    fn averages_never_mix_aram_with_summoners_rift() {
        // One ranked loss with 7 deaths, one ARAM win with 8, and a remake.
        let rows = parse_history(&client()["history"]);
        let all = summarize(&rows, QueueFilter::All).unwrap();
        assert_eq!(all.form, [false, true]);
        let rift = all.averages.unwrap();
        assert_eq!((rift.games, rift.deaths, rift.kda), (1, 7.0, 1.0));
        assert!((rift.cs_per_minute - 212.0 / 30.0).abs() < 1e-9);

        let aram = summarize(&rows, QueueFilter::Aram).unwrap().averages.unwrap();
        assert_eq!((aram.games, aram.deaths), (1, 8.0));

        let only_aram: Vec<GameRow> = rows.into_iter().filter(|r| r.queue == 450).collect();
        let s = summarize(&only_aram, QueueFilter::All).unwrap();
        assert_eq!((s.wins(), s.averages), (1, None));
    }

    #[test]
    fn percentages_round_to_the_nearest_whole() {
        assert_eq!([(7, 19), (1, 6), (1, 3), (1, 8), (5, 5), (0, 0)].map(|(n, of)| percent_of(n, of)), [37, 17, 33, 13, 100, 0]);
    }

    #[test]
    fn takeaways_name_the_moments_that_moved_the_game() {
        let (dd, report, book) = sample::build(&demo_metadata());
        let (rows, a) = (sample::history(), sample::analysis());
        let checks = check_items(&dd, &book, &a.game, &report);
        let notes = takeaways(&dd, &rows[0], &a.game, &a.key, None, &checks);
        assert!(notes[0].good && notes[0].title == "Great play at 25:41");
        assert_eq!(notes[0].detail, "Garen killed Jhin. Your chance to win rose 21 points.");
        assert!(!notes[1].good && notes[1].title == "Objective lost at 30:15");
        let item = notes.iter().find(|n| n.title.starts_with("5th item")).unwrap();
        assert_eq!(item.title, "5th item: Infinity Edge");
        assert_eq!(item.detail, "Dead Man's Plate adds 1.1 points more win probability there.");
    }

    #[test]
    fn words_for_time_and_gold() {
        assert_eq!((clock(1_541_277).as_str(), clock(5_000).as_str()), ("25:41", "0:05"));
        assert_eq!((short(-1340).as_str(), short(840).as_str()), ("\u{2212}1.3k", "840"));
        let day = 24 * 60 * MINUTE;
        let words: Vec<String> = [0, 12 * MINUTE, 60 * MINUTE, 5 * day, 21 * day].iter().map(|t| ago(0, *t)).collect();
        assert_eq!(words, ["Just now", "12 min ago", "1 hour ago", "5 days ago", "3 weeks ago"]);
    }
}
