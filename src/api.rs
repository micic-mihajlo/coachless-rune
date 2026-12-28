//! Coachless.gg and Riot Data Dragon client. Every function here blocks on the network and runs
//! on a worker thread, never on the UI thread.
//!
//! Coachless ignores filters it does not recognise instead of rejecting them, so a misplaced
//! field silently returns unfiltered data. Two rules follow from that:
//! - extra patches go inside `patch.patchAdditions`, not beside it;
//! - `GetRecommendedBuilds` has no matchup support at all. Only the per-slot statistics and the
//!   skill order accept `matchupChampionIds`, and both need Pro.

use reqwest::StatusCode;
use reqwest::blocking::Client;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::LazyLock;
use std::thread;
use std::time::Duration;

use crate::account::Account;
use crate::coachless::{
    BuildReport, ChampMeta, DDragonData, FunBuildEntry, Patch, PatchScope, Pro,
    RankBracket, RecommendedBuild, Role, RoleSummary, RuneMeta, RuneTree, SkillOrder, Slot,
    SlotItems, SpellDuo, Stat, TierEntry, apply_champion_aliases, normalize_name, tier_label,
};

pub const API: &str = "https://api.coachless.gg/api";
pub const OFFLINE: &str = "Can't reach Coachless. Check your connection.";
const DDRAGON: &str = "https://ddragon.leagueoflegends.com";

/// Fewer games than this and a WPA value is mostly noise.
const MIN_STAT_GAMES: i64 = 200;
/// Share of a slot's purchases (percent) an item needs to appear in the per-slot tables.
const MIN_SLOT_SHARE: f64 = 1.5;
/// Share of a slot's purchases an item needs to be the recommended pick for that slot.
const MIN_LEAD_SHARE: f64 = 0.10;
/// Games a champion needs in a role before its win rate is worth ranking.
const MIN_TIER_GAMES: i64 = 3000;

/// Everything that narrows a Coachless query.
#[derive(Clone, Debug)]
pub struct Query {
    pub champion: String,
    pub role: Role,
    pub rank: RankBracket,
    pub scope: PatchScope,
    pub vs: String,
}

pub enum ApiError {
    /// 401 or 403: the endpoint or filter needs Pro.
    Locked,
    Other(String),
}

impl ApiError {
    pub fn message(self) -> String {
        match self {
            ApiError::Locked => "This needs Coachless Pro.".into(),
            ApiError::Other(m) => m,
        }
    }
}

static CLIENT: LazyLock<Result<Client, String>> = LazyLock::new(|| {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("coachless-rune/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("Could not start the HTTP client: {e}"))
});

pub fn client() -> Result<&'static Client, String> {
    CLIENT.as_ref().map_err(Clone::clone)
}

pub fn post<T: DeserializeOwned>(path: &str, body: &Value, auth: &Account) -> Result<T, ApiError> {
    send(&format!("{API}/{path}"), Some(body), auth)
}

/// Like [`post`], for endpoints read with GET.
pub fn fetch<T: DeserializeOwned>(path: &str, auth: &Account) -> Result<T, ApiError> {
    send(&format!("{API}/{path}"), None, auth)
}

fn send<T: DeserializeOwned>(url: &str, body: Option<&Value>, auth: &Account) -> Result<T, ApiError> {
    let http = client().map_err(ApiError::Other)?;
    let send = |token: Option<&String>| {
        let mut req = match body {
            Some(body) => http.post(url).json(body),
            None => http.get(url),
        };
        if let Some(token) = token {
            req = req.bearer_auth(token);
        }
        req.send().map_err(|_| ApiError::Other(OFFLINE.into()))
    };
    let token = auth.bearer(None).map_err(ApiError::Other)?;
    let mut resp = send(token.as_ref())?;
    // Coachless can refuse a token before this PC's clock says it expired: refresh it once.
    if token.is_some() && resp.status() == StatusCode::UNAUTHORIZED {
        let token = auth.bearer(token.as_deref()).map_err(ApiError::Other)?;
        resp = send(token.as_ref())?;
    }
    match resp.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ApiError::Locked),
        s if !s.is_success() => Err(ApiError::Other(format!("Coachless returned an error ({s})."))),
        _ => resp
            .json()
            .map_err(|_| ApiError::Other("Coachless sent a response this version can't read.".into())),
    }
}

