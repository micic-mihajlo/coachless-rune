use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use reqwest::Method;
use reqwest::blocking::{Client, RequestBuilder, Response};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rune::Waker;

use crate::api::{array, float, ids, int, string};
use crate::coachless::{DDragonData, RecommendedBuild, Role, SpellDuo};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PickState {
    #[default]
    Waiting,
    /// Showing a champion without having locked it.
    Hovering,
    Locked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DraftPhase {
    /// Declaring intended picks, before bans.
    #[default]
    Planning,
    Banning,
    Picking,
    /// Everyone has locked in.
    Final,
}

/// The player's experience on a champion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mastery {
    pub champion_id: i64,
    pub level: i64,
    pub points: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summoner {
    pub game_name: String,
    pub tag_line: String,
    pub puuid: String,
    pub icon_id: i64,
    pub level: i64,
    /// Solo queue, such as "Emerald II, 43 LP". None when unranked.
    pub rank: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DraftSlot {
    pub cell_id: i64,
    pub state: PickState,
    /// Whether it is this player's turn right now.
    pub acting: bool,
    pub champion_id: i64,
    pub champion_name: String,
    pub champion_key: Option<String>,
    pub role: Option<Role>,
    pub is_local: bool,
}

#[derive(Clone, Debug, Default)]
pub struct LcuState {
    pub connected: bool,
    pub in_champ_select: bool,
    /// The game this draft is for. 0 when the client doesn't say.
    pub draft_id: i64,
    pub local_champion: Option<String>,
    pub local_role: Option<Role>,
    pub allies: Vec<DraftSlot>,
    pub enemies: Vec<DraftSlot>,
    pub ally_bans: Vec<i64>,
    pub enemy_bans: Vec<i64>,
    pub phase: DraftPhase,
    /// Milliseconds left in the current phase when it was polled.
    pub time_left_ms: i64,
    /// Blind pick and ARAM have no roles or enemy picks to advise on.
    pub has_roles: bool,
    /// Best champions first. Empty until loaded.
    pub mastery: Vec<Mastery>,
    /// Champions the player can pick now. Empty when unknown.
    pub pickable: Vec<i64>,
    pub summoner: Option<Summoner>,
}

/// Parse a Riot Client lockfile line (`name:pid:port:password:protocol`).
pub fn parse_lockfile_contents(raw: &str) -> Option<(u16, String, String)> {
    let parts: Vec<&str> = raw.trim().split(':').collect();
    if parts.len() != 5 {
        return None;
    }
    let port = parts[2].parse::<u16>().ok()?;
    if parts[3].is_empty() || parts[4].is_empty() {
        return None;
    }
    Some((port, parts[3].to_string(), parts[4].to_string()))
}

/// Where Riot records the games it has installed.
const INSTALLS: &str = r"C:\ProgramData\Riot Games\RiotClientInstalls.json";

const USUAL_FOLDERS: [&str; 4] = [
    r"C:\Riot Games\League of Legends",
    r"D:\Riot Games\League of Legends",
    r"E:\Riot Games\League of Legends",
    r"C:\Program Files\Riot Games\League of Legends",
];

/// Install folders listed in Riot's `RiotClientInstalls.json`.
fn install_folders(raw: &str) -> Vec<PathBuf> {
    let installs: Value = serde_json::from_str(raw).unwrap_or_default();
    installs["associated_client"]
        .as_object()
        .map(|clients| clients.keys().filter(|k| !k.trim().is_empty()).map(PathBuf::from).collect())
        .unwrap_or_default()
}

fn read_lockfile(path: &Path) -> Option<(u16, String, String)> {
    parse_lockfile_contents(&std::fs::read_to_string(path).ok()?)
}

fn find_lockfile() -> Option<(u16, String, String)> {
    if let Ok(custom) = std::env::var("LEAGUE_LOCKFILE")
        && !custom.trim().is_empty()
        && let Some(found) = read_lockfile(Path::new(&custom))
    {
        return Some(found);
    }
    let mut folders = std::fs::read_to_string(INSTALLS)
        .map(|raw| install_folders(&raw))
        .unwrap_or_default();
    for usual in USUAL_FOLDERS {
        if !folders.iter().any(|f| f == Path::new(usual)) {
            folders.push(usual.into());
        }
    }
    // A crashed client leaves its lockfile behind, so with several installs the newest is the live one.
    folders
        .iter()
        .filter_map(|folder| {
            let path = folder.join("lockfile");
            let written = std::fs::metadata(&path).ok()?.modified().ok()?;
            Some((written, read_lockfile(&path)?))
        })
        .max_by_key(|(written, _)| *written)
        .map(|(_, found)| found)
}

fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}

/// A seat in the draft. The client uses -1 for "nobody".
fn cell(v: &Value) -> Option<i64> {
    v.as_i64().filter(|c| *c >= 0)
}

/// Champion IDs, without the zero and negative placeholders for "none".
fn champion_ids(v: &Value) -> Vec<i64> {
    let mut found = ids(v);
    found.retain(|id| *id > 0);
    found
}

/// Milliseconds left at `now_ms`. The client reports the time left as of `internalNowInEpochMs`,
/// which is when the draft last changed rather than when it was asked.
fn time_left_ms(timer: &Value, now_ms: i64) -> i64 {
    if flag(&timer["isInfinite"]) {
        return 0;
    }
    let reported_at = float(&timer["internalNowInEpochMs"]) as i64;
    let elapsed = if reported_at > 0 { now_ms.saturating_sub(reported_at).max(0) } else { 0 };
    (float(&timer["adjustedTimeLeftInPhase"]) as i64).saturating_sub(elapsed).max(0)
}

fn draft_phase(session: &Value, actions: &[&Value]) -> DraftPhase {
    let named = session["timer"]["phase"].as_str().unwrap_or_default();
    match named {
        "PLANNING" => return DraftPhase::Planning,
        "FINALIZATION" | "GAME_STARTING" => return DraftPhase::Final,
        _ => {}
    }
    // The client calls bans and picks one phase; the turn being taken tells them apart.
    let mut turns = actions
        .iter()
        .filter(|a| matches!(a["type"].as_str(), Some("pick" | "ban")) && !flag(&a["completed"]));
    let turn = turns
        .clone()
        .find(|a| flag(&a["isInProgress"]))
        .or_else(|| turns.next());
    match turn {
        Some(a) if a["type"] == "ban" => DraftPhase::Banning,
        Some(_) => DraftPhase::Picking,
        None if actions.iter().any(|a| a["type"] == "pick") => DraftPhase::Final,
        None if named == "BAN_PICK" => DraftPhase::Picking,
        None => DraftPhase::Planning,
    }
}

/// Parse a `/lol-champ-select/v1/session` JSON payload into `LcuState`.
///
/// The payload can identify the other players, which ranked hides on purpose. Never read their
/// names, summoner IDs or puuids here.
pub fn parse_champ_select_session(session: &Value, dd: &DDragonData) -> LcuState {
    let local_cell = cell(&session["localPlayerCellId"]);
    let actions: Vec<&Value> = array(&session["actions"]).iter().flat_map(array).collect();
    let phase = draft_phase(session, &actions);
    let has_picks = actions.iter().any(|a| a["type"] == "pick");
    let locked_by_other = |id: i64, seat: Option<i64>| {
        actions.iter().any(|a| {
            a["type"] == "pick"
                && flag(&a["completed"])
                && int(&a["championId"]) == id
                && cell(&a["actorCellId"]) != seat
        })
    };

    let mut ally_bans = champion_ids(&session["bans"]["myTeamBans"]);
    let mut enemy_bans = champion_ids(&session["bans"]["theirTeamBans"]);
    for act in actions.iter().filter(|a| a["type"] == "ban" && flag(&a["completed"])) {
        let id = int(&act["championId"]);
        let is_ally = act["isAllyAction"].as_bool().unwrap_or_else(|| {
            let actor = cell(&act["actorCellId"]);
            actor.is_some() && array(&session["myTeam"]).iter().any(|m| cell(&m["cellId"]) == actor)
        });
        let bans = if is_ally { &mut ally_bans } else { &mut enemy_bans };
        if id > 0 && !bans.contains(&id) {
            bans.push(id);
        }
    }

    let parse_slot = |member: &Value| -> DraftSlot {
        let seat = cell(&member["cellId"]);
        let (mut locked, mut locked_id, mut hovered, mut banning) = (false, 0, 0, 0);
        let mut acting = false;
        for act in actions
            .iter()
            .filter(|a| seat.is_some() && cell(&a["actorCellId"]) == seat)
        {
            let id = int(&act["championId"]);
            let done = flag(&act["completed"]);
            match act["type"].as_str() {
                Some("pick") if done => (locked, locked_id) = (true, id),
                Some("pick") if id > 0 => hovered = id,
                Some("ban") if !done => banning = id,
                Some("pick" | "ban") => {}
                _ => continue,
            }
            acting |= !done && flag(&act["isInProgress"]);
        }

        // The team list follows trades, so it wins over the champion that was first locked.
        let shown = int(&member["championId"]);
        // ARAM deals champions without anyone taking a pick turn.
        let dealt = phase == DraftPhase::Final || !has_picks && phase != DraftPhase::Planning;
        let (champion_id, locked) = if locked {
            (if shown > 0 { shown } else { locked_id.max(0) }, true)
        } else if shown > 0 && dealt {
            (shown, true)
        } else {
            let hover = [shown, hovered, int(&member["championPickIntent"])]
                .into_iter()
                .find(|id| {
                    *id > 0
                        && *id != banning
                        && !ally_bans.contains(id)
                        && !enemy_bans.contains(id)
                        && !locked_by_other(*id, seat)
                });
            (hover.unwrap_or(0), false)
        };
        let (champion_name, champion_key) = if champion_id > 0 {
            (dd.champ_name(champion_id), dd.champ_key_opt(champion_id))
        } else {
            ("Picking".into(), None)
        };
        DraftSlot {
            cell_id: seat.unwrap_or(-1),
            state: match (champion_id > 0, locked) {
                (false, _) => PickState::Waiting,
                (true, false) => PickState::Hovering,
                (true, true) => PickState::Locked,
            },
            acting: acting && matches!(phase, DraftPhase::Banning | DraftPhase::Picking),
            champion_id,
            champion_name,
            champion_key,
            role: member["assignedPosition"].as_str().and_then(Role::from_lcu_position),
            is_local: seat.is_some() && seat == local_cell,
        }
    };

    let allies: Vec<DraftSlot> = array(&session["myTeam"]).iter().map(parse_slot).collect();
    let enemies: Vec<DraftSlot> = array(&session["theirTeam"]).iter().map(parse_slot).collect();

    let local = allies.iter().find(|s| s.is_local);
    let local_role = local.and_then(|s| s.role);
    let local_champion = local
        .filter(|s| s.champion_id > 0)
        .map(|s| s.champion_name.clone());

    LcuState {
        connected: true,
        in_champ_select: true,
        draft_id: int(&session["gameId"]),
        local_champion,
        local_role,
        has_roles: !flag(&session["benchEnabled"]) && allies.iter().any(|s| s.role.is_some()),
        allies,
        enemies,
        ally_bans,
        enemy_bans,
        phase,
        time_left_ms: time_left_ms(&session["timer"], 0),
        ..Default::default()
    }
}

/// Parse `/lol-champion-mastery/v1/local-player/champion-mastery`, best champions first.
fn parse_mastery(list: &Value) -> Vec<Mastery> {
    let mut mastery: Vec<Mastery> = array(list)
        .iter()
        .map(|m| Mastery {
            champion_id: int(&m["championId"]),
            level: int(&m["championLevel"]),
            points: int(&m["championPoints"]),
        })
        .filter(|m| m.champion_id > 0)
        .collect();
    mastery.sort_by_key(|m| std::cmp::Reverse(m.points));
    mastery
}

/// Parse `/lol-summoner/v1/current-summoner`. None until someone is signed in.
fn parse_summoner(v: &Value) -> Option<Summoner> {
    let puuid = v["puuid"].as_str().filter(|p| !p.is_empty())?;
    Some(Summoner {
        game_name: string(&v["gameName"]),
        tag_line: string(&v["tagLine"]),
        puuid: puuid.to_string(),
        icon_id: int(&v["profileIconId"]),
        level: int(&v["summonerLevel"]),
        rank: None,
    })
}

/// Solo queue rank from `/lol-ranked/v1/current-ranked-stats`. None when unranked.
fn parse_rank(stats: &Value) -> Option<String> {
    let solo = &stats["queueMap"]["RANKED_SOLO_5x5"];
    let mut rank = solo["tier"].as_str()?.to_ascii_lowercase();
    if matches!(rank.as_str(), "" | "none" | "unranked") {
        return None;
    }
    // Master and above have no divisions, though the client may still send one.
    let has_division = !matches!(rank.as_str(), "master" | "grandmaster" | "challenger");
    if let Some(first) = rank.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    if let Some(division) = solo["division"].as_str().filter(|d| has_division && !matches!(*d, "" | "NA")) {
        rank.push(' ');
        rank.push_str(division);
    }
    Some(format!("{rank}, {} LP", int(&solo["leaguePoints"])))
}

/// How long the player's own details stay fresh. They only change after a game.
const PROFILE_FRESH: Duration = Duration::from_secs(5 * 60);
/// How soon to ask again when something was missing, such as while League is still signing in.
const PROFILE_RETRY: Duration = Duration::from_secs(10);

/// The player's own details, kept for as long as the client runs.
#[derive(Default)]
struct Profile {
    summoner: Option<Summoner>,
    mastery: Vec<Mastery>,
    /// Whether the last load got everything.
    complete: bool,
    next_load: Option<Instant>,
}

impl Profile {
    fn refresh(&mut self, client: &LeagueClient, in_champ_select: bool, now: Instant) {
        // Nothing here changes during a draft, so a full profile is left alone until it ends.
        if self.next_load.is_some_and(|due| now < due) || (in_champ_select && self.complete) {
            return;
        }
        self.complete = self.load(client);
        self.next_load = Some(now + if self.complete { PROFILE_FRESH } else { PROFILE_RETRY });
    }

    /// Keeps earlier details for any part that fails. Returns whether everything loaded.
    fn load(&mut self, client: &LeagueClient) -> bool {
        let summoner = client.read("/lol-summoner/v1/current-summoner");
        let Some(mut summoner) = summoner.ok().and_then(|v| parse_summoner(&v)) else {
            return false;
        };
        let rank = client.read("/lol-ranked/v1/current-ranked-stats");
        let mastery = client.read("/lol-champion-mastery/v1/local-player/champion-mastery");
        let complete = rank.is_ok() && mastery.is_ok();
        summoner.rank = match rank {
            Ok(stats) => parse_rank(&stats),
            Err(_) => self.summoner.take().and_then(|s| s.rank),
        };
        self.summoner = Some(summoner);
        if let Ok(list) = mastery {
            self.mastery = parse_mastery(&list);
        }
        complete
    }
}

/// The client found last, reused until its port or password changes.
static CURRENT: Mutex<Option<Arc<LeagueClient>>> = Mutex::new(None);

/// A connection to the League client running on this PC.
struct LeagueClient {
    http: Client,
    base: String,
    auth: String,
    profile: Mutex<Profile>,
}

impl LeagueClient {
    fn new(port: u16, password: &str, protocol: &str) -> Option<Self> {
        // The client serves loopback only, with a certificate Riot signs itself.
        let http = Client::builder()
            .danger_accept_invalid_certs(true)
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .ok()?;
        Some(Self {
            http,
            base: Self::base(port, protocol),
            auth: Self::auth(password),
            profile: Mutex::default(),
        })
    }

    fn base(port: u16, protocol: &str) -> String {
        format!("{protocol}://127.0.0.1:{port}")
    }

    fn auth(password: &str) -> String {
        format!("Basic {}", STANDARD.encode(format!("riot:{password}")))
    }

    fn running() -> Option<Arc<Self>> {
        let lockfile = find_lockfile();
        let mut current = CURRENT.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((port, password, protocol)) = lockfile else {
            *current = None;
            return None;
        };
        let same = current
            .as_ref()
            .is_some_and(|c| c.base == Self::base(port, &protocol) && c.auth == Self::auth(&password));
        if !same {
            *current = Self::new(port, &password, &protocol).map(Arc::new);
        }
        current.clone()
    }

    fn send(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Response, String> {
        let mut req = self.request(method, path);
        if let Some(body) = body {
            req = req.json(body);
        }
        req.send().map_err(|_| NOT_RESPONDING.to_string())
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .header("Authorization", &self.auth)
    }

    fn read(&self, path: &str) -> Result<Value, String> {
        Self::json(self.request(Method::GET, path))
    }

    fn json(req: RequestBuilder) -> Result<Value, String> {
        let resp = req.send().map_err(|_| NOT_RESPONDING.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("League refused the request ({}).", resp.status().as_u16()));
        }
        resp.json()
            .map_err(|_| "League sent an unexpected response.".to_string())
    }

    fn write(&self, method: Method, path: &str, body: &Value) -> Result<(), String> {
        let resp = self.send(method, path, Some(body))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(format!("League refused the change ({}).", resp.status().as_u16()))
        }
    }
}

