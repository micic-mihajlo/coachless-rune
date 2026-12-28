use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

const COACHLESS_API: &str = "https://api.coachless.gg/api";
const DDRAGON_BASE: &str = "https://ddragon.leagueoflegends.com";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    All,
    Top,
    Jungle,
    Mid,
    Bot,
    Support,
}

impl Role {
    pub const ALL_PLAYABLE: [Role; 5] = [
        Role::Top,
        Role::Jungle,
        Role::Mid,
        Role::Bot,
        Role::Support,
    ];

    pub const ALL_WITH_ANY: [Role; 6] = [
        Role::All,
        Role::Top,
        Role::Jungle,
        Role::Mid,
        Role::Bot,
        Role::Support,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Role::All => "All",
            Role::Top => "Top",
            Role::Jungle => "Jungle",
            Role::Mid => "Mid",
            Role::Bot => "Bot",
            Role::Support => "Support",
        }
    }

    pub fn api_id(self) -> i64 {
        match self {
            Role::All | Role::Top => 0,
            Role::Jungle => 1,
            Role::Mid => 2,
            Role::Bot => 3,
            Role::Support => 4,
        }
    }

    pub fn from_api_id(id: i64) -> Self {
        match id {
            0 => Role::Top,
            1 => Role::Jungle,
            2 => Role::Mid,
            3 => Role::Bot,
            4 => Role::Support,
            _ => Role::Top,
        }
    }

    pub fn from_lcu_position(pos: &str) -> Option<Self> {
        match pos.trim().to_ascii_lowercase().as_str() {
            "top" => Some(Role::Top),
            "jungle" => Some(Role::Jungle),
            "middle" | "mid" => Some(Role::Mid),
            "bottom" | "bot" => Some(Role::Bot),
            "utility" | "support" => Some(Role::Support),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RankBracket {
    EmeraldPlus,
    DiamondPlus,
    All,
}

impl RankBracket {
    pub const ALL_OPTS: [RankBracket; 3] = [
        RankBracket::EmeraldPlus,
        RankBracket::DiamondPlus,
        RankBracket::All,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RankBracket::EmeraldPlus => "Emerald+",
            RankBracket::DiamondPlus => "Diamond+",
            RankBracket::All => "All Ranks",
        }
    }

    pub fn tiers(self) -> Vec<i64> {
        match self {
            RankBracket::EmeraldPlus => vec![5, 6, 7, 8, 9],
            RankBracket::DiamondPlus => vec![6, 7, 8, 9],
            RankBracket::All => vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DDragonData {
    pub patch_major: i64,
    pub patch_minor: i64,
    pub patch_label: String,
    pub champs_by_id: HashMap<i64, String>,
    pub champs_by_norm: HashMap<String, i64>,
    pub items_by_id: HashMap<i64, String>,
    pub runes_by_id: HashMap<i64, String>,
    pub trees_by_id: HashMap<i64, String>,
    pub spells_by_id: HashMap<i64, String>,
}

impl DDragonData {
    pub fn resolve_champion(&self, input: &str) -> Option<(i64, String)> {
        let norm = normalize_name(input);
        if let Some(&cid) = self.champs_by_norm.get(&norm) {
            return Some((cid, self.champ_name(cid)));
        }
        // Prefix fallback for quick typing (e.g. "kaisa", "aurel")
        for (k, &cid) in &self.champs_by_norm {
            if k.starts_with(&norm) && !norm.is_empty() {
                return Some((cid, self.champ_name(cid)));
            }
        }
        None
    }

    pub fn champ_name(&self, id: i64) -> String {
        self.champs_by_id
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("Champion #{id}"))
    }

    pub fn item_name(&self, id: i64) -> String {
        self.items_by_id
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("Item #{id}"))
    }

    pub fn rune_name(&self, id: i64) -> String {
        if let Some(name) = self.runes_by_id.get(&id) {
            return name.clone();
        }
        shard_name(id)
            .map(str::to_string)
            .unwrap_or_else(|| format!("Rune #{id}"))
    }

    pub fn tree_name(&self, id: i64) -> String {
        self.trees_by_id
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("Tree #{id}"))
    }

    pub fn spell_name(&self, id: i64) -> String {
        self.spells_by_id
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("Spell #{id}"))
    }
}

#[derive(Clone, Debug)]
pub struct WpaRune {
    pub name: String,
    pub wpa: f64,
    pub games: i64,
}

#[derive(Clone, Debug)]
pub struct SpellDuo {
    pub spells: Vec<String>,
    pub wpa: Option<f64>,
    pub games: i64,
}