pub fn get<T: DeserializeOwned>(url: &str) -> Result<T, String> {
    client()?
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|_| format!("Can't load {}.", url.rsplit('/').next().unwrap_or(url)))
}

pub fn joined<T>(handle: thread::ScopedJoinHandle<'_, Result<T, String>>) -> Result<T, String> {
    handle
        .join()
        .unwrap_or_else(|_| Err("A background request failed.".into()))
}

// ---------------------------------------------------------------------------------------------
// Static data
// ---------------------------------------------------------------------------------------------

pub fn load_metadata() -> Result<DDragonData, String> {
    let (patches, versions) = thread::scope(|s| {
        let p = s.spawn(|| get::<Vec<Patch>>(&format!("{API}/ChampionWinprob/GetPatches")));
        let v = s.spawn(|| get::<Vec<String>>(&format!("{DDRAGON}/api/versions.json")));
        (joined(p), joined(v))
    });
    let version = versions?
        .into_iter()
        .next()
        .ok_or("Riot returned no game versions.")?;
    let base = format!("{DDRAGON}/cdn/{version}/data/en_US");
    let [champions, items, runes, spells] = thread::scope(|s| {
        ["champion", "item", "runesReforged", "summoner"]
            .map(|file| {
                let url = format!("{base}/{file}.json");
                s.spawn(move || get::<Value>(&url))
            })
            .map(joined)
    });
    parse_metadata(version, patches?, &champions?, &items?, &runes?, &spells?)
}

pub fn parse_metadata(
    ddragon_version: String,
    mut patches: Vec<Patch>,
    champions: &Value,
    items: &Value,
    runes: &Value,
    spells: &Value,
) -> Result<DDragonData, String> {
    if patches.is_empty() {
        return Err("Coachless returned no patches.".into());
    }
    patches.sort_by_key(|p| std::cmp::Reverse((p.major, p.patch)));
    let mut dd = DDragonData { ddragon_version, patches, ..Default::default() };

    for (map_key, info) in entries(champions) {
        let (Some(id), Some(name)) = (str_id(info), info["name"].as_str()) else {
            continue;
        };
        let key = info["id"].as_str().unwrap_or(map_key).to_string();
        let title = info["title"].as_str().unwrap_or_default().to_string();
        dd.champs_by_id.insert(id, name.to_string());
        dd.champs_by_norm.insert(normalize_name(name), id);
        dd.champs_by_norm.insert(normalize_name(&key), id);
        dd.champ_key_by_id.insert(id, key.clone());
        dd.champ_title_by_id.insert(id, title.clone());
        dd.champions.push(ChampMeta {
            id,
            key,
            name: name.to_string(),
            title,
            tags: array(&info["tags"])
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        });
    }
    dd.champions.sort_by_key(|c| c.name.to_ascii_lowercase());
    apply_champion_aliases(&mut dd.champs_by_norm);

    for (id, info) in entries(items) {
        if let (Ok(id), Some(name)) = (id.parse(), info["name"].as_str()) {
            dd.items_by_id.insert(id, name.to_string());
        }
    }

    dd.rune_trees = array(runes)
        .iter()
        .map(|t| RuneTree {
            id: int(&t["id"]),
            name: string(&t["name"]),
            icon: string(&t["icon"]),
            rows: array(&t["slots"])
                .iter()
                .map(|row| {
                    array(&row["runes"])
                        .iter()
                        .map(|r| RuneMeta {
                            id: int(&r["id"]),
                            name: string(&r["name"]),
                            icon: string(&r["icon"]),
                        })
                        .collect()
                })
                .collect(),
        })
        .collect();

    for (map_key, info) in entries(spells) {
        if let (Some(id), Some(name)) = (str_id(info), info["name"].as_str()) {
            dd.spells_by_id.insert(id, name.to_string());
            dd.spell_key_by_id
                .insert(id, info["id"].as_str().unwrap_or(map_key).to_string());
        }
    }
    Ok(dd)
}