const NOT_RESPONDING: &str = "The League client isn't responding.";

/// Reads one path, such as `/lol-match-history/v1/...`, from the running League client.
pub fn read_client(path: &str) -> Result<Value, String> {
    let client = LeagueClient::running().ok_or("League isn't open. Open the League client, then try again.")?;
    // The client fetches match history from Riot the first time, which outlasts the usual limit.
    LeagueClient::json(client.request(Method::GET, path).timeout(Duration::from_secs(20)))
}

/// Work with the League client, one job at a time on a thread of its own. `rune::Latest` workers
/// share a few threads, where slow Coachless requests would hold up the draft and imports.
pub struct ClientJob<T> {
    running: Option<(Arc<Mutex<Option<T>>>, JoinHandle<()>)>,
    waker: Option<Waker>,
}

impl<T> Default for ClientJob<T> {
    fn default() -> Self {
        Self { running: None, waker: None }
    }
}

impl<T: Send + 'static> ClientJob<T> {
    /// Called each time an answer is ready.
    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    /// Starts `work`. False, without running it, while an earlier job's answer is still to come.
    pub fn start(&mut self, work: impl FnOnce() -> T + Send + 'static) -> bool {
        if self.running.is_some() {
            return false;
        }
        let answer = Arc::new(Mutex::new(None));
        let (slot, waker) = (answer.clone(), self.waker.clone());
        let thread = std::thread::spawn(move || {
            let done = work();
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(done);
            if let Some(waker) = waker {
                waker();
            }
        });
        self.running = Some((answer, thread));
        true
    }

    /// The answer, once.
    pub fn take(&mut self) -> Option<T> {
        let (slot, thread) = self.running.as_ref()?;
        // Asked first, so a finished thread without an answer can only have panicked.
        let finished = thread.is_finished();
        let answer = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        if finished || answer.is_some() {
            self.running = None;
        }
        answer
    }
}

