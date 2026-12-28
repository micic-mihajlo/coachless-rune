//! League domain types: roles, ranks, champions, runes, builds, and the Data Dragon directory
//! that turns Riot IDs into names and icons. Network access lives in [`crate::api`].

use serde::Deserialize;
use std::collections::HashMap;
use std::fmt;
use std::path::Path;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChampMeta {
    pub id: i64,
    pub key: String,
    pub name: String,
    pub title: String,
    pub tags: Vec<String>,
}

/// One patch Coachless has data for.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Patch {
    pub label: String,
    pub major: i64,
    pub patch: i64,
    #[serde(rename = "matchCount", default)]
    pub matches: i64,
}

/// Which patches a query covers: `patches[index]` plus the `extra` patches before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PatchScope {
    pub index: usize,
    pub extra: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuneMeta {
    pub id: i64,
    pub name: String,
    pub icon: String,
}

/// A rune tree as the client lays it out: the keystone row, then three minor rows.
#[derive(Clone, Debug, Default)]
pub struct RuneTree {
    pub id: i64,
    pub name: String,
    pub icon: String,
    pub rows: Vec<Vec<RuneMeta>>,
}

/// The three stat shard rows, in the order the client and Coachless list them.
pub const SHARD_ROWS: [[i64; 3]; 3] = [[5008, 5005, 5007], [5008, 5010, 5001], [5011, 5013, 5001]];

/// Riot's static data plus the patches Coachless covers (newest first).
#[derive(Clone, Debug, Default)]
pub struct DDragonData {
    pub ddragon_version: String,
    pub patches: Vec<Patch>,
    pub champions: Vec<ChampMeta>,
    pub champs_by_id: HashMap<i64, String>,
    pub champs_by_norm: HashMap<String, i64>,
    pub champ_key_by_id: HashMap<i64, String>,
    pub champ_title_by_id: HashMap<i64, String>,
    pub items_by_id: HashMap<i64, String>,
    pub rune_trees: Vec<RuneTree>,
    pub spells_by_id: HashMap<i64, String>,
    pub spell_key_by_id: HashMap<i64, String>,
}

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

    pub fn item_name(&self, id: i64) -> String {
        self.items_by_id
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("Item #{id}"))
    }

    fn rune(&self, id: i64) -> Option<&RuneMeta> {
        self.rune_trees
            .iter()
            .flat_map(|t| &t.rows)
            .flatten()
            .find(|r| r.id == id)
    }

    pub fn rune_name(&self, id: i64) -> String {
        self.rune(id)
            .map(|r| r.name.clone())
            .or_else(|| shard_name(id).map(str::to_string))
            .unwrap_or_else(|| format!("Rune #{id}"))
    }

    pub fn rune_icon(&self, id: i64) -> String {
        self.rune(id)
            .map(|r| r.icon.clone())
            .or_else(|| shard_icon(id).map(str::to_string))
            .unwrap_or_default()
    }

    pub fn tree(&self, id: i64) -> Option<&RuneTree> {
        self.rune_trees.iter().find(|t| t.id == id)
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

    pub fn patch(&self, scope: PatchScope) -> Option<&Patch> {
        self.patches.get(scope.index)
    }

    /// `"16.24"`, or `"16.22 – 16.24"` for a range.
    pub fn patch_label(&self, scope: PatchScope) -> String {
        let Some(newest) = self.patch(scope) else {
            return String::new();
        };
        let oldest = self
            .patches
            .get(scope.index + usize::try_from(scope.extra).unwrap_or(0));
        match oldest {
            Some(o) if scope.extra > 0 => format!("{} – {}", o.label, newest.label),
            _ => newest.label.clone(),
        }
    }
}

/// Coachless Pro credentials. `Debug` never prints the values.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct CoachlessAuth {
    pub cookie: Option<String>,
    pub auth_header: Option<String>,
}

impl CoachlessAuth {
    pub fn is_configured(&self) -> bool {
        self.cookie.is_some() || self.auth_header.is_some()
    }
}