fn entries(v: &Value) -> impl Iterator<Item = (&str, &Value)> {
    v["data"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.as_str(), v))
}

pub fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub fn ids(v: &Value) -> Vec<i64> {
    array(v).iter().filter_map(Value::as_i64).collect()
}

pub fn int(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}

pub fn float(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

pub fn string(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// Data Dragon keeps the numeric ID in `key`, as a string.
fn str_id(info: &Value) -> Option<i64> {
    info["key"].as_str()?.parse().ok()
}

// ---------------------------------------------------------------------------------------------
// Builds
// ---------------------------------------------------------------------------------------------

pub fn filters(
    dd: &DDragonData,
    champion: Option<i64>,
    role: Role,
    rank: RankBracket,
    scope: PatchScope,
    vs: Option<i64>,
) -> Result<Value, String> {
    let patch = dd.patch(scope).ok_or("That patch isn't available.")?;
    let mut selector = json!({ "major": patch.major, "patch": patch.patch });
    if scope.extra > 0 {
        selector["patchAdditions"] = json!(scope.extra);
    }
    let mut f = json!({
        "leagueTiers": rank.tiers(),
        "role": role.api_id(),
        "patch": selector,
    });
    if let Some(id) = champion {
        f["championIds"] = json!([id]);
    }
    if let Some(id) = vs {
        f["matchupChampionIds"] = json!([id]);
    }
    Ok(f)
}

fn recommended(common: &Value, auth: &Account) -> Result<Value, ApiError> {
    post(
        "ChampionWinprob/GetRecommendedBuilds",
        &json!({ "commonFilters": common }),
        auth,
    )
}

/// Slots with their Coachless item type and purchase positions.
fn slot_filter(slot: Slot, role: Role) -> (i64, Value) {
    const LEGENDARY: i64 = 1;
    const BOOTS: i64 = 2;
    const SUPPORT: i64 = 3;
    const STARTER: i64 = 6;
    match slot {
        Slot::Starter => (STARTER, Value::Null),
        Slot::Boots => (BOOTS, Value::Null),
        // A support's first completed item is their quest item, which has its own type.
        Slot::First if role == Role::Support => (SUPPORT, Value::Null),
        Slot::First => (LEGENDARY, json!([1])),
        Slot::Second => (LEGENDARY, json!([2])),
        Slot::Third => (LEGENDARY, json!([3])),
        Slot::Late => (LEGENDARY, json!([4, 5, 6])),
    }
}

fn fetch_slot(
    dd: &DDragonData,
    common: &Value,
    slot: Slot,
    role: Role,
    auth: &Account,
) -> Result<SlotItems, ApiError> {
    let (item_type, positions) = slot_filter(slot, role);
    let rows: Value = post(
        "ChampionWinprob/GetGlobalItemStatistics",
        &json!({
            "commonFilters": common,
            "itemType": item_type,
            "itemSlots": positions,
            "loadFirstEpicPurchase": false,
            "includeSupportItems": false,
        }),
        auth,
    )?;
    Ok(parse_slot(dd, slot, &rows))
}

pub fn parse_slot(dd: &DDragonData, slot: Slot, rows: &Value) -> SlotItems {
    let mut items: Vec<Stat> = array(rows)
        .iter()
        .filter(|r| {
            float(&r["occurrenceRelative"]) >= MIN_SLOT_SHARE
                && int(&r["occurrence"]) >= MIN_STAT_GAMES
        })
        .map(|r| {
            let id = int(&r["itemId"]);
            Stat {
                id,
                name: dd.item_name(id),
                wpa: r["wpaOverall"].as_f64(),
                games: int(&r["occurrence"]),
            }
        })
        .collect();
    sort_by_wpa(&mut items);
    SlotItems { slot, items }
}

fn fetch_skills(common: &Value, auth: &Account) -> Pro<SkillOrder> {
    if !auth.has_pro() {
        return Pro::Locked;
    }
    match post::<Value>(
        "ChampionWinprob/GetSkillUpSuggestion",
        &json!({ "commonFilters": common }),
        auth,
    ) {
        Ok(v) => parse_skills(&v),
        Err(ApiError::Locked) => Pro::Locked,
        Err(e) => Pro::Failed(e.message()),
    }
}

/// `order` holds one ability per level: 0 = Q, 1 = W, 2 = E, 3 = R.
pub fn parse_skills(v: &Value) -> Pro<SkillOrder> {
    let order: SkillOrder = array(&v["order"])
        .iter()
        .filter_map(Value::as_u64)
        .filter(|&a| a < 4)
        .map(|a| a as u8)
        .collect();
    if order.is_empty() {
        Pro::Failed("Not enough games for a skill order.".into())
    } else {
        Pro::Ready(order)
    }
}

pub fn fetch_builds(dd: &DDragonData, q: &Query, auth: &Account) -> Result<BuildReport, String> {
    let (id, name) = dd
        .resolve_champion(&q.champion)
        .ok_or_else(|| format!("No champion called \u{201c}{}\u{201d}.", q.champion))?;
    let vs = dd.resolve_champion(&q.vs);
    let mut notes = Vec::new();

    // Combined patches always need Pro; without it, don't spend a request finding out.
    let mut scope = q.scope;
    if scope.extra > 0 && !auth.has_pro() {
        scope.extra = 0;
        notes.push("Combining patches needs Coachless Pro. Showing one patch.".to_string());
    }
    let base = filters(dd, Some(id), q.role, q.rank, scope, None)?;
    let vs_id = vs.as_ref().map(|v| v.0);
    let matchup = vs_id
        .filter(|_| auth.has_pro())
        .map(|v| filters(dd, Some(id), q.role, q.rank, scope, Some(v)))
        .transpose()?;

    let load_slots = |common: &Value| -> Vec<Result<SlotItems, ApiError>> {
        thread::scope(|s| {
            Slot::PATH
                .map(|slot| s.spawn(move || fetch_slot(dd, common, slot, q.role, auth)))
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err(ApiError::Other("A background request failed.".into())))
                })
                .collect()
        })
    };
    let (builds, mut slots, skills) = thread::scope(|s| {
        let builds = s.spawn(|| recommended(&base, auth));
        let skills = s.spawn(|| fetch_skills(matchup.as_ref().unwrap_or(&base), auth));
        let slots = load_slots(matchup.as_ref().unwrap_or(&base));
        (
            builds
                .join()
                .unwrap_or_else(|_| Err(ApiError::Other("A background request failed.".into()))),
            slots,
            skills
                .join()
                .unwrap_or_else(|_| Pro::Failed("A background request failed.".into())),
        )
    });

    let mut data = match builds {
        Err(ApiError::Locked) if scope.extra > 0 => {
            notes.push("Coachless wouldn't combine these patches. Showing one patch.".into());
            scope.extra = 0;
            let single = filters(dd, Some(id), q.role, q.rank, scope, None)?;
            slots = load_slots(&single);
            recommended(&single, auth).map_err(ApiError::message)?
        }
        other => other.map_err(ApiError::message)?,
    };

    let mut matchup_state = vs.as_ref().map(|_| Pro::Locked);
    if matchup.is_some() && scope == q.scope {
        if slots.iter().any(|s| matches!(s, Err(ApiError::Locked))) {
            slots = load_slots(&base);
        } else {
            matchup_state = Some(Pro::Ready(()));
        }
    }

    let mut rank = q.rank;
    if array(&data["builds"]).is_empty() && rank != RankBracket::All {
        let wide = filters(dd, Some(id), q.role, RankBracket::All, scope, None)?;
        if let Ok(v) = recommended(&wide, auth)
            && !array(&v["builds"]).is_empty()
        {
            notes.push("Too few games at the ranks you chose. Showing all ranks.".into());
            data = v;
            rank = RankBracket::All;
        }
    }
    let available_roles = if array(&data["builds"]).is_empty() {
        fetch_roles(dd, id, scope, auth)
    } else {
        Vec::new()
    };

    let mut report = parse_builds(dd, &data);
    report.champion = name;
    report.champion_key = dd.champ_key(id);
    report.champion_title = dd.champ_title(id);
    report.role = q.role;
    report.vs = vs.map(|v| v.1);
    report.patch = dd.patch_label(scope);
    report.rank = rank.label().to_string();
    report.slots = slots.into_iter().flatten().filter(|s| !s.items.is_empty()).collect();
    report.matchup = matchup_state;
    report.skills = skills;
    report.available_roles = available_roles;
    report.note = (!notes.is_empty()).then(|| notes.join(" "));
    Ok(report)
}