pub fn poll_lcu(dd: &DDragonData) -> LcuState {
    LeagueClient::running().map_or_else(LcuState::default, |client| {
        poll_client(&client, dd, Instant::now())
    })
}

fn poll_client(client: &LeagueClient, dd: &DDragonData, now: Instant) -> LcuState {
    // A lockfile can outlive a crashed client, so no answer means not connected.
    let Ok(resp) = client.send(Method::GET, "/lol-champ-select/v1/session", None) else {
        return LcuState::default();
    };
    // Outside champ select the client answers 404.
    let session = if resp.status().is_success() {
        resp.json::<Value>().ok().filter(Value::is_object)
    } else {
        None
    };
    let mut state = match &session {
        Some(session) => {
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64);
            LcuState {
                time_left_ms: time_left_ms(&session["timer"], now_ms),
                pickable: client
                    .read("/lol-champ-select/v1/pickable-champion-ids")
                    .map(|v| champion_ids(&v))
                    .unwrap_or_default(),
                ..parse_champ_select_session(session, dd)
            }
        }
        None => LcuState { connected: true, ..Default::default() },
    };
    let mut profile = client.profile.lock().unwrap_or_else(PoisonError::into_inner);
    profile.refresh(client, state.in_champ_select, now);
    state.mastery = profile.mastery.clone();
    state.summoner = profile.summoner.clone();
    state
}

