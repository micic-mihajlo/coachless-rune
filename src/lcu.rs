use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use reqwest::blocking::Client;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use crate::coachless::{DDragonData, Role};

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftSlot {
    pub champion_id: i64,
    pub champion_name: String,
    pub champion_key: Option<String>,
    pub role: Option<Role>,
    pub is_local: bool,
}

#[derive(Clone, Debug)]
pub struct LcuState {
    pub connected: bool,
    pub in_champ_select: bool,
    pub status_message: String,
    pub local_champion: Option<String>,
    pub local_role: Option<Role>,
    pub lane_opponent: Option<String>,
    pub allies: Vec<DraftSlot>,
    pub enemies: Vec<DraftSlot>,
}

impl Default for LcuState {
    fn default() -> Self {
        Self {
            connected: false,
            in_champ_select: false,
            status_message: "League client not detected. Open League to auto-sync Champ Select."
                .into(),
            local_champion: None,
            local_role: None,
            lane_opponent: None,
            allies: Vec::new(),
            enemies: Vec::new(),
        }
    }
}

#[allow(dead_code)]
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

#[allow(dead_code)]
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
                            ("Picking...".into(), None)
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
        status_message: "In Champ Select".into(),
        local_champion,
        local_role,
        lane_opponent,
        allies,
        enemies,
    }
}

pub fn poll_lcu(dd: &DDragonData) -> LcuState {
    let Some((port, password, protocol)) = find_lockfile() else {
        return LcuState::default();
    };

    let Ok(client) = Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(2))
        .build()
    else {
        return LcuState::default();
    };

    let auth = format!("Basic {}", STANDARD.encode(format!("riot:{password}")));
    let url = format!("{protocol}://127.0.0.1:{port}/lol-champ-select/v1/session");
    let resp = match client.get(&url).header("Authorization", auth).send() {
        Ok(r) => r,
        Err(_) => {
            return LcuState {
                connected: false,
                status_message: "League lockfile found, waiting for client response...".into(),
                ..Default::default()
            };
        }
    };

    if resp.status().as_u16() == 404 {
        return LcuState {
            connected: true,
            in_champ_select: false,
            status_message: "Connected to League Client — waiting for Champ Select.".into(),
            ..Default::default()
        };
    }

    let Ok(session) = resp.json::<Value>() else {
        return LcuState {
            connected: true,
            in_champ_select: false,
            status_message: "Connected to League Client.".into(),
            ..Default::default()
        };
    };

    parse_champ_select_session(&session, dd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        assert_eq!(state.enemies[1].champion_name, "Picking...");
        assert_eq!(state.enemies[1].champion_key, None);
    }
}