/// Parses a `GetRecommendedBuilds` response. The caller fills in the champion and context.
pub fn parse_builds(dd: &DDragonData, data: &Value) -> BuildReport {
    BuildReport {
        champion: String::new(),
        champion_key: String::new(),
        champion_title: String::new(),
        role: Role::Top,
        vs: None,
        patch: String::new(),
        rank: String::new(),
        builds: array(&data["builds"]).iter().map(|b| parse_build(dd, b)).collect(),
        spell_duos: array(&data["spellDuos"])
            .iter()
            .map(|d| {
                let spell_ids = ids(&d["spellIds"]);
                SpellDuo {
                    spells: spell_ids.iter().map(|&i| dd.spell_name(i)).collect(),
                    spell_keys: spell_ids.iter().map(|&i| dd.spell_key(i)).collect(),
                    spell_ids,
                    wpa: d["wpa"].as_f64(),
                    games: int(&d["occurrence"]),
                }
            })
            .collect(),
        slots: Vec::new(),
        matchup: None,
        skills: Pro::Locked,
        available_roles: Vec::new(),
        note: None,
    }
}

fn parse_build(dd: &DDragonData, b: &Value) -> RecommendedBuild {
    let runes = &b["runes"];
    let rune_stat = |r: &Value| {
        let id = int(&r["rune"]);
        Stat {
            id,
            name: dd.rune_name(id),
            wpa: r["wpa"].as_f64(),
            games: int(&r["occurrence"]),
        }
    };
    let keystone_id = int(&b["keystone"]);
    let first_item_id = int(&b["firstItemId"]);
    let second_item_id = int(&b["secondItemId"]);
    let blocks = parse_blocks(dd, b, first_item_id, second_item_id);
    RecommendedBuild {
        tier: tier_label(b["tier"].as_i64().unwrap_or(3)),
        most_popular: b["mostPopular"].as_bool().unwrap_or(false),
        winrate: float(&b["winrate"]),
        games: int(&b["occurrence"]),
        keystone_id,
        keystone: dd.rune_name(keystone_id),
        keystone_icon: dd.rune_icon(keystone_id),
        first_item_id,
        first_item: dd.item_name(first_item_id),
        second_item_id,
        second_item: dd.item_name(second_item_id),
        primary_tree: int(&runes["primaryTree"]),
        secondary_tree: int(&runes["secondaryTree"]),
        runes: ids(&runes["selectedRunes"]),
        shards: ids(&runes["selectedShards"]),
        rune_stats: array(&runes["runeStats"]).iter().map(rune_stat).collect(),
        shard_stats: array(&runes["shardStats"])
            .iter()
            .map(|row| array(row).iter().map(rune_stat).collect())
            .collect(),
        consumables: blocks.consumables,
        early: blocks.early,
        path: blocks.path,
    }
}