#[derive(Clone, Debug)]
pub struct RecommendedBuild {
    pub tier: String,
    pub most_popular: bool,
    pub winrate: f64,
    pub games: i64,
    pub keystone: String,
    pub starters: Vec<String>,
    pub first_item: String,
    pub second_item: String,
    pub primary_tree: String,
    pub secondary_tree: String,
    pub selected_runes: Vec<String>,
    pub selected_shards: Vec<String>,
    pub top_wpa_runes: Vec<WpaRune>,
}

#[derive(Clone, Debug)]
pub struct BuildReport {
    pub champion: String,
    pub role: Role,
    pub vs: Option<String>,
    pub patch: String,
    pub rank: String,
    pub builds: Vec<RecommendedBuild>,
    pub spell_duos: Vec<SpellDuo>,
    pub note: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TierEntry {
    pub champion: String,
    pub role: Role,
    pub tier: String,
    pub winrate: f64,
    pub pick_rate: f64,
    pub ban_rate: f64,
    pub games: i64,
}

#[derive(Clone, Debug)]
pub struct FunBuildEntry {
    pub champion: String,
    pub role: Role,
    pub winrate: f64,
    pub pick_rate: f64,
    pub games: i64,
    pub keystone: String,
    pub first_item: String,
}

#[derive(Deserialize, Serialize)]
struct PatchDto {
    label: String,
    major: i64,
    patch: i64,
}

pub fn normalize_name(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn tier_label(tier: i64) -> String {
    match tier {
        0 => "S+".into(),
        1 => "S".into(),
        2 => "A".into(),
        3 => "B".into(),
        4 => "C".into(),
        _ => "D".into(),
    }
}

fn shard_name(id: i64) -> Option<&'static str> {
    match id {
        5001 => Some("Health Scaling"),
        5002 => Some("Armor"),
        5003 => Some("Magic Resist"),
        5005 => Some("Attack Speed"),
        5007 => Some("Ability Haste"),
        5008 => Some("Adaptive Force"),
        5010 => Some("Move Speed"),
        5011 => Some("Health"),
        5013 => Some("Tenacity & Slow Resist"),
        _ => None,
    }
}

fn http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("coachless-rune/0.1.0")
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

pub fn load_metadata() -> Result<DDragonData, String> {
    let client = http_client()?;

    let patches: Vec<PatchDto> = client
        .get(format!("{COACHLESS_API}/ChampionWinprob/GetPatches"))
        .send()
        .map_err(|e| format!("Patches request failed: {e}"))?
        .json()
        .map_err(|e| format!("Patches parse failed: {e}"))?;

    let latest = patches
        .into_iter()
        .max_by_key(|p| (p.major, p.patch))
        .ok_or_else(|| "No patches returned by Coachless".to_string())?;

    let versions: Vec<String> = client
        .get(format!("{DDRAGON_BASE}/api/versions.json"))
        .send()
        .map_err(|e| format!("DDragon versions failed: {e}"))?
        .json()
        .map_err(|e| format!("DDragon versions parse failed: {e}"))?;
    let dd_ver = versions
        .first()
        .cloned()
        .unwrap_or_else(|| "16.24.1".into());

    let base = format!("{DDRAGON_BASE}/cdn/{dd_ver}/data/en_US");
    let champs_json: Value = client
        .get(format!("{base}/champion.json"))
        .send()
        .and_then(|r| r.json())
        .map_err(|e| format!("DDragon champion.json failed: {e}"))?;
    let items_json: Value = client
        .get(format!("{base}/item.json"))
        .send()
        .and_then(|r| r.json())
        .map_err(|e| format!("DDragon item.json failed: {e}"))?;
    let runes_json: Value = client
        .get(format!("{base}/runesReforged.json"))
        .send()
        .and_then(|r| r.json())
        .map_err(|e| format!("DDragon runesReforged.json failed: {e}"))?;
    let spells_json: Value = client
        .get(format!("{base}/summoner.json"))
        .send()
        .and_then(|r| r.json())
        .map_err(|e| format!("DDragon summoner.json failed: {e}"))?;

    let mut champs_by_id = HashMap::new();
    let mut champs_by_norm = HashMap::new();
    if let Some(map) = champs_json.get("data").and_then(Value::as_object) {
        for (key, info) in map {
            if let (Some(id_str), Some(name)) = (
                info.get("key").and_then(Value::as_str),
                info.get("name").and_then(Value::as_str),
            ) && let Ok(id) = id_str.parse::<i64>()
            {
                champs_by_id.insert(id, name.to_string());
                champs_by_norm.insert(normalize_name(name), id);
                champs_by_norm.insert(normalize_name(key), id);
            }
        }
    }

    for (alias, target) in [
        ("cho", "chogath"),
        ("kog", "kogmaw"),
        ("j4", "jarvaniv"),
        ("mf", "missfortune"),
        ("tk", "tahmkench"),
        ("tf", "twistedfate"),
        ("vel", "velkoz"),
        ("ww", "warwick"),
        ("gp", "gangplank"),
        ("yi", "masteryi"),
        ("lb", "leblanc"),
        ("kat", "katarina"),
        ("mundo", "drmundo"),
        ("asol", "aurelionsol"),
        ("xin", "xinzhao"),
        ("zil", "zilean"),
    ] {
        if let Some(&id) = champs_by_norm.get(target) {
            champs_by_norm.insert(alias.to_string(), id);
        }
    }

    let mut items_by_id = HashMap::new();
    if let Some(map) = items_json.get("data").and_then(Value::as_object) {
        for (id_str, info) in map {
            if let (Ok(id), Some(name)) = (
                id_str.parse::<i64>(),
                info.get("name").and_then(Value::as_str),
            ) {
                items_by_id.insert(id, name.to_string());
            }
        }
    }

    let mut runes_by_id = HashMap::new();
    let mut trees_by_id = HashMap::new();
    if let Some(arr) = runes_json.as_array() {
        for tree in arr {
            if let (Some(tid), Some(tname)) = (
                tree.get("id").and_then(Value::as_i64),
                tree.get("name").and_then(Value::as_str),
            ) {
                trees_by_id.insert(tid, tname.to_string());
            }
            if let Some(slots) = tree.get("slots").and_then(Value::as_array) {
                for slot in slots {
                    if let Some(runes) = slot.get("runes").and_then(Value::as_array) {
                        for r in runes {
                            if let (Some(rid), Some(rname)) = (
                                r.get("id").and_then(Value::as_i64),
                                r.get("name").and_then(Value::as_str),
                            ) {
                                runes_by_id.insert(rid, rname.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    let mut spells_by_id = HashMap::new();
    if let Some(map) = spells_json.get("data").and_then(Value::as_object) {
        for info in map.values() {
            if let (Some(id_str), Some(name)) = (
                info.get("key").and_then(Value::as_str),
                info.get("name").and_then(Value::as_str),
            ) && let Ok(id) = id_str.parse::<i64>()
            {
                spells_by_id.insert(id, name.to_string());
            }
        }
    }

    Ok(DDragonData {
        patch_major: latest.major,
        patch_minor: latest.patch,
        patch_label: latest.label,
        champs_by_id,
        champs_by_norm,
        items_by_id,
        runes_by_id,
        trees_by_id,
        spells_by_id,
    })
}

pub fn fetch_builds(
    dd: &DDragonData,
    champion_query: &str,
    role: Role,
    rank: RankBracket,
    vs_query: &str,
) -> Result<BuildReport, String> {
    let (cid, cname) = dd
        .resolve_champion(champion_query)
        .ok_or_else(|| format!("Champion '{champion_query}' not found"))?;
    let vs_resolved = if vs_query.trim().is_empty() {
        None
    } else {
        dd.resolve_champion(vs_query)
    };

    let client = http_client()?;
    let role_id = if role == Role::All { 0 } else { role.api_id() };

    let query_api = |tiers: Vec<i64>, matchup_id: Option<i64>| -> Result<Value, String> {
        let mut cf = json!({
            "championIds": [cid],
            "leagueTiers": tiers,
            "role": role_id,
            "patch": { "major": dd.patch_major, "patch": dd.patch_minor }
        });
        if let Some(mid) = matchup_id {
            cf["matchupChampionIds"] = json!([mid]);
        }
        let resp = client
            .post(format!("{COACHLESS_API}/ChampionWinprob/GetRecommendedBuilds"))
            .json(&json!({ "commonFilters": cf }))
            .send()
            .map_err(|e| format!("Coachless request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Coachless HTTP {}", resp.status()));
        }
        resp.json::<Value>()
            .map_err(|e| format!("Failed parsing builds JSON: {e}"))
    };

    let mut effective_rank = rank.label().to_string();
    let mut note: Option<String> = None;
    let mut data = query_api(rank.tiers(), vs_resolved.as_ref().map(|(id, _)| *id))?;

    let empty = data
        .get("builds")
        .and_then(Value::as_array)
        .map(Vec::is_empty)
        .unwrap_or(true);
    if empty && rank != RankBracket::All {
        let fallback = query_api(
            RankBracket::All.tiers(),
            vs_resolved.as_ref().map(|(id, _)| *id),
        )?;
        let fb_has = fallback
            .get("builds")
            .and_then(Value::as_array)
            .map(|v| !v.is_empty())
            .unwrap_or(false);
        if fb_has {
            data = fallback;
            effective_rank = "All Ranks".into();
            note = Some(format!(
                "Small sample in {} — fell back to All Ranks.",
                rank.label()
            ));
        }
    }

    let mut builds = Vec::new();
    if let Some(arr) = data.get("builds").and_then(Value::as_array) {
        for b in arr {
            let runes_obj = b.get("runes").unwrap_or(&Value::Null);
            let mut rune_stats: Vec<WpaRune> = runes_obj
                .get("runeStats")
                .and_then(Value::as_array)
                .map(|rs_arr| {
                    rs_arr
                        .iter()
                        .filter_map(|rs| {
                            let wpa = rs.get("wpa").and_then(Value::as_f64)?;
                            let games = rs.get("occurrence").and_then(Value::as_i64).unwrap_or(0);
                            if games < 200 {
                                return None;
                            }
                            let rid = rs.get("rune").and_then(Value::as_i64)?;
                            Some(WpaRune {
                                name: dd.rune_name(rid),
                                wpa,
                                games,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            rune_stats.sort_by(|a, b| b.wpa.total_cmp(&a.wpa));
            rune_stats.truncate(6);

            let starters = b
                .get("starterIds")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_i64)
                        .map(|id| dd.item_name(id))
                        .collect()
                })
                .unwrap_or_default();

            let selected_runes = runes_obj
                .get("selectedRunes")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_i64)
                        .map(|id| dd.rune_name(id))
                        .collect()
                })
                .unwrap_or_default();

            let selected_shards = runes_obj
                .get("selectedShards")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_i64)
                        .map(|id| dd.rune_name(id))
                        .collect()
                })
                .unwrap_or_default();

            builds.push(RecommendedBuild {
                tier: tier_label(b.get("tier").and_then(Value::as_i64).unwrap_or(3)),
                most_popular: b
                    .get("mostPopular")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                winrate: b.get("winrate").and_then(Value::as_f64).unwrap_or(0.0),
                games: b.get("occurrence").and_then(Value::as_i64).unwrap_or(0),
                keystone: dd.rune_name(b.get("keystone").and_then(Value::as_i64).unwrap_or(0)),
                starters,
                first_item: dd.item_name(b.get("firstItemId").and_then(Value::as_i64).unwrap_or(0)),
                second_item: dd
                    .item_name(b.get("secondItemId").and_then(Value::as_i64).unwrap_or(0)),
                primary_tree: dd
                    .tree_name(runes_obj.get("primaryTree").and_then(Value::as_i64).unwrap_or(0)),
                secondary_tree: dd.tree_name(
                    runes_obj
                        .get("secondaryTree")
                        .and_then(Value::as_i64)
                        .unwrap_or(0),
                ),
                selected_runes,
                selected_shards,
                top_wpa_runes: rune_stats,
            });
        }
    }

    let mut spell_duos = Vec::new();
    if let Some(arr) = data.get("spellDuos").and_then(Value::as_array) {
        for sd in arr.iter().take(4) {
            let spells = sd
                .get("spellIds")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_i64)
                        .map(|id| dd.spell_name(id))
                        .collect()
                })
                .unwrap_or_default();
            spell_duos.push(SpellDuo {
                spells,
                wpa: sd.get("wpa").and_then(Value::as_f64),
                games: sd.get("occurrence").and_then(Value::as_i64).unwrap_or(0),
            });
        }
    }

    Ok(BuildReport {
        champion: cname,
        role: if role == Role::All { Role::Top } else { role },
        vs: vs_resolved.map(|(_, n)| n),
        patch: dd.patch_label.clone(),
        rank: effective_rank,
        builds,
        spell_duos,
        note,
    })
}

pub fn fetch_tier_list(
    dd: &DDragonData,
    role: Role,
    rank: RankBracket,
    off_meta_only: bool,
) -> Result<Vec<TierEntry>, String> {
    let client = http_client()?;
    let payload = json!({
        "commonFilters": {
            "leagueTiers": rank.tiers(),
            "role": role.api_id(),
            "patch": { "major": dd.patch_major, "patch": dd.patch_minor }
        }
    });
    let rows: Vec<Value> = client
        .post(format!("{COACHLESS_API}/Champions/GetTierList"))
        .json(&payload)
        .send()
        .map_err(|e| format!("TierList request failed: {e}"))?
        .json()
        .map_err(|e| format!("TierList parse failed: {e}"))?;

    let mut entries = Vec::new();
    for row in rows {
        let games = row.get("occurrence").and_then(Value::as_i64).unwrap_or(0);
        if games < 1500 {
            continue;
        }
        let rid = row.get("role").and_then(Value::as_i64).unwrap_or(0);
        let row_role = Role::from_api_id(rid);
        if role != Role::All && row_role != role {
            continue;
        }
        let pr = row.get("pickRate").and_then(Value::as_f64).unwrap_or(0.0);
        if off_meta_only && pr > 2.5 {
            continue;
        }
        let cid = row.get("championId").and_then(Value::as_i64).unwrap_or(0);
        entries.push(TierEntry {
            champion: dd.champ_name(cid),
            role: row_role,
            tier: tier_label(row.get("tier").and_then(Value::as_i64).unwrap_or(3)),
            winrate: row.get("winrate").and_then(Value::as_f64).unwrap_or(0.0),
            pick_rate: pr,
            ban_rate: row.get("banRate").and_then(Value::as_f64).unwrap_or(0.0),
            games,
        });
    }
    entries.sort_by(|a, b| b.winrate.total_cmp(&a.winrate));
    entries.truncate(40);
    Ok(entries)
}

pub fn fetch_fun_builds(
    dd: &DDragonData,
    role: Role,
    rank: RankBracket,
) -> Result<Vec<FunBuildEntry>, String> {
    let client = http_client()?;
    let payload = json!({
        "commonFilters": {
            "leagueTiers": rank.tiers(),
            "role": role.api_id(),
            "patch": { "major": dd.patch_major, "patch": dd.patch_minor }
        }
    });
    let tl_rows: Vec<Value> = client
        .post(format!("{COACHLESS_API}/Champions/GetTierList"))
        .json(&payload)
        .send()
        .and_then(|r| r.json())
        .map_err(|e| format!("FunBuilds tier list failed: {e}"))?;
    let pb_rows: Vec<Value> = client
        .post(format!("{COACHLESS_API}/Champions/GetPopularBuilds"))
        .json(&payload)
        .send()
        .and_then(|r| r.json())
        .unwrap_or_default();

    let mut popular: HashMap<(i64, i64), (String, String)> = HashMap::new();
    for p in pb_rows {
        let cid = p.get("championId").and_then(Value::as_i64).unwrap_or(0);
        let rid = p.get("role").and_then(Value::as_i64).unwrap_or(0);
        if let Some(b) = p.get("build") {
            let ks = b
                .get("keystone")
                .and_then(Value::as_i64)
                .map(|id| dd.rune_name(id))
                .unwrap_or_default();
            let first = b
                .get("firstItemId")
                .and_then(Value::as_i64)
                .map(|id| dd.item_name(id))
                .unwrap_or_default();
            popular.insert((cid, rid), (ks, first));
        }
    }

    let mut out = Vec::new();
    for row in tl_rows {
        let games = row.get("occurrence").and_then(Value::as_i64).unwrap_or(0);
        let wr = row.get("winrate").and_then(Value::as_f64).unwrap_or(0.0);
        let pr = row.get("pickRate").and_then(Value::as_f64).unwrap_or(0.0);
        if games < 3000 || wr < 51.0 || pr > 2.5 {
            continue;
        }
        let rid = row.get("role").and_then(Value::as_i64).unwrap_or(0);
        let row_role = Role::from_api_id(rid);
        if role != Role::All && row_role != role {
            continue;
        }
        let cid = row.get("championId").and_then(Value::as_i64).unwrap_or(0);
        let (ks, first) = popular
            .get(&(cid, rid))
            .cloned()
            .unwrap_or_else(|| ("Click to inspect".into(), "Off-Meta".into()));
        out.push(FunBuildEntry {
            champion: dd.champ_name(cid),
            role: row_role,
            winrate: wr,
            pick_rate: pr,
            games,
            keystone: ks,
            first_item: first,
        });
    }
    out.sort_by(|a, b| b.winrate.total_cmp(&a.winrate));
    out.truncate(14);
    Ok(out)
}