/// Pages this app creates start with this, so an import only ever replaces its own page.
const PAGE_PREFIX: &str = "Coachless: ";

/// A rune page and spell pair ready to send to the client.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportPlan {
    pub title: String,
    pub primary_tree: i64,
    pub secondary_tree: i64,
    /// Six runes, then the three shards.
    pub perks: Vec<i64>,
    pub spells: Option<[i64; 2]>,
}

impl ImportPlan {
    pub fn new(champion: &str, build: &RecommendedBuild, spells: Option<&SpellDuo>) -> Option<Self> {
        if build.runes.len() != 6 || build.shards.len() != 3 {
            return None;
        }
        Some(Self {
            title: format!("{PAGE_PREFIX}{champion}, {}", build.keystone),
            primary_tree: build.primary_tree,
            secondary_tree: build.secondary_tree,
            perks: build.runes.iter().chain(&build.shards).copied().collect(),
            spells: spells.and_then(|d| d.spell_ids.as_slice().try_into().ok()),
        })
    }
}

/// What an import changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Imported {
    /// Spells can only be set during champ select.
    pub spells: bool,
}

pub fn import_build(plan: &ImportPlan) -> Result<Imported, String> {
    let client = LeagueClient::running().ok_or("Open the League client first, then import.")?;
    import_with(&client, plan)
}

fn import_with(client: &LeagueClient, plan: &ImportPlan) -> Result<Imported, String> {
    let pages = client.read("/lol-perks/v1/pages")?;
    let pages = pages.as_array().map(Vec::as_slice).unwrap_or_default();
    let own: Vec<&Value> = pages
        .iter()
        .filter(|p| p["isDeletable"].as_bool().unwrap_or(false))
        .collect();
    let body = json!({
        "name": plan.title,
        "primaryStyleId": plan.primary_tree,
        "subStyleId": plan.secondary_tree,
        "selectedPerkIds": plan.perks,
        "current": true,
    });
    let ours = own
        .iter()
        .find(|p| p["name"].as_str().is_some_and(|n| n.starts_with(PAGE_PREFIX)))
        .and_then(|p| p["id"].as_i64());
    if let Some(id) = ours {
        client.write(Method::PUT, &format!("/lol-perks/v1/pages/{id}"), &body)?;
        client.write(Method::PUT, "/lol-perks/v1/currentpage", &json!(id))?;
    } else {
        let limit = client.read("/lol-perks/v1/inventory")?["ownedPageCount"].as_u64();
        if limit.is_some_and(|l| own.len() as u64 >= l) {
            return Err("All your rune pages are in use. Delete one in League, then import again.".into());
        }
        client.write(Method::POST, "/lol-perks/v1/pages", &body)?;
    }

    let Some(spells) = plan.spells else {
        return Ok(Imported { spells: false });
    };
    const SELECTION: &str = "/lol-champ-select/v1/session/my-selection";
    let Ok(current) = client.read(SELECTION) else {
        return Ok(Imported { spells: false });
    };
    let [first, second] = keep_spell_keys(spells, &current);
    client
        .write(Method::PATCH, SELECTION, &json!({ "spell1Id": first, "spell2Id": second }))
        .map_err(|e| format!("Runes imported, but not summoner spells. {e}"))?;
    Ok(Imported { spells: true })
}