struct Blocks {
    consumables: Vec<Stat>,
    early: Vec<Stat>,
    path: Vec<SlotItems>,
}

/// Coachless groups a build's items into blocks: 0 starters, 1 first back, 2 core (components,
/// the two core items, and boots as the "choose one" group), 3 third item, 4 late game.
fn parse_blocks(dd: &DDragonData, b: &Value, first: i64, second: i64) -> Blocks {
    let mut consumables = Vec::new();
    let mut early = Vec::new();
    let mut slots: HashMap<Slot, Vec<Stat>> = HashMap::new();
    for block in array(&b["itemBlocks"]) {
        for item in array(&block["items"]) {
            let id = int(&item["itemId"]);
            let stat = Stat {
                id,
                name: dd.item_name(id),
                wpa: item["wpa"].as_f64(),
                games: int(&item["occurrence"]),
            };
            let choice = item["chooseOne"].as_bool().unwrap_or(false);
            let slot = match int(&block["type"]) {
                0 if stat.wpa.is_none() => {
                    consumables.push(stat);
                    continue;
                }
                0 => Slot::Starter,
                2 if id == first => Slot::First,
                2 if id == second => Slot::Second,
                2 if choice => Slot::Boots,
                3 => Slot::Third,
                4 => Slot::Late,
                _ => {
                    early.push(stat);
                    continue;
                }
            };
            slots.entry(slot).or_default().push(stat);
        }
    }
    let path = Slot::PATH
        .into_iter()
        .filter_map(|slot| {
            let mut items = slots.remove(&slot)?;
            lead_first(&mut items);
            Some(SlotItems { slot, items })
        })
        .collect();
    Blocks { consumables, early, path }
}

