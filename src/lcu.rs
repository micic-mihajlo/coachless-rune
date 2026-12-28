use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use reqwest::blocking::Client;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use crate::coachless::{DDragonData, Role};

#[derive(Clone, Debug)]
pub struct DraftSlot {
    pub champion_name: String,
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
        if let Ok(raw) = std::fs::read_to_string(&path) {
            let parts: Vec<&str> = raw.trim().split(':').collect();
            if parts.len() == 5
                && let Ok(port) = parts[2].parse::<u16>()
            {
                return Some((port, parts[3].to_string(), parts[4].to_string()));
            }
        }
    }
    None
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

    let parse_team = |key: &str| -> Vec<(i64, DraftSlot)> {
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
                        let cname = if cid > 0 {
                            dd.champ_name(cid)
                        } else {
                            "Picking...".into()
                        };
                        (
                            cid,
                            DraftSlot {
                                champion_name: cname,
                                role,
                                is_local: cell == local_cell,
                            },
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    let allies_raw = parse_team("myTeam");
    let enemies_raw = parse_team("theirTeam");

    let local_entry = allies_raw.iter().find(|(_, s)| s.is_local);
    let local_role = local_entry.and_then(|(_, s)| s.role);
    let local_champion = local_entry.and_then(|(cid, s)| {
        if *cid > 0 {
            Some(s.champion_name.clone())
        } else {
            None
        }
    });

    let lane_opponent = local_role.and_then(|lr| {
        enemies_raw.iter().find_map(|(cid, s)| {
            if *cid > 0 && s.role == Some(lr) {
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
        allies: allies_raw.into_iter().map(|(_, s)| s).collect(),
        enemies: enemies_raw.into_iter().map(|(_, s)| s).collect(),
    }
}