/// Leaves a spell the player already has on the key they have it on (usually Flash).
fn keep_spell_keys([a, b]: [i64; 2], current: &Value) -> [i64; 2] {
    if current["spell1Id"].as_i64() == Some(b) || current["spell2Id"].as_i64() == Some(a) {
        [b, a]
    } else {
        [a, b]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[test]
    fn test_parse_lockfile_contents() {
        assert_eq!(
            parse_lockfile_contents("LeagueClient:12345:54321:secretPass123:https\r\n"),
            Some((54321, "secretPass123".into(), "https".into()))
        );
        assert_eq!(parse_lockfile_contents("bad:format"), None);
        assert_eq!(parse_lockfile_contents("LeagueClient:123:notaport:pw:https"), None);
        assert_eq!(parse_lockfile_contents("LeagueClient:123:54321::https"), None);
        assert_eq!(parse_lockfile_contents(""), None);
    }

    #[test]
    fn test_parse_champ_select_session() {
        let mut dd = DDragonData::default();
        dd.champs_by_id.insert(96, "Kog'Maw".into());
        dd.champ_key_by_id.insert(96, "KogMaw".into());
        dd.champs_by_id.insert(119, "Draven".into());
        dd.champ_key_by_id.insert(119, "Draven".into());
        dd.champs_by_id.insert(111, "Nautilus".into());
        dd.champ_key_by_id.insert(111, "Nautilus".into());

        let session = json!({
            "localPlayerCellId": 1,
            "myTeam": [
                { "cellId": 1, "championId": 96, "assignedPosition": "bottom" },
                { "cellId": 2, "championId": 0, "championPickIntent": 111, "assignedPosition": "utility" }
            ],
            "theirTeam": [
                { "cellId": 6, "championId": 0, "assignedPosition": "bottom" },
                { "cellId": 7, "championId": 0, "assignedPosition": "top" }
            ],
            "actions": [
                [
                    { "type": "pick", "actorCellId": 6, "championId": 119 }
                ]
            ]
        });

        let state = parse_champ_select_session(&session, &dd);
        assert!(state.connected);
        assert!(state.in_champ_select);
        assert_eq!(state.local_champion.as_deref(), Some("Kog'Maw"));
        assert_eq!(state.local_role, Some(Role::Bot));

        assert_eq!(state.allies.len(), 2);
        assert_eq!(state.allies[0].champion_id, 96);
        assert_eq!(state.allies[0].champion_key.as_deref(), Some("KogMaw"));
        assert!(state.allies[0].is_local);

        assert_eq!(state.allies[1].champion_id, 111);
        assert_eq!(state.allies[1].champion_key.as_deref(), Some("Nautilus"));
        assert_eq!(state.allies[1].role, Some(Role::Support));

        assert_eq!(state.enemies[0].champion_id, 119);
        assert_eq!(state.enemies[0].champion_key.as_deref(), Some("Draven"));
        assert_eq!(state.enemies[1].champion_id, 0);
        assert_eq!(state.enemies[1].champion_name, "Picking");
        assert_eq!(state.enemies[1].champion_key, None);
    }

    // Every payload below, and each `lcu_synthetic_*.json`, is hand-written in the client's
    // documented shape. None were recorded from a real draft or player.

    fn synthetic(raw: &str) -> Value {
        serde_json::from_str(raw).unwrap()
    }

    fn picking() -> Value {
        synthetic(include_str!("fixtures/lcu_synthetic_picking.json"))
    }

    fn profile() -> Value {
        synthetic(include_str!("fixtures/lcu_synthetic_profile.json"))
    }

    fn parse(session: &Value) -> LcuState {
        parse_champ_select_session(session, &DDragonData::default())
    }

    fn picks(team: &[DraftSlot]) -> Vec<(i64, PickState, bool)> {
        team.iter().map(|s| (s.champion_id, s.state, s.acting)).collect()
    }

    #[test]
    fn picking_separates_locks_hovers_and_bans() {
        use PickState::*;
        let state = parse(&picking());
        assert_eq!(state.phase, DraftPhase::Picking);
        assert_eq!(state.time_left_ms, 21_500);
        assert!(state.has_roles);
        assert_eq!(state.local_role, Some(Role::Mid));
        assert_eq!(
            picks(&state.allies),
            [
                (86, Locked, false),
                (254, Hovering, true),
                (103, Hovering, false),
                // Intended a champion that has since been banned.
                (0, Waiting, false),
                (0, Waiting, false),
            ]
        );
        assert_eq!(
            picks(&state.enemies),
            [
                (64, Locked, false),
                (0, Waiting, true),
                (0, Waiting, false),
                (0, Waiting, false),
                (0, Waiting, false),
            ]
        );
        assert_eq!(state.allies[2].cell_id, 2);
        assert!(state.allies[2].is_local);
        assert!(state.enemies.iter().all(|s| s.role.is_none() && !s.is_local));
        // One ban is only in the actions, and one is in both places.
        assert_eq!(state.ally_bans, [157, 238]);
        assert_eq!(state.enemy_bans, [555]);
    }

    #[test]
    fn a_hover_is_lost_once_someone_else_locks_it() {
        let mut session = json!({
            "gameId": 5_123_456_789_i64,
            "localPlayerCellId": 0,
            "timer": { "phase": "BAN_PICK" },
            "myTeam": [{ "cellId": 0, "championId": 0, "championPickIntent": 64, "assignedPosition": "jungle" }],
            "theirTeam": [{ "cellId": 5, "championId": 0 }],
            "actions": [[
                { "type": "pick", "actorCellId": 5, "championId": 64, "completed": false, "isInProgress": true },
                { "type": "pick", "actorCellId": 0, "championId": 0, "completed": false, "isInProgress": false }
            ]]
        });
        let before = parse(&session);
        assert_eq!(before.draft_id, 5_123_456_789);
        assert_eq!(picks(&before.allies), [(64, PickState::Hovering, false)]);

        session["actions"][0][0]["completed"] = json!(true);
        let after = parse(&session);
        assert_eq!(picks(&after.allies), [(0, PickState::Waiting, false)]);
        assert_eq!(picks(&after.enemies)[0].1, PickState::Locked);
        assert_eq!(after.local_champion, None);
    }

    #[test]
    fn client_jobs_run_one_at_a_time() {
        use std::sync::mpsc::channel;
        let limit = Duration::from_secs(10);
        let (woken, wakes) = channel();
        let woken = Mutex::new(woken);
        let mut job = ClientJob::default();
        job.set_waker(Arc::new(move || woken.lock().unwrap().send(()).unwrap()));

        let (open, gate) = channel::<()>();
        assert!(job.start(move || {
            gate.recv().unwrap();
            1
        }));
        assert!(!job.start(|| 2));
        assert_eq!(job.take(), None);
        open.send(()).unwrap();
        wakes.recv_timeout(limit).unwrap();
        assert_eq!((job.take(), job.take()), (Some(1), None));
        assert!(job.start(|| 3));
        wakes.recv_timeout(limit).unwrap();
        assert_eq!(job.take(), Some(3));
    }

    #[test]
    fn a_ban_being_chosen_is_never_a_pick() {
        let state = parse(&json!({
            "localPlayerCellId": 0,
            "timer": { "phase": "BAN_PICK" },
            "myTeam": [
                { "cellId": 0, "championId": 555, "championPickIntent": 254, "assignedPosition": "jungle" },
                { "cellId": 1, "championId": 0, "championPickIntent": 0, "assignedPosition": "top" }
            ],
            "theirTeam": [{ "cellId": 5, "championId": 0 }],
            "actions": [
                [
                    { "type": "ban", "actorCellId": 0, "championId": 555, "completed": false, "isInProgress": true, "isAllyAction": true },
                    { "type": "ban", "actorCellId": 1, "championId": 238, "completed": true, "isInProgress": false },
                    { "type": "ban", "actorCellId": 5, "championId": 11, "completed": true, "isInProgress": false },
                    { "type": "ban", "actorCellId": 5, "championId": -1, "completed": true, "isInProgress": false }
                ],
                [{ "type": "pick", "actorCellId": 0, "championId": 0, "completed": false, "isInProgress": false }]
            ]
        }));
        assert_eq!(state.phase, DraftPhase::Banning);
        assert_eq!(picks(&state.allies), [(254, PickState::Hovering, true), (0, PickState::Waiting, false)]);
        assert_eq!(picks(&state.enemies), [(0, PickState::Waiting, false)]);
        assert_eq!(state.ally_bans, [238]);
        assert_eq!(state.enemy_bans, [11]);
    }

    #[test]
    fn planning_shows_intents_as_hovers_with_nobody_acting() {
        let mut session = picking();
        session["timer"]["phase"] = json!("PLANNING");
        session["bans"] = json!({});
        session["actions"] = json!([
            [{ "type": "ban", "actorCellId": 2, "championId": 0, "completed": false, "isInProgress": true }],
            [{ "type": "pick", "actorCellId": 2, "championId": 0, "completed": false, "isInProgress": false }]
        ]);
        let state = parse(&session);
        assert_eq!(state.phase, DraftPhase::Planning);
        assert_eq!(picks(&state.allies)[2], (103, PickState::Hovering, false));
        assert_eq!(picks(&state.allies)[3], (157, PickState::Hovering, false));
    }

    #[test]
    fn final_phase_follows_trades() {
        let state = parse(&json!({
            "localPlayerCellId": 0,
            "timer": { "phase": "FINALIZATION" },
            "myTeam": [{ "cellId": 0, "championId": 99, "assignedPosition": "middle" }],
            "theirTeam": [{ "cellId": 5, "championId": 0, "assignedPosition": "" }],
            "actions": [[
                { "type": "pick", "actorCellId": 0, "championId": 25, "completed": true },
                { "type": "pick", "actorCellId": 5, "championId": 64, "completed": true }
            ]]
        }));
        assert_eq!(state.phase, DraftPhase::Final);
        assert_eq!(picks(&state.allies), [(99, PickState::Locked, false)]);
        assert_eq!(picks(&state.enemies), [(64, PickState::Locked, false)]);
    }

    #[test]
    fn every_pick_locked_is_final_before_the_client_says_so() {
        let state = parse(&json!({
            "timer": { "phase": "BAN_PICK" },
            "actions": [[{ "type": "pick", "actorCellId": 0, "championId": 25, "completed": true }]]
        }));
        assert_eq!(state.phase, DraftPhase::Final);
    }

    #[test]
    fn blind_pick_and_aram_have_no_roles() {
        let blind = parse(&json!({
            "localPlayerCellId": 0,
            "timer": { "phase": "BAN_PICK" },
            "myTeam": [{ "cellId": 0, "championId": 222, "assignedPosition": "" }],
            "theirTeam": [],
            "actions": [[{ "type": "pick", "actorCellId": 0, "championId": 222, "completed": false, "isInProgress": true }]]
        }));
        assert!(!blind.has_roles);
        assert_eq!(blind.local_role, None);
        assert_eq!(picks(&blind.allies), [(222, PickState::Hovering, true)]);

        let aram = parse(&json!({
            "localPlayerCellId": 0,
            "benchEnabled": true,
            "timer": { "phase": "BAN_PICK" },
            "myTeam": [{ "cellId": 0, "championId": 222, "assignedPosition": "" }],
            "actions": []
        }));
        assert!(!aram.has_roles);
        assert_eq!(picks(&aram.allies), [(222, PickState::Locked, false)]);
    }

    #[test]
    fn missing_or_malformed_fields_become_defaults() {
        let empty = parse(&json!({}));
        assert!(empty.in_champ_select && empty.allies.is_empty() && !empty.has_roles);
        assert_eq!(empty.draft_id, 0);
        assert_eq!((empty.phase, empty.time_left_ms), (DraftPhase::Planning, 0));

        let odd = parse(&json!({
            "localPlayerCellId": null,
            "timer": "soon",
            "bans": [1, 2],
            "myTeam": [{}, 7, { "cellId": "one", "championId": "Ahri", "assignedPosition": 3 }],
            "theirTeam": { "cellId": 5 },
            "actions": [null, { "type": "pick" }, [3, { "type": "pick" }, { "type": "ban", "completed": true }]]
        }));
        assert_eq!(odd.allies.len(), 3);
        // Seats without an ID must not all count as the player.
        assert!(odd.allies.iter().all(|s| s.champion_id == 0 && s.cell_id == -1 && !s.is_local));
        assert!(odd.enemies.is_empty() && odd.ally_bans.is_empty() && odd.enemy_bans.is_empty());
    }

    #[test]
    fn time_left_counts_from_when_the_client_measured_it() {
        let timer = json!({ "adjustedTimeLeftInPhase": 20_000, "internalNowInEpochMs": 1_000_000 });
        assert_eq!(time_left_ms(&timer, 1_006_000), 14_000);
        assert_eq!(time_left_ms(&timer, 1_050_000), 0);
        assert_eq!(time_left_ms(&timer, 900_000), 20_000);
        assert_eq!(time_left_ms(&json!({ "adjustedTimeLeftInPhase": 9_000.5 }), 1_000_000), 9_000);
        assert_eq!(time_left_ms(&json!({ "adjustedTimeLeftInPhase": 9_000, "isInfinite": true }), 0), 0);
    }

    #[test]
    fn install_folders_come_from_riots_metadata() {
        let raw = r#"{
            "associated_client": {
                "C:/Riot Games/League of Legends/": "C:/Riot Games/Riot Client/RiotClientServices.exe",
                "F:/Games/League of Legends/": "C:/Riot Games/Riot Client/RiotClientServices.exe"
            },
            "rc_default": "C:/Riot Games/Riot Client/RiotClientServices.exe"
        }"#;
        assert_eq!(
            install_folders(raw),
            [Path::new("C:/Riot Games/League of Legends"), Path::new("F:/Games/League of Legends")]
        );
        assert!(install_folders("{}").is_empty());
        assert!(install_folders(r#"{ "associated_client": [] }"#).is_empty());
        assert!(install_folders("not json").is_empty());
    }

    #[test]
    fn mastery_is_sorted_and_skips_bad_entries() {
        let mastery = parse_mastery(&profile()["mastery"]);
        assert_eq!(
            mastery,
            [
                Mastery { champion_id: 103, level: 12, points: 140_250 },
                Mastery { champion_id: 254, level: 5, points: 31_000 },
                Mastery { champion_id: 86, level: 0, points: 0 },
            ]
        );
        assert!(parse_mastery(&json!({ "error": true })).is_empty());
    }

    #[test]
    fn rank_reads_like_the_client_shows_it() {
        let solo = |tier: &str, division: &str| {
            parse_rank(&json!({ "queueMap": { "RANKED_SOLO_5x5": {
                "tier": tier, "division": division, "leaguePoints": 43
            } } }))
        };
        assert_eq!(parse_rank(&profile()["ranked"]).as_deref(), Some("Emerald II, 43 LP"));
        assert_eq!(solo("GRANDMASTER", "I").as_deref(), Some("Grandmaster, 43 LP"));
        assert_eq!(solo("", "NA"), None);
        assert_eq!(solo("NONE", "NA"), None);
        assert_eq!(parse_rank(&json!({})), None);
    }

    /// A stand-in League client on loopback. `reply` gets the method, path and body.
    fn serve(reply: impl Fn(&str, &str, &str) -> Option<Value> + Send + 'static) -> LeagueClient {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                    if head.is_empty() {
                        head = line;
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let mut parts = head.split_whitespace();
                let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let body = String::from_utf8(body).unwrap();
                let (status, text) = match reply(method, path, &body) {
                    Some(v) => ("200 OK", v.to_string()),
                    None => ("404 Not Found", "{}".into()),
                };
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                )
                .unwrap();
            }
        });
        LeagueClient::new(port, "pw", "http").unwrap()
    }

    /// Serves the synthetic player, plus `session` when there is a draft, and logs every request.
    fn signed_in_client(session: Option<Value>) -> (LeagueClient, Arc<Mutex<Vec<String>>>) {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let player = profile();
        let client = serve(move |method, path, _| {
            log.lock().unwrap().push(format!("{method} {path}"));
            match path {
                "/lol-champ-select/v1/session" => session.clone(),
                "/lol-champ-select/v1/pickable-champion-ids" => Some(json!([103, 0, 254])),
                "/lol-summoner/v1/current-summoner" => Some(player["summoner"].clone()),
                "/lol-ranked/v1/current-ranked-stats" => Some(player["ranked"].clone()),
                "/lol-champion-mastery/v1/local-player/champion-mastery" => Some(player["mastery"].clone()),
                _ => None,
            }
        });
        (client, requests)
    }

    #[test]
    fn a_warm_draft_poll_makes_two_requests() {
        let (client, requests) = signed_in_client(Some(picking()));
        let dd = DDragonData::default();
        let start = Instant::now();
        poll_client(&client, &dd, start);
        requests.lock().unwrap().clear();

        let state = poll_client(&client, &dd, start + PROFILE_FRESH * 2);
        assert_eq!(
            *requests.lock().unwrap(),
            ["GET /lol-champ-select/v1/session", "GET /lol-champ-select/v1/pickable-champion-ids"]
        );
        assert_eq!(state.pickable, [103, 254]);
        assert_eq!(state.mastery.len(), 3);
        assert_eq!(state.summoner.unwrap().rank.as_deref(), Some("Emerald II, 43 LP"));
    }

    #[test]
    fn the_player_is_known_outside_a_draft_and_refreshed_later() {
        let (client, requests) = signed_in_client(None);
        let dd = DDragonData::default();
        let start = Instant::now();
        let state = poll_client(&client, &dd, start);
        assert!(state.connected && !state.in_champ_select);
        assert_eq!(state.mastery[0].champion_id, 103);
        let summoner = state.summoner.unwrap();
        assert_eq!((summoner.game_name.as_str(), summoner.tag_line.as_str()), ("Synthetic Player", "TEST"));

        let count = || std::mem::take(&mut *requests.lock().unwrap()).len();
        assert_eq!(count(), 4);
        poll_client(&client, &dd, start + PROFILE_RETRY);
        assert_eq!(count(), 1);
        poll_client(&client, &dd, start + PROFILE_FRESH);
        assert_eq!(count(), 4);
    }

    #[test]
    fn a_player_still_signing_in_is_asked_for_again_soon() {
        let requests = Arc::new(Mutex::new(0));
        let log = requests.clone();
        let client = serve(move |_, path, _| {
            if path == "/lol-summoner/v1/current-summoner" {
                *log.lock().unwrap() += 1;
            }
            None
        });
        let dd = DDragonData::default();
        let start = Instant::now();
        let state = poll_client(&client, &dd, start);
        assert!(state.connected && state.summoner.is_none() && state.mastery.is_empty());
        poll_client(&client, &dd, start + PROFILE_RETRY / 2);
        assert_eq!(*requests.lock().unwrap(), 1);
        poll_client(&client, &dd, start + PROFILE_RETRY);
        assert_eq!(*requests.lock().unwrap(), 2);
    }

    /// Answers rune page requests and records every write as `"METHOD path body"`.
    fn fake_client(pages: Value, page_limit: u64, selection: Option<Value>) -> (LeagueClient, Arc<Mutex<Vec<String>>>) {
        let writes = Arc::new(Mutex::new(Vec::new()));
        let log = writes.clone();
        let client = serve(move |method, path, body| match (method, path) {
            ("GET", "/lol-perks/v1/pages") => Some(pages.clone()),
            ("GET", "/lol-perks/v1/inventory") => Some(json!({ "ownedPageCount": page_limit })),
            ("GET", _) => selection.clone(),
            _ => {
                log.lock().unwrap().push(format!("{method} {path} {body}"));
                Some(json!({}))
            }
        });
        (client, writes)
    }

    fn plan() -> ImportPlan {
        ImportPlan {
            title: format!("{PAGE_PREFIX}Kog'Maw, Lethal Tempo"),
            primary_tree: 8000,
            secondary_tree: 8400,
            perks: vec![8008, 9111, 9103, 8299, 8451, 8429, 5005, 5008, 5001],
            spells: Some([4, 1]),
        }
    }

    #[test]
    fn import_replaces_only_its_own_page_and_keeps_flash_key() {
        let pages = json!([
            { "id": 1, "name": "My page", "isDeletable": true },
            { "id": 2, "name": "Coachless: Jax, Conqueror", "isDeletable": true },
        ]);
        let (client, writes) = fake_client(pages, 2, Some(json!({ "spell1Id": 7, "spell2Id": 4 })));
        assert_eq!(import_with(&client, &plan()), Ok(Imported { spells: true }));
        let writes = writes.lock().unwrap();
        assert!(writes[0].starts_with("PUT /lol-perks/v1/pages/2 "));
        assert_eq!(writes[1], "PUT /lol-perks/v1/currentpage 2");
        assert_eq!(
            writes[2],
            r#"PATCH /lol-champ-select/v1/session/my-selection {"spell1Id":1,"spell2Id":4}"#
        );
        assert!(!writes.iter().any(|w| w.contains("/pages/1") || w.starts_with("DELETE")));
    }

    #[test]
    fn import_without_a_free_page_changes_nothing() {
        let pages = json!([{ "id": 1, "name": "My page", "isDeletable": true }]);
        let (client, writes) = fake_client(pages, 1, None);
        assert!(import_with(&client, &plan()).unwrap_err().contains("Delete one in League"));
        assert!(writes.lock().unwrap().is_empty());
    }

    #[test]
    fn import_outside_champ_select_sets_runes_only() {
        // Riot's preset pages are not deletable and don't count against the limit.
        let pages = json!([{ "id": 50, "name": "Preset", "isDeletable": false }]);
        let (client, writes) = fake_client(pages, 1, None);
        assert_eq!(import_with(&client, &plan()), Ok(Imported { spells: false }));
        let writes = writes.lock().unwrap();
        assert_eq!(writes.len(), 1);
        assert!(writes[0].starts_with("POST /lol-perks/v1/pages "));
        assert!(writes[0].contains("[8008,9111,9103,8299,8451,8429,5005,5008,5001]"));
    }
}