fn sort_by_wpa(items: &mut [Stat]) {
    let score = |s: &Stat| s.wpa.unwrap_or(f64::NEG_INFINITY);
    items.sort_by(|a, b| score(b).total_cmp(&score(a)));
}

/// Sorts by WPA, then moves the best item people actually buy to the front, so a niche item with
/// a few lucky games never becomes the recommendation.
fn lead_first(items: &mut Vec<Stat>) {
    sort_by_wpa(items);
    let total: i64 = items.iter().map(|s| s.games).sum();
    let bar = total as f64 * MIN_LEAD_SHARE;
    if let Some(i) = items.iter().position(|s| s.games as f64 >= bar)
        && i > 0
    {
        let lead = items.remove(i);
        items.insert(0, lead);
    }
}

pub fn tier_rows(
    dd: &DDragonData,
    role: Role,
    rank: RankBracket,
    scope: PatchScope,
    auth: &Account,
) -> Result<Vec<Value>, String> {
    let run = |scope| {
        let common = filters(dd, None, role, rank, scope, None).map_err(ApiError::Other)?;
        post("Champions/GetTierList", &json!({ "commonFilters": common }), auth)
    };
    match run(scope) {
        // The build page explains the missing range; lists just show the newest patch.
        Err(ApiError::Locked) if scope.extra > 0 => run(PatchScope { extra: 0, ..scope }),
        other => other,
    }
    .map_err(ApiError::message)
}

fn fetch_roles(dd: &DDragonData, id: i64, scope: PatchScope, auth: &Account) -> Vec<RoleSummary> {
    let mut roles: Vec<RoleSummary> = tier_rows(dd, Role::All, RankBracket::All, scope, auth)
        .unwrap_or_default()
        .iter()
        .filter(|r| int(&r["championId"]) == id && int(&r["occurrence"]) >= 500)
        .map(|r| RoleSummary {
            role: Role::from_api_id(int(&r["role"])),
            winrate: float(&r["winrate"]),
            games: int(&r["occurrence"]),
        })
        .collect();
    roles.sort_by_key(|r| std::cmp::Reverse(r.games));
    roles
}

// ---------------------------------------------------------------------------------------------
// Tier list and roulette
// ---------------------------------------------------------------------------------------------

pub fn fetch_tier_list(
    dd: &DDragonData,
    role: Role,
    rank: RankBracket,
    scope: PatchScope,
    auth: &Account,
) -> Result<Vec<TierEntry>, String> {
    Ok(parse_tier_list(dd, role, &tier_rows(dd, role, rank, scope, auth)?))
}

/// The endpoint returns every role whatever the filter, so `role` is applied here.
pub fn parse_tier_list(dd: &DDragonData, role: Role, rows: &[Value]) -> Vec<TierEntry> {
    let mut out: Vec<TierEntry> = rows
        .iter()
        .filter(|r| int(&r["occurrence"]) >= MIN_TIER_GAMES)
        .filter(|r| role == Role::All || int(&r["role"]) == role.api_id())
        .map(|r| {
            let id = int(&r["championId"]);
            TierEntry {
                champion: dd.champ_name(id),
                champion_key: dd.champ_key(id),
                role: Role::from_api_id(int(&r["role"])),
                tier: tier_label(r["tier"].as_i64().unwrap_or(3)),
                winrate: float(&r["winrate"]),
                pick_rate: float(&r["pickRate"]),
                ban_rate: float(&r["banRate"]),
                games: int(&r["occurrence"]),
            }
        })
        .collect();
    out.sort_by(|a, b| b.winrate.total_cmp(&a.winrate));
    out
}

