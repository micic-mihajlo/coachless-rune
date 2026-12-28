//! How champions fare against and alongside each other, and how often each lane is played.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::account::Account;
use crate::api::{ApiError, array, filters, float, int, post, tier_rows};
use crate::coachless::{DDragonData, PatchScope, RankBracket, Role};

/// One champion in one role, across every game that passes the filters.
#[derive(Clone, Debug, PartialEq)]
pub struct LaneStat {
    pub champion_id: i64,
    pub role: Role,
    /// Percent, 0 to 100.
    pub winrate: f64,
    /// Percent of games with this champion in this role on either team.
    pub pick_rate: f64,
    /// Percent of games it is banned in, whatever the role.
    pub ban_rate: f64,
    pub games: i64,
}

/// The queried champion's record with or against another champion.
#[derive(Clone, Debug, PartialEq)]
pub struct Pairing {
    /// The other champion, and the role it plays.
    pub champion_id: i64,
    pub role: Role,
    /// Percent of games the *queried* champion wins.
    pub winrate: f64,
    pub games: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pairings {
    /// Lane opponents. Coachless only has these for the same role.
    pub matchups: Vec<Pairing>,
    /// Teammates, in the four other roles.
    pub synergies: Vec<Pairing>,
}

/// Pairings by queried champion ID and role.
pub type PairingBook = HashMap<(i64, Role), Pairings>;

pub fn fetch_lanes(dd: &DDragonData, rank: RankBracket, scope: PatchScope, auth: &Account) -> Result<Vec<LaneStat>, String> {
    Ok(parse_lanes(&tier_rows(dd, Role::All, rank, scope, auth)?))
}

pub fn parse_lanes(rows: &[Value]) -> Vec<LaneStat> {
    rows.iter()
        .map(|r| LaneStat {
            champion_id: int(&r["championId"]),
            role: Role::from_api_id(int(&r["role"])),
            winrate: float(&r["winrate"]),
            pick_rate: float(&r["pickRate"]),
            ban_rate: float(&r["banRate"]),
            games: int(&r["occurrence"]),
        })
        .collect()
}

pub fn fetch_pairings(
    dd: &DDragonData,
    champion_id: i64,
    role: Role,
    rank: RankBracket,
    scope: PatchScope,
    auth: &Account,
) -> Result<Pairings, String> {
    let run = |scope| {
        let common = filters(dd, Some(champion_id), role, rank, scope, None).map_err(ApiError::Other)?;
        post::<Value>("Champions/GetPairings", &json!({ "commonFilters": common }), auth)
    };
    match run(scope) {
        Err(ApiError::Locked) if scope.extra > 0 => run(PatchScope { extra: 0, ..scope }),
        other => other,
    }
    .map(|v| parse_pairings(&v))
    .map_err(ApiError::message)
}

pub fn parse_pairings(v: &Value) -> Pairings {
    let rows = |key: &str| {
        array(&v[key])
            .iter()
            .map(|r| Pairing {
                champion_id: int(&r["championId"]),
                role: Role::from_api_id(int(&r["role"])),
                winrate: float(&r["winrate"]),
                games: int(&r["occurrence"]),
            })
            .collect()
    };
    Pairings { matchups: rows("matchups"), synergies: rows("synergies") }
}
