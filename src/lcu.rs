use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use reqwest::Method;
use reqwest::blocking::{Client, Response};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use crate::coachless::{DDragonData, RecommendedBuild, Role, SpellDuo};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftSlot {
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
    pub local_champion: Option<String>,
    pub local_role: Option<Role>,
    pub lane_opponent: Option<String>,
    pub allies: Vec<DraftSlot>,
    pub enemies: Vec<DraftSlot>,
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

fn find_lockfile() -> Option<(u16, String, String)> {
    let mut candidates = Vec::new();
    if let Ok(custom) = std::env::var("LEAGUE_LOCKFILE")
        && !custom.trim().is_empty()
    {
        candidates.push(PathBuf::from(custom));
    }
    candidates.extend([
        PathBuf::from(r"C:\Riot Games\League of Legends\lockfile"),
        PathBuf::from(r"D:\Riot Games\League of Legends\lockfile"),
        PathBuf::from(r"E:\Riot Games\League of Legends\lockfile"),
        PathBuf::from(r"C:\Program Files\Riot Games\League of Legends\lockfile"),
    ]);

    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(&path)
            && let Some(parsed) = parse_lockfile_contents(&raw)
        {
            return Some(parsed);
        }
    }
    None
}

/// Parse a `/lol-champ-select/v1/session` JSON payload into `LcuState`.
pub fn parse_champ_select_session(session: &Value, dd: &DDragonData) -> LcuState {
    let local_cell = session
        .get("localPlayerCellId")
        .and_then(Value::as_i64)
        .unwrap_or(-1);

    let mut intents: HashMap<i64, i64> = HashMap::new();
    if let Some(groups) = session.get("actions").and_then(Value::as_array) {
        for group in groups {
            if let Some(acts) = group.as_array() {
                for act in acts {
                    if act.get("type").and_then(Value::as_str) == Some("pick")
                        && let (Some(cell), Some(cid)) = (
                            act.get("actorCellId").and_then(Value::as_i64),
                            act.get("championId").and_then(Value::as_i64),
                        )
                        && cid > 0
                    {
                        intents.insert(cell, cid);
                    }
                }
            }
        }
    }

    let parse_team = |key: &str| -> Vec<DraftSlot> {
        session
            .get(key)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|m| {
                        let cell = m.get("cellId").and_then(Value::as_i64).unwrap_or(-1);
                        let mut cid = m.get("championId").and_then(Value::as_i64).unwrap_or(0);
                        if cid == 0 {
                            cid = intents.get(&cell).copied().unwrap_or(0);
                        }
                        if cid == 0 {
                            cid = m
                                .get("championPickIntent")
                                .and_then(Value::as_i64)
                                .unwrap_or(0);
                        }
                        let role = m
                            .get("assignedPosition")
                            .and_then(Value::as_str)
                            .and_then(Role::from_lcu_position);
                        let (champion_name, champion_key) = if cid > 0 {
                            (dd.champ_name(cid), dd.champ_key_opt(cid))
                        } else {
                            ("Picking".into(), None)
                        };
                        DraftSlot {
                            champion_id: cid,
                            champion_name,
                            champion_key,
                            role,
                            is_local: cell == local_cell,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    let allies = parse_team("myTeam");
    let enemies = parse_team("theirTeam");

    let local_entry = allies.iter().find(|s| s.is_local);
    let local_role = local_entry.and_then(|s| s.role);
    let local_champion = local_entry.and_then(|s| {
        if s.champion_id > 0 {
            Some(s.champion_name.clone())
        } else {
            None
        }
    });

    let lane_opponent = local_role.and_then(|lr| {
        enemies.iter().find_map(|s| {
            if s.champion_id > 0 && s.role == Some(lr) {
                Some(s.champion_name.clone())
            } else {
                None
            }
        })
    });

    LcuState {
        connected: true,
        in_champ_select: true,
        local_champion,
        local_role,
        lane_opponent,
        allies,
        enemies,
    }
}

/// A connection to the League client running on this PC.
struct LeagueClient {
    http: Client,
    base: String,
    auth: String,
}

impl LeagueClient {
    fn new(port: u16, password: &str, protocol: &str) -> Option<Self> {
        // The client serves loopback only, with a certificate Riot signs itself.
        let http = Client::builder()
            .danger_accept_invalid_certs(true)
            .timeout(Duration::from_secs(3))
            .build()
            .ok()?;
        Some(Self {
            http,
            base: format!("{protocol}://127.0.0.1:{port}"),
            auth: format!("Basic {}", STANDARD.encode(format!("riot:{password}"))),
        })
    }

    fn running() -> Option<Self> {
        let (port, password, protocol) = find_lockfile()?;
        Self::new(port, &password, &protocol)
    }

    fn send(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Response, String> {
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .header("Authorization", &self.auth);
        if let Some(body) = body {
            req = req.json(body);
        }
        req.send().map_err(|_| "The League client isn't responding.".to_string())
    }

    fn read(&self, path: &str) -> Result<Value, String> {
        let resp = self.send(Method::GET, path, None)?;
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

pub fn poll_lcu(dd: &DDragonData) -> LcuState {
    let Some(client) = LeagueClient::running() else {
        return LcuState::default();
    };
    // A lockfile can outlive a crashed client, so no answer means not connected.
    let Ok(resp) = client.send(Method::GET, "/lol-champ-select/v1/session", None) else {
        return LcuState::default();
    };
    let idle = LcuState { connected: true, ..Default::default() };
    // Outside champ select the client answers 404.
    if !resp.status().is_success() {
        return idle;
    }
    resp.json::<Value>()
        .map_or(idle, |session| parse_champ_select_session(&session, dd))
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
    use std::sync::{Arc, Mutex};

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
        assert_eq!(state.lane_opponent.as_deref(), Some("Draven"));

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

    /// Answers like the League client and records every write as `"METHOD path body"`.
    fn fake_client(pages: Value, page_limit: u64, selection: Option<Value>) -> (LeagueClient, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let writes = Arc::new(Mutex::new(Vec::new()));
        let log = writes.clone();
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
                let reply = match (method, path) {
                    ("GET", "/lol-perks/v1/pages") => Some(pages.clone()),
                    ("GET", "/lol-perks/v1/inventory") => Some(json!({ "ownedPageCount": page_limit })),
                    ("GET", _) => selection.clone(),
                    _ => {
                        let body = String::from_utf8(body).unwrap();
                        log.lock().unwrap().push(format!("{method} {path} {body}"));
                        Some(json!({}))
                    }
                };
                let (status, text) = match reply {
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
        (LeagueClient::new(port, "pw", "http").unwrap(), writes)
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