pub fn fetch_fun_builds(
    dd: &DDragonData,
    role: Role,
    rank: RankBracket,
    scope: PatchScope,
    auth: &Account,
) -> Result<Vec<FunBuildEntry>, String> {
    let rows = tier_rows(dd, role, rank, scope, auth)?;
    let single = PatchScope { extra: 0, ..scope };
    let picks = off_meta_candidates(&rows, role);
    let mut out: Vec<FunBuildEntry> = thread::scope(|s| {
        picks
            .iter()
            .map(|row| s.spawn(move || fun_build(dd, row, rank, single, auth)))
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|h| h.join().ok().flatten())
            .collect()
    });
    out.sort_by(|a, b| b.winrate.total_cmp(&a.winrate));
    out.truncate(10);
    Ok(out)
}

/// Winning picks few people play, preferring ones with enough games to have a build.
fn off_meta_candidates(rows: &[Value], role: Role) -> Vec<&Value> {
    let select = |games: i64, winrate: f64, pick_rate: f64| -> Vec<&Value> {
        rows.iter()
            .filter(|r| {
                int(&r["occurrence"]) >= games
                    && float(&r["winrate"]) >= winrate
                    && float(&r["pickRate"]) <= pick_rate
                    && (role == Role::All || int(&r["role"]) == role.api_id())
            })
            .collect()
    };
    let mut picks = select(3000, 51.0, 2.5);
    if picks.len() < 12 {
        picks = select(1200, 50.0, 3.0);
    }
    picks.sort_by(|a, b| {
        let deep = |r: &Value| int(&r["occurrence"]) >= 10_000;
        deep(b)
            .cmp(&deep(a))
            .then_with(|| float(&b["winrate"]).total_cmp(&float(&a["winrate"])))
    });
    picks.truncate(14);
    picks
}