impl fmt::Debug for CoachlessAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoachlessAuth")
            .field("cookie", &self.cookie.as_ref().map(|_| "<redacted>"))
            .field("auth_header", &self.auth_header.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct RoleSummary {
    pub role: Role,
    pub winrate: f64,
    pub games: i64,
}

/// WPA for one rune, item or shard. `wpa` is `None` when the sample is too small to score.
#[derive(Clone, Debug, PartialEq)]
pub struct Stat {
    pub id: i64,
    pub name: String,
    pub wpa: Option<f64>,
    pub games: i64,
}

#[derive(Clone, Debug)]
pub struct SpellDuo {
    pub spell_ids: Vec<i64>,
    pub spells: Vec<String>,
    pub spell_keys: Vec<String>,
    pub wpa: Option<f64>,
    pub games: i64,
}

/// A step on the way to a full build.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    Starter,
    First,
    Boots,
    Second,
    Third,
    Late,
}

impl Slot {
    pub const PATH: [Slot; 6] = [
        Slot::Starter,
        Slot::First,
        Slot::Boots,
        Slot::Second,
        Slot::Third,
        Slot::Late,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Slot::Starter => "Start",
            Slot::First => "1st item",
            Slot::Boots => "Boots",
            Slot::Second => "2nd item",
            Slot::Third => "3rd item",
            Slot::Late => "4th and later",
        }
    }
}

/// The options for one slot, best first.
#[derive(Clone, Debug, PartialEq)]
pub struct SlotItems {
    pub slot: Slot,
    pub items: Vec<Stat>,
}

#[derive(Clone, Debug)]
pub struct RecommendedBuild {
    pub tier: String,
    pub most_popular: bool,
    pub winrate: f64,
    pub games: i64,
    pub keystone_id: i64,
    pub keystone: String,
    pub keystone_icon: String,
    pub first_item_id: i64,
    pub first_item: String,
    pub second_item_id: i64,
    pub second_item: String,
    pub primary_tree: i64,
    pub secondary_tree: i64,
    /// Four primary runes (keystone first), then two secondary.
    pub runes: Vec<i64>,
    /// Offense, flex, defense.
    pub shards: Vec<i64>,
    pub rune_stats: Vec<Stat>,
    pub shard_stats: Vec<Vec<Stat>>,
    /// Consumables bought with the starter item.
    pub consumables: Vec<Stat>,
    /// First back and component purchases.
    pub early: Vec<Stat>,
    pub path: Vec<SlotItems>,
}

impl RecommendedBuild {
    pub fn slot(&self, slot: Slot) -> Option<&SlotItems> {
        self.path.iter().find(|s| s.slot == slot)
    }

    pub fn rune_stat(&self, id: i64) -> Option<&Stat> {
        self.rune_stats.iter().find(|s| s.id == id)
    }
}

/// Data that needs a Coachless Pro session.
#[derive(Clone, Debug, PartialEq)]
pub enum Pro<T> {
    Ready(T),
    /// No session, or the session was refused.
    Locked,
    Failed(String),
}

/// Q, W, E or R at each level, starting at level 1.
pub type SkillOrder = Vec<u8>;

#[derive(Clone, Debug)]
pub struct BuildReport {
    pub champion: String,
    pub champion_key: String,
    pub champion_title: String,
    pub role: Role,
    pub vs: Option<String>,
    pub patch: String,
    pub rank: String,
    pub builds: Vec<RecommendedBuild>,
    pub spell_duos: Vec<SpellDuo>,
    /// Every well-sampled option per slot across all of this champion's builds.
    pub slots: Vec<SlotItems>,
    /// Whether `slots` is limited to the `vs` matchup. `None` without a matchup.
    pub matchup: Option<Pro<()>>,
    pub skills: Pro<SkillOrder>,
    pub available_roles: Vec<RoleSummary>,
    pub note: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TierEntry {
    pub champion: String,
    pub champion_key: String,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_dd() -> DDragonData {
        let mut dd = DDragonData {
            ddragon_version: "16.24.1".into(),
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
