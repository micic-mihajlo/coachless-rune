use reqwest::blocking::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

const COACHLESS_API: &str = "https://api.coachless.gg/api";
const DDRAGON_BASE: &str = "https://ddragon.leagueoflegends.com";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChampMeta {
    pub id: i64,
    pub key: String,
    pub name: String,
    pub title: String,
    pub tags: Vec<String>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct DDragonData {
    pub ddragon_version: String,
    pub patch_major: i64,
    pub patch_minor: i64,
    pub patch_label: String,
    pub champions: Vec<ChampMeta>,
    pub champs_by_id: HashMap<i64, String>,
    pub champs_by_norm: HashMap<String, i64>,
    pub champ_key_by_id: HashMap<i64, String>,
    pub champ_title_by_id: HashMap<i64, String>,
    pub items_by_id: HashMap<i64, String>,
    pub runes_by_id: HashMap<i64, String>,
    pub rune_icon_by_id: HashMap<i64, String>,
    pub trees_by_id: HashMap<i64, String>,
    pub tree_icon_by_id: HashMap<i64, String>,
    pub spells_by_id: HashMap<i64, String>,
    pub spell_key_by_id: HashMap<i64, String>,
}

#[allow(dead_code)]
impl DDragonData {
    pub fn resolve_champion(&self, input: &str) -> Option<(i64, String)> {
        let norm = normalize_name(input);
        if norm.is_empty() {
            return None;
        }
        if let Some(&cid) = self.champs_by_norm.get(&norm) {
            return Some((cid, self.champ_name(cid)));
        }
        // Deterministic prefix fallback over sorted champions first
        for champ in &self.champions {
            if normalize_name(&champ.name).starts_with(&norm)
                || normalize_name(&champ.key).starts_with(&norm)
            {
                return Some((champ.id, champ.name.clone()));
            }
        }
        // Deterministic prefix fallback over normalized map (covers alias prefixes / synthetic tests)
        let mut norm_keys: Vec<(&String, &i64)> = self.champs_by_norm.iter().collect();
        norm_keys.sort_by(|a, b| a.0.cmp(b.0));
        for (k, &cid) in norm_keys {
            if k.starts_with(&norm) {
                return Some((cid, self.champ_name(cid)));
            }
        }
        None
    }

    /// Filter champions for the visual champion picker.
    /// Supports exact/alias match, prefix match, and substring match on name/key/title,
    /// plus optional class tag filter (e.g. "Marksman", "Mage", "Fighter", "Tank", "Assassin", "Support").
    pub fn search_champions(&self, query: &str, tag_filter: Option<&str>) -> Vec<&ChampMeta> {
        let norm = normalize_name(query);
        let tag_lower = tag_filter
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty() && t != "all");

        let matches_tag = |c: &ChampMeta| -> bool {
            match &tag_lower {
                None => true,
                Some(t) => c.tags.iter().any(|ct| ct.to_ascii_lowercase() == *t),
            }
        };

        if norm.is_empty() {
            return self
                .champions
                .iter()
                .filter(|c| matches_tag(c))
                .collect();
        }

        let alias_target = self.champs_by_norm.get(&norm).copied();
        let mut exact_or_alias = Vec::new();
        let mut prefix = Vec::new();
        let mut substring = Vec::new();

        for c in &self.champions {
            if !matches_tag(c) {
                continue;
            }
            let name_norm = normalize_name(&c.name);
            let key_norm = normalize_name(&c.key);
            if alias_target == Some(c.id) || name_norm == norm || key_norm == norm {
                exact_or_alias.push(c);
            } else if name_norm.starts_with(&norm) || key_norm.starts_with(&norm) {
                prefix.push(c);
            } else if name_norm.contains(&norm)
                || key_norm.contains(&norm)
                || normalize_name(&c.title).contains(&norm)
            {
                substring.push(c);
            }
        }

        exact_or_alias.extend(prefix);
        exact_or_alias.extend(substring);
        exact_or_alias
    }

    pub fn champ_name(&self, id: i64) -> String {
        self.champs_by_id
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("Champion #{id}"))
    }

    pub fn champ_key(&self, id: i64) -> String {
        self.champ_key_by_id.get(&id).cloned().unwrap_or_default()
    }

    pub fn champ_key_opt(&self, id: i64) -> Option<String> {
        self.champ_key_by_id.get(&id).cloned()
    }

    pub fn champ_title(&self, id: i64) -> String {
        self.champ_title_by_id.get(&id).cloned().unwrap_or_default()
    }

    pub fn champ_meta(&self, id: i64) -> Option<&ChampMeta> {
        self.champions.iter().find(|c| c.id == id)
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

    pub fn rune_icon(&self, id: i64) -> String {
        if let Some(icon) = self.rune_icon_by_id.get(&id) {
            return icon.clone();
        }
        shard_icon(id).map(str::to_string).unwrap_or_default()
    }

    pub fn tree_name(&self, id: i64) -> String {
        self.trees_by_id
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("Tree #{id}"))
    }

    pub fn tree_icon(&self, id: i64) -> String {
        self.tree_icon_by_id.get(&id).cloned().unwrap_or_default()
    }

    pub fn spell_name(&self, id: i64) -> String {
        self.spells_by_id
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("Spell #{id}"))
    }

    pub fn spell_key(&self, id: i64) -> String {
        self.spell_key_by_id.get(&id).cloned().unwrap_or_default()
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoachlessAuth {
    pub cookie: Option<String>,
    pub auth_header: Option<String>,
}

#[allow(dead_code)]
impl CoachlessAuth {
    pub fn is_configured(&self) -> bool {
        self.cookie.is_some() || self.auth_header.is_some()
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct RoleSummary {
    pub role: Role,
    pub winrate: f64,
    pub pick_rate: f64,
    pub games: i64,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct WpaRune {
    pub rune_id: i64,
    pub name: String,
    pub icon: String,
    pub wpa: f64,
    pub games: i64,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct SpellDuo {
    pub spell_ids: Vec<i64>,
    pub spells: Vec<String>,
    pub spell_keys: Vec<String>,
    pub wpa: Option<f64>,
    pub games: i64,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct RecommendedBuild {
    pub tier: String,
    pub most_popular: bool,
    pub winrate: f64,
    pub games: i64,
    pub keystone_id: i64,
    pub keystone: String,
    pub keystone_icon: String,
    pub starter_ids: Vec<i64>,
    pub starters: Vec<String>,
    pub first_item_id: i64,
    pub first_item: String,
    pub second_item_id: i64,
    pub second_item: String,
    pub primary_tree: String,
    pub primary_tree_icon: String,
    pub secondary_tree: String,
    pub secondary_tree_icon: String,
    pub selected_runes: Vec<String>,
    pub selected_rune_icons: Vec<(String, String)>,
    pub selected_shards: Vec<String>,
    pub top_wpa_runes: Vec<WpaRune>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct BuildReport {
    pub champion_id: i64,
    pub champion: String,
    pub champion_key: String,
    pub champion_title: String,
    pub role: Role,
    pub vs_id: Option<i64>,
    pub vs: Option<String>,
    pub vs_key: Option<String>,
    pub patch: String,
    pub rank: String,
    pub builds: Vec<RecommendedBuild>,
    pub spell_duos: Vec<SpellDuo>,
    pub available_roles: Vec<RoleSummary>,
    pub note: Option<String>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct TierEntry {
    pub champion_id: i64,
    pub champion: String,
    pub champion_key: String,
    pub role: Role,
    pub tier: String,
    pub winrate: f64,
    pub pick_rate: f64,
    pub ban_rate: f64,
    pub games: i64,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct FunBuildEntry {
    pub champion_id: i64,
    pub champion: String,
    pub champion_key: String,
    pub role: Role,
    pub winrate: f64,
    pub pick_rate: f64,
    pub games: i64,
    pub keystone: String,
    pub keystone_icon: String,
    pub first_item: String,
    pub first_item_id: i64,
    pub second_item: String,
    pub second_item_id: i64,
    pub build_winrate: Option<f64>,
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

pub fn tier_label(tier: i64) -> String {
    match tier {
        0 => "S+".into(),
        1 => "S".into(),
        2 => "A".into(),
        3 => "B".into(),
        4 => "C".into(),
        _ => "D".into(),
    }
}

#[allow(dead_code)]
pub fn shard_name(id: i64) -> Option<&'static str> {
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

#[allow(dead_code)]
pub fn shard_icon(id: i64) -> Option<&'static str> {
    match id {
        5001 => Some("perk-images/StatMods/StatModsHealthScalingIcon.png"),
        5002 => Some("perk-images/StatMods/StatModsArmorIcon.png"),
        5003 => Some("perk-images/StatMods/StatModsMagicResIcon.png"),
        5005 => Some("perk-images/StatMods/StatModsAttackSpeedIcon.png"),
        5007 => Some("perk-images/StatMods/StatModsCDRScalingIcon.png"),
        5008 => Some("perk-images/StatMods/StatModsAdaptiveForceIcon.png"),
        5010 => Some("perk-images/StatMods/StatModsMovementSpeedIcon.png"),
        5011 => Some("perk-images/StatMods/StatModsHealthPlusIcon.png"),
        5013 => Some("perk-images/StatMods/StatModsTenacityIcon.png"),
        _ => None,
    }
}

const CHAMPION_ALIASES: &[(&str, &str)] = &[
    ("cho", "chogath"),
    ("kog", "kogmaw"),
    ("j4", "jarvaniv"),
    ("mf", "missfortune"),
    ("tk", "tahmkench"),
    ("tahm", "tahmkench"),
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
    ("kaisa", "kaisa"),
    ("ksante", "ksante"),
    ("khazix", "khazix"),
    ("kha", "khazix"),
    ("k6", "khazix"),
    ("reksai", "reksai"),
    ("rek", "reksai"),
    ("belveth", "belveth"),
    ("bel", "belveth"),
    ("heca", "hecarim"),
    ("hec", "hecarim"),
    ("heimer", "heimerdinger"),
    ("donger", "heimerdinger"),
    ("malph", "malphite"),
    ("morde", "mordekaiser"),
    ("mord", "mordekaiser"),
    ("naut", "nautilus"),
    ("noc", "nocturne"),
    ("panth", "pantheon"),
    ("ren", "renekton"),
    ("renek", "renekton"),
    ("sej", "sejuani"),
    ("shyv", "shyvana"),
    ("trist", "tristana"),
    ("trynd", "tryndamere"),
    ("trynda", "tryndamere"),
    ("vlad", "vladimir"),
    ("voli", "volibear"),
    ("ali", "alistar"),
    ("aphel", "aphelios"),
    ("aph", "aphelios"),
    ("blitz", "blitzcrank"),
    ("cait", "caitlyn"),
    ("cam", "camille"),
    ("cass", "cassiopeia"),
    ("cassio", "cassiopeia"),
    ("ez", "ezreal"),
    ("fid", "fiddlesticks"),
    ("fiddle", "fiddlesticks"),
    ("kass", "kassadin"),
    ("lee", "leesin"),
    ("liss", "lissandra"),
    ("malz", "malzahar"),
    ("mao", "maokai"),
    ("morg", "morgana"),
    ("nid", "nidalee"),
    ("nida", "nidalee"),
    ("ori", "orianna"),
    ("sera", "seraphine"),
    ("skar", "skarner"),
    ("sora", "soraka"),
    ("vik", "viktor"),
    ("wu", "wukong"),
    ("yas", "yasuo"),
    ("nunu", "nunuwillump"),
    ("renata", "renataglasc"),
    ("glasc", "renataglasc"),
];

pub fn apply_champion_aliases(champs_by_norm: &mut HashMap<String, i64>) {
    for &(alias, target) in CHAMPION_ALIASES {
        if let Some(&id) = champs_by_norm.get(target) {
            champs_by_norm.entry(alias.to_string()).or_insert(id);
        }
    }
}

/// Parse a simple `.env` file payload into key-value pairs.
pub fn parse_dotenv_str(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let stripped = trimmed
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(trimmed);
        let Some((k, v)) = stripped.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let mut val = v.trim();
        if ((val.starts_with('"') && val.ends_with('"'))
            || (val.starts_with('\'') && val.ends_with('\'')))
            && val.len() >= 2
        {
            val = &val[1..val.len() - 1];
        }
        if !val.is_empty() {
            map.insert(key.to_string(), val.to_string());
        }
    }
    map
}

fn read_dotenv_map() -> HashMap<String, String> {
    let mut candidates = vec![Path::new(".env").to_path_buf()];
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join(".env"));
    }
    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            return parse_dotenv_str(&raw);
        }
    }
    HashMap::new()
}

/// Load optional Coachless Pro credentials from environment variables or a local `.env` file.
pub fn load_coachless_auth() -> CoachlessAuth {
    let env_cookie = std::env::var("COACHLESS_COOKIE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let env_auth = std::env::var("COACHLESS_AUTH_HEADER")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if env_cookie.is_some() && env_auth.is_some() {
        return CoachlessAuth {
            cookie: env_cookie,
            auth_header: env_auth,
        };
    }

    let dotenv = read_dotenv_map();
    CoachlessAuth {
        cookie: env_cookie.or_else(|| dotenv.get("COACHLESS_COOKIE").cloned()),
        auth_header: env_auth.or_else(|| dotenv.get("COACHLESS_AUTH_HEADER").cloned()),
    }
}

fn apply_auth(mut req: RequestBuilder, auth: &CoachlessAuth) -> RequestBuilder {
    if let Some(ref cookie) = auth.cookie {
        req = req.header("Cookie", cookie);
    }
    if let Some(ref header) = auth.auth_header {
        req = req.header("Authorization", header);
    }
    req
}

fn http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("coachless-rune/0.2.0")
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

pub fn load_metadata() -> Result<DDragonData, String> {
    let client = http_client()?;
    let auth = load_coachless_auth();

    // Fetch Coachless patches and DDragon version list in parallel
    let (patches_res, versions_res) = std::thread::scope(|s| {
        let p_handle = s.spawn(|| {
            apply_auth(
                client.get(format!("{COACHLESS_API}/ChampionWinprob/GetPatches")),
                &auth,
            )
            .send()
            .map_err(|e| format!("Patches request failed: {e}"))?
            .json::<Vec<PatchDto>>()
            .map_err(|e| format!("Patches parse failed: {e}"))
        });
        let v_handle = s.spawn(|| {
            client
                .get(format!("{DDRAGON_BASE}/api/versions.json"))
                .send()
                .map_err(|e| format!("DDragon versions failed: {e}"))?
                .json::<Vec<String>>()
                .map_err(|e| format!("DDragon versions parse failed: {e}"))
        });
        (
            p_handle
                .join()
                .unwrap_or_else(|_| Err("Patches thread panicked".into())),
            v_handle
                .join()
                .unwrap_or_else(|_| Err("DDragon versions thread panicked".into())),
        )
    });

    let patches = patches_res?;
    let latest = patches
        .into_iter()
        .max_by_key(|p| (p.major, p.patch))
        .ok_or_else(|| "No patches returned by Coachless".to_string())?;

    let versions = versions_res?;
    let dd_ver = versions
        .first()
        .cloned()
        .unwrap_or_else(|| "16.24.1".into());

    let base = format!("{DDRAGON_BASE}/cdn/{dd_ver}/data/en_US");

    // Fetch all 4 DDragon JSON files in parallel for snappy startup
    let (champs_res, items_res, runes_res, spells_res) = std::thread::scope(|s| {
        let c_h = s.spawn(|| {
            client
                .get(format!("{base}/champion.json"))
                .send()
                .and_then(|r| r.json::<Value>())
                .map_err(|e| format!("DDragon champion.json failed: {e}"))
        });
        let i_h = s.spawn(|| {
            client
                .get(format!("{base}/item.json"))
                .send()
                .and_then(|r| r.json::<Value>())
                .map_err(|e| format!("DDragon item.json failed: {e}"))
        });
        let r_h = s.spawn(|| {
            client
                .get(format!("{base}/runesReforged.json"))
                .send()
                .and_then(|r| r.json::<Value>())
                .map_err(|e| format!("DDragon runesReforged.json failed: {e}"))
        });
        let s_h = s.spawn(|| {
            client
                .get(format!("{base}/summoner.json"))
                .send()
                .and_then(|r| r.json::<Value>())
                .map_err(|e| format!("DDragon summoner.json failed: {e}"))
        });
        (
            c_h.join()
                .unwrap_or_else(|_| Err("champion.json thread panicked".into())),
            i_h.join()
                .unwrap_or_else(|_| Err("item.json thread panicked".into())),
            r_h.join()
                .unwrap_or_else(|_| Err("runesReforged.json thread panicked".into())),
            s_h.join()
                .unwrap_or_else(|_| Err("summoner.json thread panicked".into())),
        )
    });

    let champs_json = champs_res?;
    let items_json = items_res?;
    let runes_json = runes_res?;
    let spells_json = spells_res?;

    let mut champions = Vec::new();
    let mut champs_by_id = HashMap::new();
    let mut champs_by_norm = HashMap::new();
    let mut champ_key_by_id = HashMap::new();
    let mut champ_title_by_id = HashMap::new();

    if let Some(map) = champs_json.get("data").and_then(Value::as_object) {
        for (map_key, info) in map {
            if let (Some(id_str), Some(name)) = (
                info.get("key").and_then(Value::as_str),
                info.get("name").and_then(Value::as_str),
            ) && let Ok(id) = id_str.parse::<i64>()
            {
                let ddragon_key = info
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(map_key.as_str())
                    .to_string();
                let title = info
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let tags = info
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();

                champs_by_id.insert(id, name.to_string());
                champs_by_norm.insert(normalize_name(name), id);
                champs_by_norm.insert(normalize_name(&ddragon_key), id);
                champ_key_by_id.insert(id, ddragon_key.clone());
                champ_title_by_id.insert(id, title.clone());
                champions.push(ChampMeta {
                    id,
                    key: ddragon_key,
                    name: name.to_string(),
                    title,
                    tags,
                });
            }
        }
    }

    champions.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    apply_champion_aliases(&mut champs_by_norm);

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
    let mut rune_icon_by_id = HashMap::new();
    let mut trees_by_id = HashMap::new();
    let mut tree_icon_by_id = HashMap::new();
    if let Some(arr) = runes_json.as_array() {
        for tree in arr {
            if let (Some(tid), Some(tname)) = (
                tree.get("id").and_then(Value::as_i64),
                tree.get("name").and_then(Value::as_str),
            ) {
                trees_by_id.insert(tid, tname.to_string());
                if let Some(icon) = tree.get("icon").and_then(Value::as_str) {
                    tree_icon_by_id.insert(tid, icon.to_string());
                }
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
                                if let Some(icon) = r.get("icon").and_then(Value::as_str) {
                                    rune_icon_by_id.insert(rid, icon.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut spells_by_id = HashMap::new();
    let mut spell_key_by_id = HashMap::new();
    if let Some(map) = spells_json.get("data").and_then(Value::as_object) {
        for (map_key, info) in map {
            if let (Some(id_str), Some(name)) = (
                info.get("key").and_then(Value::as_str),
                info.get("name").and_then(Value::as_str),
            ) && let Ok(id) = id_str.parse::<i64>()
            {
                let spell_key = info
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(map_key.as_str())
                    .to_string();
                spells_by_id.insert(id, name.to_string());
                spell_key_by_id.insert(id, spell_key);
            }
        }
    }

    Ok(DDragonData {
        ddragon_version: dd_ver,
        patch_major: latest.major,
        patch_minor: latest.patch,
        patch_label: latest.label,
        champions,
        champs_by_id,
        champs_by_norm,
        champ_key_by_id,
        champ_title_by_id,
        items_by_id,
        runes_by_id,
        rune_icon_by_id,
        trees_by_id,
        tree_icon_by_id,
        spells_by_id,
        spell_key_by_id,
    })
}

enum ApiQueryError {
    AuthRequired(u16),
    Other(String),
}

fn query_recommended_builds_raw(
    client: &Client,
    auth: &CoachlessAuth,
    dd: &DDragonData,
    cid: i64,
    role_id: i64,
    tiers: Vec<i64>,
    matchup_id: Option<i64>,
    patch_additions: i64,
) -> Result<Value, ApiQueryError> {
    let mut cf = json!({
        "championIds": [cid],
        "leagueTiers": tiers,
        "role": role_id,
        "patch": { "major": dd.patch_major, "patch": dd.patch_minor }
    });
    if let Some(mid) = matchup_id {
        cf["matchupChampionIds"] = json!([mid]);
    }
    if patch_additions > 0 {
        cf["patchAdditions"] = json!(patch_additions);
    }

    let req = apply_auth(
        client
            .post(format!("{COACHLESS_API}/ChampionWinprob/GetRecommendedBuilds"))
            .json(&json!({ "commonFilters": cf })),
        auth,
    );

    let resp = req
        .send()
        .map_err(|e| ApiQueryError::Other(format!("Coachless request failed: {e}")))?;
    let status = resp.status();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err(ApiQueryError::AuthRequired(status.as_u16()));
    }
    if !status.is_success() {
        return Err(ApiQueryError::Other(format!("Coachless HTTP {status}")));
    }
    resp.json::<Value>()
        .map_err(|e| ApiQueryError::Other(format!("Failed parsing builds JSON: {e}")))
}

fn fetch_available_roles_for_champ(
    client: &Client,
    auth: &CoachlessAuth,
    dd: &DDragonData,
    cid: i64,
    rank: RankBracket,
) -> Vec<RoleSummary> {
    let query_roles = |tiers: Vec<i64>| -> Vec<RoleSummary> {
        let payload = json!({
            "commonFilters": {
                "leagueTiers": tiers,
                "role": 0,
                "patch": { "major": dd.patch_major, "patch": dd.patch_minor }
            }
        });
        let Ok(resp) = apply_auth(
            client
                .post(format!("{COACHLESS_API}/Champions/GetTierList"))
                .json(&payload),
            auth,
        )
        .send() else {
            return Vec::new();
        };
        let Ok(rows) = resp.json::<Vec<Value>>() else {
            return Vec::new();
        };
        let mut roles: Vec<RoleSummary> = rows
            .into_iter()
            .filter_map(|row| {
                let row_cid = row.get("championId").and_then(Value::as_i64)?;
                if row_cid != cid {
                    return None;
                }
                let games = row.get("occurrence").and_then(Value::as_i64).unwrap_or(0);
                if games < 100 {
                    return None;
                }
                let rid = row.get("role").and_then(Value::as_i64).unwrap_or(0);
                Some(RoleSummary {
                    role: Role::from_api_id(rid),
                    winrate: row.get("winrate").and_then(Value::as_f64).unwrap_or(0.0),
                    pick_rate: row.get("pickRate").and_then(Value::as_f64).unwrap_or(0.0),
                    games,
                })
            })
            .collect();
        roles.sort_by(|a, b| b.games.cmp(&a.games));
        roles
    };

    let primary = query_roles(rank.tiers());
    if !primary.is_empty() || rank == RankBracket::All {
        return primary;
    }
    query_roles(RankBracket::All.tiers())
}

pub fn fetch_builds(
    dd: &DDragonData,
    champion_query: &str,
    role: Role,
    rank: RankBracket,
    vs_query: &str,
) -> Result<BuildReport, String> {
    fetch_builds_with_options(dd, champion_query, role, rank, vs_query, 0)
}

#[allow(dead_code)]
pub fn fetch_builds_with_options(
    dd: &DDragonData,
    champion_query: &str,
    role: Role,
    rank: RankBracket,
    vs_query: &str,
    patch_additions: i64,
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
    let auth = load_coachless_auth();
    let role_id = if role == Role::All { 0 } else { role.api_id() };
    let matchup_id = vs_resolved.as_ref().map(|(id, _)| *id);

    let mut effective_patch_additions = patch_additions.max(0);
    let mut notes: Vec<String> = Vec::new();

    let mut data = match query_recommended_builds_raw(
        &client,
        &auth,
        dd,
        cid,
        role_id,
        rank.tiers(),
        matchup_id,
        effective_patch_additions,
    ) {
        Ok(v) => v,
        Err(ApiQueryError::AuthRequired(code)) if effective_patch_additions > 0 => {
            effective_patch_additions = 0;
            notes.push(format!(
                "Multi-patch data requires Coachless Pro auth (HTTP {code}) — fell back to current patch."
            ));
            query_recommended_builds_raw(
                &client,
                &auth,
                dd,
                cid,
                role_id,
                rank.tiers(),
                matchup_id,
                0,
            )
            .map_err(|e| match e {
                ApiQueryError::AuthRequired(c) => format!("Coachless HTTP {c}"),
                ApiQueryError::Other(msg) => msg,
            })?
        }
        Err(ApiQueryError::AuthRequired(code)) => {
            return Err(format!("Coachless HTTP {code} (authentication required)"));
        }
        Err(ApiQueryError::Other(msg)) => return Err(msg),
    };

    let mut effective_rank = rank.label().to_string();

    let empty = data
        .get("builds")
        .and_then(Value::as_array)
        .map(Vec::is_empty)
        .unwrap_or(true);
    if empty && rank != RankBracket::All {
        if let Ok(fallback) = query_recommended_builds_raw(
            &client,
            &auth,
            dd,
            cid,
            role_id,
            RankBracket::All.tiers(),
            matchup_id,
            effective_patch_additions,
        ) {
            let fb_has = fallback
                .get("builds")
                .and_then(Value::as_array)
                .map(|v| !v.is_empty())
                .unwrap_or(false);
            if fb_has {
                data = fallback;
                effective_rank = "All Ranks".into();
                notes.push(format!(
                    "Small sample in {} — fell back to All Ranks.",
                    rank.label()
                ));
            }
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
                                rune_id: rid,
                                name: dd.rune_name(rid),
                                icon: dd.rune_icon(rid),
                                wpa,
                                games,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            rune_stats.sort_by(|a, b| b.wpa.total_cmp(&a.wpa));
            rune_stats.truncate(6);

            let starter_ids: Vec<i64> = b
                .get("starterIds")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_i64).collect())
                .unwrap_or_default();
            let starters: Vec<String> = starter_ids.iter().map(|&id| dd.item_name(id)).collect();

            let selected_rune_ids: Vec<i64> = runes_obj
                .get("selectedRunes")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_i64).collect())
                .unwrap_or_default();
            let selected_runes: Vec<String> =
                selected_rune_ids.iter().map(|&id| dd.rune_name(id)).collect();
            let selected_rune_icons: Vec<(String, String)> = selected_rune_ids
                .iter()
                .map(|&id| (dd.rune_name(id), dd.rune_icon(id)))
                .collect();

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

            let keystone_id = b.get("keystone").and_then(Value::as_i64).unwrap_or(0);
            let first_item_id = b.get("firstItemId").and_then(Value::as_i64).unwrap_or(0);
            let second_item_id = b.get("secondItemId").and_then(Value::as_i64).unwrap_or(0);
            let primary_tree_id = runes_obj
                .get("primaryTree")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let secondary_tree_id = runes_obj
                .get("secondaryTree")
                .and_then(Value::as_i64)
                .unwrap_or(0);

            builds.push(RecommendedBuild {
                tier: tier_label(b.get("tier").and_then(Value::as_i64).unwrap_or(3)),
                most_popular: b
                    .get("mostPopular")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                winrate: b.get("winrate").and_then(Value::as_f64).unwrap_or(0.0),
                games: b.get("occurrence").and_then(Value::as_i64).unwrap_or(0),
                keystone_id,
                keystone: dd.rune_name(keystone_id),
                keystone_icon: dd.rune_icon(keystone_id),
                starter_ids,
                starters,
                first_item_id,
                first_item: dd.item_name(first_item_id),
                second_item_id,
                second_item: dd.item_name(second_item_id),
                primary_tree: dd.tree_name(primary_tree_id),
                primary_tree_icon: dd.tree_icon(primary_tree_id),
                secondary_tree: dd.tree_name(secondary_tree_id),
                secondary_tree_icon: dd.tree_icon(secondary_tree_id),
                selected_runes,
                selected_rune_icons,
                selected_shards,
                top_wpa_runes: rune_stats,
            });
        }
    }

    let mut spell_duos = Vec::new();
    if let Some(arr) = data.get("spellDuos").and_then(Value::as_array) {
        for sd in arr.iter().take(4) {
            let spell_ids: Vec<i64> = sd
                .get("spellIds")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_i64).collect())
                .unwrap_or_default();
            let spells = spell_ids.iter().map(|&id| dd.spell_name(id)).collect();
            let spell_keys = spell_ids.iter().map(|&id| dd.spell_key(id)).collect();
            spell_duos.push(SpellDuo {
                spell_ids,
                spells,
                spell_keys,
                wpa: sd.get("wpa").and_then(Value::as_f64),
                games: sd.get("occurrence").and_then(Value::as_i64).unwrap_or(0),
            });
        }
    }

    let available_roles = if builds.is_empty() {
        fetch_available_roles_for_champ(&client, &auth, dd, cid, rank)
    } else {
        Vec::new()
    };

    let patch_display = if effective_patch_additions > 0 {
        format!("{} (+{}p)", dd.patch_label, effective_patch_additions)
    } else {
        dd.patch_label.clone()
    };

    let note = if notes.is_empty() {
        None
    } else {
        Some(notes.join(" "))
    };

    let (vs_id, vs_name, vs_key) = match vs_resolved {
        Some((vid, vname)) => (Some(vid), Some(vname), dd.champ_key_opt(vid)),
        None => (None, None, None),
    };

    Ok(BuildReport {
        champion_id: cid,
        champion: cname,
        champion_key: dd.champ_key(cid),
        champion_title: dd.champ_title(cid),
        role: if role == Role::All { Role::Top } else { role },
        vs_id,
        vs: vs_name,
        vs_key,
        patch: patch_display,
        rank: effective_rank,
        builds,
        spell_duos,
        available_roles,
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
    let auth = load_coachless_auth();
    let payload = json!({
        "commonFilters": {
            "leagueTiers": rank.tiers(),
            "role": role.api_id(),
            "patch": { "major": dd.patch_major, "patch": dd.patch_minor }
        }
    });
    let rows: Vec<Value> = apply_auth(
        client
            .post(format!("{COACHLESS_API}/Champions/GetTierList"))
            .json(&payload),
        &auth,
    )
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
            champion_id: cid,
            champion: dd.champ_name(cid),
            champion_key: dd.champ_key(cid),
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

#[derive(Clone, Debug)]
struct EnrichedSnippet {
    keystone: String,
    keystone_icon: String,
    first_item: String,
    first_item_id: i64,
    second_item: String,
    second_item_id: i64,
    build_winrate: Option<f64>,
}

fn extract_build_snippet(dd: &DDragonData, b: &Value) -> Option<EnrichedSnippet> {
    let ks_id = b.get("keystone").and_then(Value::as_i64).unwrap_or(0);
    let first_id = b.get("firstItemId").and_then(Value::as_i64).unwrap_or(0);
    let second_id = b.get("secondItemId").and_then(Value::as_i64).unwrap_or(0);
    if ks_id == 0 && first_id == 0 {
        return None;
    }
    Some(EnrichedSnippet {
        keystone: if ks_id > 0 {
            dd.rune_name(ks_id)
        } else {
            String::new()
        },
        keystone_icon: if ks_id > 0 {
            dd.rune_icon(ks_id)
        } else {
            String::new()
        },
        first_item: if first_id > 0 {
            dd.item_name(first_id)
        } else {
            String::new()
        },
        first_item_id: first_id,
        second_item: if second_id > 0 {
            dd.item_name(second_id)
        } else {
            String::new()
        },
        second_item_id: second_id,
        build_winrate: b.get("winrate").and_then(Value::as_f64),
    })
}

pub fn fetch_fun_builds(
    dd: &DDragonData,
    role: Role,
    rank: RankBracket,
) -> Result<Vec<FunBuildEntry>, String> {
    let client = http_client()?;
    let auth = load_coachless_auth();
    let payload = json!({
        "commonFilters": {
            "leagueTiers": rank.tiers(),
            "role": role.api_id(),
            "patch": { "major": dd.patch_major, "patch": dd.patch_minor }
        }
    });

    let (tl_res, pb_rows) = std::thread::scope(|s| {
        let tl_h = s.spawn(|| {
            apply_auth(
                client
                    .post(format!("{COACHLESS_API}/Champions/GetTierList"))
                    .json(&payload),
                &auth,
            )
            .send()
            .and_then(|r| r.json::<Vec<Value>>())
            .map_err(|e| format!("FunBuilds tier list failed: {e}"))
        });
        let pb_h = s.spawn(|| {
            apply_auth(
                client
                    .post(format!("{COACHLESS_API}/Champions/GetPopularBuilds"))
                    .json(&payload),
                &auth,
            )
            .send()
            .and_then(|r| r.json::<Vec<Value>>())
            .unwrap_or_default()
        });
        (
            tl_h.join()
                .unwrap_or_else(|_| Err("TierList thread panicked".into())),
            pb_h.join().unwrap_or_default(),
        )
    });

    let tl_rows = tl_res?;

    let mut popular: HashMap<(i64, i64), EnrichedSnippet> = HashMap::new();
    for p in pb_rows {
        let cid = p.get("championId").and_then(Value::as_i64).unwrap_or(0);
        let rid = p.get("role").and_then(Value::as_i64).unwrap_or(0);
        if let Some(b) = p.get("build")
            && let Some(snip) = extract_build_snippet(dd, b)
        {
            popular.insert((cid, rid), snip);
        }
    }

    let collect_candidates = |min_games: i64, min_wr: f64, max_pr: f64| -> Vec<FunBuildEntry> {
        let mut list = Vec::new();
        for row in &tl_rows {
            let games = row.get("occurrence").and_then(Value::as_i64).unwrap_or(0);
            let wr = row.get("winrate").and_then(Value::as_f64).unwrap_or(0.0);
            let pr = row.get("pickRate").and_then(Value::as_f64).unwrap_or(0.0);
            if games < min_games || wr < min_wr || pr > max_pr {
                continue;
            }
            let rid = row.get("role").and_then(Value::as_i64).unwrap_or(0);
            let row_role = Role::from_api_id(rid);
            if role != Role::All && row_role != role {
                continue;
            }
            let cid = row.get("championId").and_then(Value::as_i64).unwrap_or(0);
            let seed = popular.get(&(cid, rid));
            list.push(FunBuildEntry {
                champion_id: cid,
                champion: dd.champ_name(cid),
                champion_key: dd.champ_key(cid),
                role: row_role,
                winrate: wr,
                pick_rate: pr,
                games,
                keystone: seed.map(|s| s.keystone.clone()).unwrap_or_default(),
                keystone_icon: seed.map(|s| s.keystone_icon.clone()).unwrap_or_default(),
                first_item: seed.map(|s| s.first_item.clone()).unwrap_or_default(),
                first_item_id: seed.map(|s| s.first_item_id).unwrap_or(0),
                second_item: seed.map(|s| s.second_item.clone()).unwrap_or_default(),
                second_item_id: seed.map(|s| s.second_item_id).unwrap_or(0),
                build_winrate: seed.and_then(|s| s.build_winrate),
            });
        }
        list.sort_by(|a, b| b.winrate.total_cmp(&a.winrate));
        list
    };

    let mut candidates = collect_candidates(3000, 51.0, 2.5);
    if candidates.len() < 12 {
        candidates = collect_candidates(1200, 50.0, 3.0);
    }
    // Prioritize higher-sample off-meta picks (>= 10k games) so GetRecommendedBuilds returns real builds,
    // while keeping winrate ordering within each tier.
    candidates.sort_by(|a, b| {
        let a_solid = a.games >= 10_000 || a.first_item_id > 0;
        let b_solid = b.games >= 10_000 || b.first_item_id > 0;
        b_solid
            .cmp(&a_solid)
            .then_with(|| b.winrate.total_cmp(&a.winrate))
    });
    candidates.truncate(14);

    // Enrich candidates in parallel via GetRecommendedBuilds (with All Ranks fallback)
    let enriched: Vec<Option<EnrichedSnippet>> = std::thread::scope(|s| {
        let handles: Vec<_> = candidates
            .iter()
            .map(|entry| {
                let cid = entry.champion_id;
                let rid = entry.role.api_id();
                let client_ref = &client;
                let auth_ref = &auth;
                s.spawn(move || {
                    let try_tiers = |tiers: Vec<i64>| -> Option<EnrichedSnippet> {
                        let data = query_recommended_builds_raw(
                            client_ref,
                            auth_ref,
                            dd,
                            cid,
                            rid,
                            tiers,
                            None,
                            0,
                        )
                        .ok()?;
                        let arr = data.get("builds").and_then(Value::as_array)?;
                        let first_build = arr.first()?;
                        extract_build_snippet(dd, first_build)
                    };
                    if let Some(snip) = try_tiers(rank.tiers()) {
                        return Some(snip);
                    }
                    if rank != RankBracket::All {
                        return try_tiers(RankBracket::All.tiers());
                    }
                    None
                })
            })
            .collect();

        handles
            .into_iter()
            .map(|h| h.join().ok().flatten())
            .collect()
    });

    for (entry, maybe_snip) in candidates.iter_mut().zip(enriched) {
        if let Some(snip) = maybe_snip {
            if !snip.keystone.is_empty() {
                entry.keystone = snip.keystone;
                entry.keystone_icon = snip.keystone_icon;
            }
            if snip.first_item_id > 0 {
                entry.first_item = snip.first_item;
                entry.first_item_id = snip.first_item_id;
            }
            if snip.second_item_id > 0 {
                entry.second_item = snip.second_item;
                entry.second_item_id = snip.second_item_id;
            }
            entry.build_winrate = snip.build_winrate;
        }
    }

    // Prefer picks with full real builds (keystone + 1st item) so every Roulette card is immediately playable
    let (mut with_builds, mut without_builds): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .partition(|e| e.first_item_id > 0 && !e.keystone.is_empty());

    with_builds.sort_by(|a, b| b.winrate.total_cmp(&a.winrate));
    if with_builds.len() < 8 {
        without_builds.sort_by(|a, b| b.winrate.total_cmp(&a.winrate));
        for mut e in without_builds {
            if e.keystone.is_empty() {
                e.keystone = "Off-Meta Pick".into();
            }
            if e.first_item.is_empty() {
                e.first_item = "Inspect Build".into();
            }
            with_builds.push(e);
            if with_builds.len() >= 10 {
                break;
            }
        }
    }
    with_builds.truncate(10);

    Ok(with_builds)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_dd() -> DDragonData {
        let mut dd = DDragonData {
            ddragon_version: "16.24.1".into(),
            patch_major: 16,
            patch_minor: 24,
            patch_label: "16.24".into(),
            ..Default::default()
        };

        let raw_champs = [
            (31, "Chogath", "Cho'Gath", "the Terror of the Void", &["Tank", "Mage"][..]),
            (96, "KogMaw", "Kog'Maw", "the Mouth of the Abyss", &["Marksman", "Mage"]),
            (59, "JarvanIV", "Jarvan IV", "the Exemplar of Demacia", &["Fighter", "Tank"]),
            (21, "MissFortune", "Miss Fortune", "the Bounty Hunter", &["Marksman", "Mage"]),
            (223, "TahmKench", "Tahm Kench", "the River King", &["Tank", "Support"]),
            (4, "TwistedFate", "Twisted Fate", "the Card Master", &["Mage", "Marksman"]),
            (161, "Velkoz", "Vel'Koz", "the Eye of the Void", &["Mage", "Support"]),
            (19, "Warwick", "Warwick", "the Uncaged Wrath of Zaun", &["Fighter", "Tank"]),
            (41, "Gangplank", "Gangplank", "the Saltwater Scourge", &["Fighter"]),
            (11, "MasterYi", "Master Yi", "the Wuju Bladesman", &["Assassin", "Fighter"]),
            (7, "Leblanc", "LeBlanc", "the Deceiver", &["Assassin", "Mage"]),
            (55, "Katarina", "Katarina", "the Sinister Blade", &["Assassin", "Mage"]),
            (36, "DrMundo", "Dr. Mundo", "the Madman of Zaun", &["Tank", "Fighter"]),
            (136, "AurelionSol", "Aurelion Sol", "the Star Forger", &["Mage"]),
            (5, "XinZhao", "Xin Zhao", "the Seneschal of Demacia", &["Fighter", "Tank"]),
            (26, "Zilean", "Zilean", "the Chronokeeper", &["Support", "Mage"]),
            (145, "Kaisa", "Kai'Sa", "Daughter of the Void", &["Marksman", "Mage"]),
            (897, "KSante", "K'Sante", "the Pride of Nazumah", &["Tank", "Fighter"]),
            (121, "Khazix", "Kha'Zix", "the Voidreaver", &["Assassin"]),
            (421, "RekSai", "Rek'Sai", "the Void Burrower", &["Fighter", "Tank"]),
            (200, "Belveth", "Bel'Veth", "the Empress of the Void", &["Fighter"]),
            (120, "Hecarim", "Hecarim", "the Shadow of War", &["Fighter"]),
            (74, "Heimerdinger", "Heimerdinger", "the Revered Inventor", &["Mage", "Support"]),
            (54, "Malphite", "Malphite", "Shard of the Monolith", &["Tank", "Mage"]),
            (82, "Mordekaiser", "Mordekaiser", "the Iron Revenant", &["Fighter", "Mage"]),
            (111, "Nautilus", "Nautilus", "the Titan of the Depths", &["Tank", "Support"]),
            (56, "Nocturne", "Nocturne", "the Eternal Nightmare", &["Fighter", "Assassin"]),
            (80, "Pantheon", "Pantheon", "the Unbreakable Spear", &["Fighter", "Assassin"]),
            (58, "Renekton", "Renekton", "the Butcher of the Sands", &["Fighter", "Tank"]),
            (113, "Sejuani", "Sejuani", "Fury of the North", &["Tank"]),
            (102, "Shyvana", "Shyvana", "the Half-Dragon", &["Fighter", "Mage"]),
            (18, "Tristana", "Tristana", "the Yordle Gunner", &["Marksman", "Assassin"]),
            (23, "Tryndamere", "Tryndamere", "the Barbarian King", &["Fighter", "Assassin"]),
            (8, "Vladimir", "Vladimir", "the Crimson Reaper", &["Mage", "Fighter"]),
            (106, "Volibear", "Volibear", "the Relentless Storm", &["Fighter", "Tank"]),
            (62, "MonkeyKing", "Wukong", "the Monkey King", &["Fighter", "Tank"]),
        ];

        for (id, key, name, title, tags) in raw_champs {
            dd.champs_by_id.insert(id, name.to_string());
            dd.champs_by_norm.insert(normalize_name(name), id);
            dd.champs_by_norm.insert(normalize_name(key), id);
            dd.champ_key_by_id.insert(id, key.to_string());
            dd.champ_title_by_id.insert(id, title.to_string());
            dd.champions.push(ChampMeta {
                id,
                key: key.to_string(),
                name: name.to_string(),
                title: title.to_string(),
                tags: tags.iter().map(|s| s.to_string()).collect(),
            });
        }
        dd.champions
            .sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
        apply_champion_aliases(&mut dd.champs_by_norm);
        dd
    }

    #[test]
    fn test_normalize_name() {
        assert_eq!(normalize_name("Kog'Maw"), "kogmaw");
        assert_eq!(normalize_name("Dr. Mundo"), "drmundo");
        assert_eq!(normalize_name("K'Sante"), "ksante");
        assert_eq!(normalize_name("Nunu & Willump"), "nunuwillump");
        assert_eq!(normalize_name("  Aurelion Sol! "), "aurelionsol");
    }

    #[test]
    fn test_champion_aliases_and_resolution() {
        let dd = sample_dd();
        let expected = [
            ("cho", "Cho'Gath"),
            ("kog", "Kog'Maw"),
            ("j4", "Jarvan IV"),
            ("mf", "Miss Fortune"),
            ("tk", "Tahm Kench"),
            ("tahm", "Tahm Kench"),
            ("tf", "Twisted Fate"),
            ("vel", "Vel'Koz"),
            ("ww", "Warwick"),
            ("gp", "Gangplank"),
            ("yi", "Master Yi"),
            ("lb", "LeBlanc"),
            ("kat", "Katarina"),
            ("mundo", "Dr. Mundo"),
            ("asol", "Aurelion Sol"),
            ("xin", "Xin Zhao"),
            ("zil", "Zilean"),
            ("kaisa", "Kai'Sa"),
            ("ksante", "K'Sante"),
            ("khazix", "Kha'Zix"),
            ("reksai", "Rek'Sai"),
            ("belveth", "Bel'Veth"),
            ("heca", "Hecarim"),
            ("heimer", "Heimerdinger"),
            ("malph", "Malphite"),
            ("morde", "Mordekaiser"),
            ("naut", "Nautilus"),
            ("noc", "Nocturne"),
            ("panth", "Pantheon"),
            ("ren", "Renekton"),
            ("sej", "Sejuani"),
            ("shyv", "Shyvana"),
            ("trist", "Tristana"),
            ("trynd", "Tryndamere"),
            ("vlad", "Vladimir"),
            ("voli", "Volibear"),
            ("wu", "Wukong"),
            ("MonkeyKing", "Wukong"),
            ("aurel", "Aurelion Sol"),
        ];

        for (query, want_name) in expected {
            let resolved = dd.resolve_champion(query);
            assert!(
                resolved.is_some(),
                "Expected query '{query}' to resolve to '{want_name}'"
            );
            assert_eq!(resolved.unwrap().1, want_name, "Mismatch for '{query}'");
        }
        assert!(dd.resolve_champion("").is_none());
        assert!(dd.resolve_champion("   ").is_none());
    }

    #[test]
    fn test_search_champions_with_tags_and_aliases() {
        let dd = sample_dd();
        let res = dd.search_champions("j4", None);
        assert_eq!(res.first().map(|c| c.name.as_str()), Some("Jarvan IV"));

        let marksmen = dd.search_champions("", Some("Marksman"));
        assert!(marksmen.iter().any(|c| c.name == "Kog'Maw"));
        assert!(!marksmen.iter().any(|c| c.name == "Warwick"));

        let void_champs = dd.search_champions("void", None);
        assert!(void_champs.iter().any(|c| c.name == "Cho'Gath"));
        assert!(void_champs.iter().any(|c| c.name == "Vel'Koz"));
    }

    #[test]
    fn test_tier_and_shard_labels() {
        assert_eq!(tier_label(0), "S+");
        assert_eq!(tier_label(1), "S");
        assert_eq!(tier_label(2), "A");
        assert_eq!(tier_label(3), "B");
        assert_eq!(tier_label(4), "C");
        assert_eq!(tier_label(5), "D");
        assert_eq!(tier_label(99), "D");

        assert_eq!(shard_name(5001), Some("Health Scaling"));
        assert_eq!(shard_name(5005), Some("Attack Speed"));
        assert_eq!(shard_name(5008), Some("Adaptive Force"));
        assert_eq!(shard_name(5013), Some("Tenacity & Slow Resist"));
        assert_eq!(shard_name(9999), None);

        assert!(shard_icon(5008).unwrap().contains("AdaptiveForce"));
        assert!(shard_icon(9999).is_none());
    }

    #[test]
    fn test_role_conversions() {
        assert_eq!(Role::from_lcu_position("TOP"), Some(Role::Top));
        assert_eq!(Role::from_lcu_position("jungle"), Some(Role::Jungle));
        assert_eq!(Role::from_lcu_position("MIDDLE"), Some(Role::Mid));
        assert_eq!(Role::from_lcu_position("bottom"), Some(Role::Bot));
        assert_eq!(Role::from_lcu_position("UTILITY"), Some(Role::Support));
        assert_eq!(Role::from_lcu_position(""), None);

        for r in Role::ALL_PLAYABLE {
            assert_eq!(Role::from_api_id(r.api_id()), r);
        }
    }

    #[test]
    fn test_parse_dotenv_str() {
        let raw = r#"
            # Comment line
            COACHLESS_COOKIE="session=abc=123; theme=dark"
            export COACHLESS_AUTH_HEADER='Bearer tok_xyz'
            EMPTY_VAL=
            NO_EQUALS_LINE
        "#;
        let map = parse_dotenv_str(raw);
        assert_eq!(
            map.get("COACHLESS_COOKIE").map(String::as_str),
            Some("session=abc=123; theme=dark")
        );
        assert_eq!(
            map.get("COACHLESS_AUTH_HEADER").map(String::as_str),
            Some("Bearer tok_xyz")
        );
        assert!(!map.contains_key("EMPTY_VAL"));
    }
}