fn fun_build(
    dd: &DDragonData,
    row: &Value,
    rank: RankBracket,
    scope: PatchScope,
    auth: &Account,
) -> Option<FunBuildEntry> {
    let id = int(&row["championId"]);
    let role = Role::from_api_id(int(&row["role"]));
    let first_build = |rank| {
        let common = filters(dd, Some(id), role, rank, scope, None).ok()?;
        let data = recommended(&common, auth).ok()?;
        parse_builds(dd, &data).builds.into_iter().next()
    };
    let build = first_build(rank).or_else(|| first_build(RankBracket::All))?;
    Some(FunBuildEntry {
        champion: dd.champ_name(id),
        champion_key: dd.champ_key(id),
        role,
        winrate: float(&row["winrate"]),
        pick_rate: float(&row["pickRate"]),
        games: int(&row["occurrence"]),
        keystone: build.keystone,
        keystone_icon: build.keystone_icon,
        first_item: build.first_item,
        first_item_id: build.first_item_id,
        second_item: build.second_item,
        second_item_id: build.second_item_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes::{demo_metadata, fixture};

    fn kogmaw() -> (DDragonData, BuildReport) {
        let dd = demo_metadata();
        let report = parse_builds(&dd, &fixture("kogmaw_bot")["builds"]);
        (dd, report)
    }

    fn names(items: &[Stat]) -> Vec<&str> {
        items.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn splits_item_blocks_into_build_slots() {
        let (_, report) = kogmaw();
        let b = &report.builds[0];
        let slot = |s| names(&b.slot(s).unwrap().items);
        assert_eq!(slot(Slot::First), ["Guinsoo's Rageblade"]);
        assert_eq!(slot(Slot::Second), ["Navori Flickerblade"]);
        assert_eq!(slot(Slot::Third)[0], "Runaan's Hurricane");
        assert_eq!(names(&b.consumables), ["Health Potion"]);
        assert!(!b.early.is_empty());
        assert!(b.early.iter().all(|s| s.id != b.first_item_id));
    }

    #[test]
    fn niche_item_never_leads_a_slot() {
        // Steelcaps has the best WPA but 3% of purchases; Greaves are what people buy.
        let (_, report) = kogmaw();
        let boots = &report.builds[0].slot(Slot::Boots).unwrap().items;
        assert_eq!(boots[0].name, "Gluttonous Greaves");
        assert!(boots.iter().any(|s| s.name == "Plated Steelcaps" && s.wpa > boots[0].wpa));
    }

    #[test]
    fn rune_page_has_everything_the_client_import_needs() {
        let (dd, report) = kogmaw();
        let b = &report.builds[0];
        assert_eq!((b.runes.len(), b.shards.len()), (6, 3));
        assert_eq!(b.runes[0], b.keystone_id);
        let tree = |id| dd.tree(id).unwrap().rows.concat();
        assert!(b.runes[..4].iter().all(|r| tree(b.primary_tree).iter().any(|m| m.id == *r)));
        assert!(b.runes[4..].iter().all(|r| tree(b.secondary_tree).iter().any(|m| m.id == *r)));
    }

    #[test]
    fn slot_tables_drop_thin_samples_and_sort_by_wpa() {
        let dd = demo_metadata();
        let slot = parse_slot(&dd, Slot::Boots, &fixture("kogmaw_bot")["slots"]["boots"]);
        assert_eq!(slot.items[0].name, "Plated Steelcaps");
        assert!(slot.items.iter().all(|s| s.games >= MIN_STAT_GAMES));
        assert!(slot.items.is_sorted_by(|a, b| a.wpa >= b.wpa));
    }

    #[test]
    fn extra_patches_are_nested_where_the_api_reads_them() {
        let dd = demo_metadata();
        let scope = PatchScope { index: 0, extra: 2 };
        let f = filters(&dd, Some(96), Role::Bot, RankBracket::All, scope, Some(119)).unwrap();
        assert_eq!(f["patch"]["patchAdditions"], 2);
        assert!(f.get("patchAdditions").is_none());
        assert_eq!(dd.patch_label(scope), "16.22 – 16.24");
        let past_end = PatchScope { index: 999, extra: 0 };
        assert!(filters(&dd, None, Role::Top, RankBracket::All, past_end, None).is_err());
    }

    #[test]
    fn tier_list_applies_the_role_the_api_ignores() {
        let dd = demo_metadata();
        let rows = fixture("tierlist");
        let bot = parse_tier_list(&dd, Role::Bot, rows.as_array().unwrap());
        assert!(!bot.is_empty() && bot.iter().all(|e| e.role == Role::Bot));
        assert!(bot.is_sorted_by(|a, b| a.winrate >= b.winrate));
    }

    #[test]
    fn skill_order_parses_levels_and_reports_missing_data() {
        assert_eq!(parse_skills(&json!({ "order": [1, 0, 2, 1, 1, 3] })), Pro::Ready(vec![1, 0, 2, 1, 1, 3]));
        assert!(matches!(parse_skills(&json!({ "order": [] })), Pro::Failed(_)));
        assert!(matches!(parse_skills(&json!({})), Pro::Failed(_)));
    }

    #[test]
    fn a_token_refused_early_is_refreshed_and_the_request_retried() {
        use crate::account::{sign_in, tests::{jwt, server}};
        let (url, log) = server(|_, path, auth, _| {
            let (old, new) = (jwt(true, 9_999_999_999, "old"), jwt(true, 9_999_999_999, "new"));
            let pair = |t: &str| json!({ "actionResult": 0, "accessToken": t, "refreshToken": "r" });
            match path {
                "/Auth/login" => (200, pair(&old)),
                "/Auth/refresh" => (200, pair(&new)),
                _ if auth == format!("Bearer {new}") => (200, json!([7])),
                _ => (401, json!({})),
            }
        });
        let store = rune::credentials::Credentials::memory();
        let (account, _) = sign_in(&url, store, "me@x.gg", "pw", false).unwrap();
        let got: Result<Vec<i64>, _> = send(&format!("{url}/data"), Some(&json!({})), &account);
        assert_eq!(got.map_err(ApiError::message), Ok(vec![7]));
        assert_eq!(*log.lock().unwrap(), ["/Auth/login", "/data", "/Auth/refresh", "/data"]);
    }
}
