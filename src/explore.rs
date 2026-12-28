//! Item, rune, spell and ability statistics from Coachless.
//!
//! Every query here is a plain value that says exactly which numbers it asks for, so an answer can
//! be cached under it. A query never carries a filter its endpoint ignores: [`ItemQuery::new`]
//! drops the ones that don't apply, and [`UsersQuery`] has no room for the ones that never do.

use std::cmp::Reverse;
use std::thread;
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::account::Account;
use crate::api::{self, API, ApiError, OFFLINE, array, float, int, post, string};
use crate::coachless::{DDragonData, PatchScope, RankBracket, Role};

/// Coachless's ID for every role together.
const EVERY_ROLE: i64 = 5;
/// Fewer games than this and a number says more about luck than about the choice.
pub const MIN_GAMES: i64 = 200;
/// Choices with fewer games than this are listed after the ones people really make.
pub const COMMON_GAMES: i64 = 1000;
/// A gain or loss smaller than this is noise.
const NOTICEABLE: f64 = 0.1;
/// Splitting one item over every champion takes Coachless anywhere from a moment to a minute.
const PATIENCE: Duration = Duration::from_secs(40);
const BUSY: &str = "Coachless is still working this out. Try again in a minute.";

/// Whose games to count.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Base {
    /// `None` for every champion.
    pub champion: Option<i64>,
    /// Lane opponent. Needs Pro.
    pub vs: Option<i64>,
    pub role: Role,
    pub rank: RankBracket,
    pub scope: PatchScope,
}

impl Base {
    fn filters(&self, dd: &DDragonData) -> Result<Value, ApiError> {
        let mut f = api::filters(dd, self.champion, self.role, self.rank, self.scope, self.vs)
            .map_err(ApiError::Other)?;
        if self.role == Role::All {
            f["role"] = json!(EVERY_ROLE);
        }
        if self.champion.is_none() {
            f["championIds"] = Value::Null;
        }
        Ok(f)
    }
}

// ---------------------------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Category {
    #[default]
    Legendary,
    Boots,
    Starter,
    Support,
    Components,
    /// The first component bought after the starting items. Only offered as an "after" choice.
    FirstBack,
}

impl Category {
    pub const LISTED: [Category; 5] = [
        Category::Legendary,
        Category::Boots,
        Category::Starter,
        Category::Components,
        Category::Support,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Legendary => "Legendary",
            Category::Boots => "Boots",
            Category::Starter => "Starting",
            Category::Support => "Support quest",
            Category::Components => "Components",
            Category::FirstBack => "First back",
        }
    }

    fn api_type(self) -> i64 {
        match self {
            Category::Legendary => 1,
            Category::Boots => 2,
            Category::Support => 3,
            Category::Components | Category::FirstBack => 4,
            Category::Starter => 6,
        }
    }

    /// Whether the order it was bought in means anything.
    pub fn has_positions(self) -> bool {
        matches!(self, Category::Legendary | Category::Boots | Category::Components)
    }

    pub fn offered(self, role: Role) -> bool {
        self != Category::Support || matches!(role, Role::All | Role::Support)
    }
}

/// When an item was bought, counted in finished items.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Position {
    #[default]
    Any,
    First,
    Second,
    Third,
    Late,
}

impl Position {
    pub const ALL: [Position; 5] =
        [Position::Any, Position::First, Position::Second, Position::Third, Position::Late];

    pub fn label(self) -> &'static str {
        match self {
            Position::Any => "Any time",
            Position::First => "1st",
            Position::Second => "2nd",
            Position::Third => "3rd",
            Position::Late => "4th+",
        }
    }

    fn slots(self) -> Value {
        match self {
            Position::Any => Value::Null,
            Position::First => json!([1]),
            Position::Second => json!([2]),
            Position::Third => json!([3]),
            Position::Late => json!([4, 5, 6]),
        }
    }
}

/// Something chosen before the item in question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Earlier {
    Keystone,
    Starter,
    FirstBack,
    First,
    Second,
}

impl Earlier {
    pub const ALL: [Earlier; 5] =
        [Earlier::Keystone, Earlier::Starter, Earlier::FirstBack, Earlier::First, Earlier::Second];

    pub fn label(self) -> &'static str {
        match self {
            Earlier::Keystone => "Keystone",
            Earlier::Starter => "Starting item",
            Earlier::FirstBack => "First back",
            Earlier::First => "1st item",
            Earlier::Second => "2nd item",
        }
    }

    /// Whether it is really earlier than this category and position, and the endpoint honours it.
    pub fn applies(self, category: Category, position: Position) -> bool {
        let built = category.has_positions();
        match self {
            Earlier::Keystone => category != Category::FirstBack,
            Earlier::Starter | Earlier::FirstBack => built,
            Earlier::First => built && position != Position::First,
            Earlier::Second => built && !matches!(position, Position::First | Position::Second),
        }
    }
}

/// The choices already made, by [`Earlier`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct After([Option<i64>; 5]);

impl After {
    pub fn get(&self, what: Earlier) -> Option<i64> {
        self.0[what as usize]
    }

    pub fn set(&mut self, what: Earlier, id: Option<i64>) {
        self.0[what as usize] = id;
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(Option::is_none)
    }
}

/// One item table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemQuery {
    pub base: Base,
    pub category: Category,
    pub position: Position,
    pub after: After,
}

impl ItemQuery {
    /// Drops what doesn't apply, so two ways of asking for the same table are equal.
    pub fn new(base: Base, category: Category, position: Position, after: After) -> Self {
        let category = if category.offered(base.role) { category } else { Category::Legendary };
        let position = if category.has_positions() { position } else { Position::Any };
        let mut kept = After::default();
        if base.champion.is_some() {
            for what in Earlier::ALL {
                if what.applies(category, position) {
                    kept.set(what, after.get(what));
                }
            }
        }
        Self { base, category, position, after: kept }
    }

    /// The items to choose from for an "after" filter. Keystones come from [`fetch_keystones`].
    pub fn options(base: Base, what: Earlier) -> Self {
        let (category, position) = match what {
            Earlier::Keystone | Earlier::First => (Category::Legendary, Position::First),
            Earlier::Second => (Category::Legendary, Position::Second),
            Earlier::Starter => (Category::Starter, Position::Any),
            Earlier::FirstBack => (Category::FirstBack, Position::Any),
        };
        Self::new(base, category, position, After::default())
    }

    fn type_and_slots(&self) -> (i64, Value) {
        // A support's first finished item is their quest item, which has its own type.
        if self.category == Category::Legendary
            && self.position == Position::First
            && self.base.role == Role::Support
        {
            return (Category::Support.api_type(), Value::Null);
        }
        (self.category.api_type(), self.position.slots())
    }

    fn body(&self, dd: &DDragonData) -> Result<Value, ApiError> {
        let (item_type, slots) = self.type_and_slots();
        Ok(json!({
            "commonFilters": self.base.filters(dd)?,
            "itemType": item_type,
            "itemSlots": slots,
            "loadFirstEpicPurchase": self.category == Category::FirstBack,
            "keystone": self.after.get(Earlier::Keystone),
            "starterId": self.after.get(Earlier::Starter),
            "firstPurchaseId": self.after.get(Earlier::FirstBack),
            "firstLegendaryId": self.after.get(Earlier::First),
            "secondLegendaryId": self.after.get(Earlier::Second),
        }))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ItemRow {
    pub id: i64,
    pub wpa: f64,
    pub games: i64,
    /// Coachless stopped counting at `games`.
    pub capped: bool,
    /// Percent of the purchases in its table.
    pub share: f64,
    pub winrate: f64,
    /// Win rate of players in the same position before buying. `wpa` is the difference.
    pub expected: f64,
}

pub fn fetch_items(dd: &DDragonData, q: &ItemQuery, auth: &Account) -> Result<Vec<ItemRow>, ApiError> {
    let mut body = q.body(dd)?;
    body["includeSupportItems"] = json!(false);
    post("ChampionWinprob/GetGlobalItemStatistics", &body, auth).map(|v: Value| parse_items(&v))
}

pub fn parse_items(rows: &Value) -> Vec<ItemRow> {
    array(rows)
        .iter()
        .filter_map(|r| {
            Some(ItemRow {
                id: r["itemId"].as_i64()?,
                wpa: r["wpaOverall"].as_f64()?,
                games: int(&r["occurrence"]),
                capped: r["occurrenceCapped"].as_bool().unwrap_or(false),
                share: float(&r["occurrenceRelative"]),
                winrate: float(&r["winrateObserved"]),
                expected: float(&r["winrateExpected"]),
            })
        })
        .collect()
}

/// WPA in one situation. `None` when it hardly ever happened.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Split {
    pub wpa: Option<f64>,
    pub games: i64,
}

impl Split {
    fn new(delta: &Value, games: i64) -> Self {
        Self { wpa: delta.as_f64().filter(|_| games >= MIN_GAMES), games }
    }
}

/// Three-way comparison of the games an item was bought in.
pub struct Situation {
    pub title: &'static str,
    pub labels: [&'static str; 3],
    /// How a sentence names the first and last.
    ends: [&'static str; 2],
    fields: [(&'static str, &'static str); 3],
}

pub static SITUATIONS: [Situation; 5] = [
    Situation {
        title: "When you are",
        labels: ["Behind", "Even", "Ahead"],
        ends: ["games you're losing", "games you're winning"],
        fields: [
            ("deltaWhenBehind", "behindOccurrence"),
            ("deltaWhenEven", "evenOccurrence"),
            ("deltaWhenAhead", "aheadOccurrence"),
        ],
    },
    Situation {
        title: "Enemy damage",
        labels: ["Physical", "Mixed", "Magic"],
        ends: ["physical damage", "magic damage"],
        fields: [
            ("deltaAgainstPhysicalDamage", "physicalDamageOccurrence"),
            ("deltaAgainstBalancedDamage", "balancedDamageOccurrence"),
            ("deltaAgainstMagicDamage", "magicDamageOccurrence"),
        ],
    },
    Situation {
        title: "Enemy toughness",
        labels: ["Squishy", "Mixed", "Tanky"],
        ends: ["squishy teams", "tanky teams"],
        fields: [
            ("deltaWhenSquishy", "squishyOccurrence"),
            ("deltaWhenBalancedTankiness", "balancedTankinessOccurrence"),
            ("deltaWhenTanky", "tankyOccurrence"),
        ],
    },
    Situation {
        title: "Enemy range",
        labels: ["Short", "Mixed", "Long"],
        ends: ["short range teams", "long range teams"],
        fields: [
            ("deltaWhenLowRange", "lowRangeOccurrence"),
            ("deltaWhenBalancedRange", "balancedRangeOccurrence"),
            ("deltaWhenHighRange", "highRangeOccurrence"),
        ],
    },
    Situation {
        title: "Enemy crowd control",
        labels: ["Little", "Some", "Lots"],
        ends: ["teams with little crowd control", "teams with lots of crowd control"],
        fields: [
            ("deltaWhenLowCC", "lowCCOccurrence"),
            ("deltaWhenNormalCC", "normalCCOccurrence"),
            ("deltaWhenHighCC", "highCCOccurrence"),
        ],
    },
];

pub const RANKS: [&str; 5] = ["Gold", "Plat", "Emerald", "Diamond", "Master+"];
/// Coachless's ID for the first of [`RANKS`].
const GOLD: i64 = 3;

/// When one item is worth buying.
#[derive(Clone, Debug, PartialEq)]
pub struct Splits {
    pub games: i64,
    /// Parallel to [`SITUATIONS`].
    pub situations: [[Split; 3]; 5],
    /// Bought as the first to the sixth item, whatever position was asked for.
    pub positions: [Split; 6],
    /// Parallel to [`RANKS`], whatever rank was asked for.
    pub ranks: [Split; 5],
    /// The parts bought on the way, most common first.
    pub components: Vec<(i64, Split)>,
}

impl Splits {
    /// Answers "should I buy this when behind?".
    pub fn behind(&self) -> String {
        match self.situations[0][0].wpa {
            None => "Too few games to say how it does when behind.".into(),
            Some(v) if v >= NOTICEABLE => format!("Good when behind. It adds {v:.2} points of win rate."),
            Some(v) if v <= -NOTICEABLE => {
                format!("Avoid it when behind. It costs {:.2} points of win rate.", v.abs())
            }
            Some(_) => "When behind, it makes little difference.".into(),
        }
    }

    /// The enemies it does best and worst against, when that really differs.
    pub fn enemies(&self) -> Option<String> {
        const WORTH_SAYING: f64 = 0.3;
        let ends = || {
            SITUATIONS.iter().zip(&self.situations).skip(1).flat_map(|(situation, cells)| {
                [(situation.ends[0], cells[0].wpa), (situation.ends[1], cells[2].wpa)]
                    .into_iter()
                    .filter_map(|(name, wpa)| Some((name, wpa?)))
            })
        };
        let best = ends().max_by(|a, b| a.1.total_cmp(&b.1))?;
        let worst = ends().min_by(|a, b| a.1.total_cmp(&b.1))?;
        (best.1 - worst.1 >= WORTH_SAYING)
            .then(|| format!("Best against {}, worst against {}.", best.0, worst.0))
    }
}

/// [`post`] that waits longer than the client's own limit.
fn post_patiently(path: &str, body: &Value, auth: &Account) -> Result<Value, ApiError> {
    let token = auth.bearer(None).map_err(ApiError::Other)?;
    let http = api::client().map_err(ApiError::Other)?;
    let mut req = http.post(format!("{API}/{path}")).timeout(PATIENCE).json(body);
    if let Some(token) = token {
        req = req.bearer_auth(token);
    }
    match req.send() {
        Ok(r) if r.status().is_success() => r.json().map_err(|_| ApiError::Other(BUSY.into())),
        Ok(r) if r.status() == StatusCode::GATEWAY_TIMEOUT => Err(ApiError::Other(BUSY.into())),
        // Refused tokens and other errors are sorted out in one place.
        Ok(_) => post(path, body, auth),
        Err(e) if e.is_timeout() => Err(ApiError::Other(BUSY.into())),
        Err(_) => Err(ApiError::Other(OFFLINE.into())),
    }
}

pub fn fetch_splits(dd: &DDragonData, q: &ItemQuery, item: i64, auth: &Account) -> Result<Splits, ApiError> {
    let mut body = q.body(dd)?;
    body["itemId"] = json!(item);
    post_patiently("ChampionWinprob/GetItemDetailed", &body, auth).map(|v| parse_splits(&v))
}

pub fn parse_splits(v: &Value) -> Splits {
    let games = int(&v["itemOccurrence"]);
    let counted = |rows: &Value, id: &str, n: i64| {
        array(rows)
            .iter()
            .find(|r| int(&r[id]) == n)
            .map(|r| Split::new(&r["delta"], int(&r["count"])))
            .unwrap_or_default()
    };
    let mut components: Vec<(i64, Split)> = array(&v["componentDeltas"])
        .iter()
        .map(|r| (int(&r["itemId"]), Split::new(&r["delta"], int(&r["count"]))))
        .collect();
    components.sort_by_key(|(_, split)| Reverse(split.games));
    Splits {
        games,
        situations: std::array::from_fn(|i| {
            SITUATIONS[i].fields.map(|(delta, share)| {
                Split::new(&v[delta], (float(&v[share]) / 100.0 * games as f64).round() as i64)
            })
        }),
        positions: [1, 2, 3, 4, 5, 6].map(|n| counted(&v["deltasByItemSlot"], "slot", n)),
        ranks: [0, 1, 2, 3, 4].map(|n| counted(&v["deltasByElo"], "tier", GOLD + n)),
        components,
    }
}

/// Which champions an item suits. The endpoint knows the item and when it was bought, but not
/// what came before it, so "after" filters have no place here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UsersQuery {
    base: Base,
    category: Category,
    position: Position,
    item: i64,
    /// The most common champions instead of the best ones.
    common: bool,
}

impl UsersQuery {
    pub fn new(q: &ItemQuery, item: i64, common: bool) -> Self {
        // Matchups are left out: a list of opponents filtered to one opponent says nothing.
        let base = Base { vs: None, ..q.base };
        Self { base, category: q.category, position: q.position, item, common }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct User {
    pub champion: i64,
    pub wpa: f64,
    pub games: i64,
}

pub struct Users {
    /// Champions who buy it, whichever champion is open.
    pub buyers: Vec<User>,
    /// Enemies it was bought against, by the open champion if there is one.
    pub targets: Vec<User>,
}

pub fn fetch_users(dd: &DDragonData, q: &UsersQuery, auth: &Account) -> Result<Users, ApiError> {
    let list = |base: Base, against: bool| -> Result<Vec<User>, ApiError> {
        let (item_type, slots) =
            ItemQuery::new(base, q.category, q.position, After::default()).type_and_slots();
        let body = json!({
            "commonFilters": base.filters(dd)?,
            "itemId": q.item,
            "itemType": item_type,
            "itemSlots": slots,
            "orderByFrequency": q.common,
            "getAgainst": against,
        });
        post("ChampionWinprob/GetItemUsers", &body, auth).map(|v: Value| parse_users(&v))
    };
    let (buyers, targets) = thread::scope(|s| {
        let buyers = s.spawn(|| list(Base { champion: None, ..q.base }, false));
        let targets = list(q.base, true);
        (join(buyers), targets)
    });
    Ok(Users { buyers: buyers?, targets: targets? })
}

/// Keeps the order Coachless chose: best first, or most common first.
pub fn parse_users(rows: &Value) -> Vec<User> {
    array(rows)
        .iter()
        .filter_map(|r| {
            Some(User {
                champion: r["championId"].as_i64()?,
                wpa: r["wpa"].as_f64()?,
                games: int(&r["occurrence"]),
            })
        })
        .collect()
}

fn join<T>(handle: thread::ScopedJoinHandle<'_, Result<T, ApiError>>) -> Result<T, ApiError> {
    handle
        .join()
        .unwrap_or_else(|_| Err(ApiError::Other("A background request failed.".into())))
}

// ---------------------------------------------------------------------------------------------
// Runes
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct RuneRow {
    pub id: i64,
    pub wpa: f64,
    pub games: i64,
    /// What it did in an average game, such as `"Damage dealt 552"`. Often empty.
    pub effects: String,
}

/// What Coachless measures for runes, by its effect ID.
const EFFECTS: [&str; 39] = [
    "Damage dealt",
    "Damage mitigated",
    "Fully stacked at",
    "Healing",
    "Bonus mana",
    "Mana restored",
    "Damage reduced",
    "Damage blocked",
    "Max health earned",
    "Bonus healing",
    "Bonus shielding",
    "Health restored",
    "Gold granted",
    "Resource restored",
    "Souls harvested",
    "Hail attacks",
    "Attacks used",
    "Mementos collected",
    "Wards sensed",
    "Seconds in combat",
    "Activations",
    "Cooldown refunded",
    "Bonus effect",
    "Bonus adaptive force",
    "Active time %",
    "Bonus armor",
    "Bonus magic resist",
    "Deep wards placed",
    "Extra distance traveled",
    "Biscuits received",
    "Biscuit healing",
    "Seconds hasted",
    "Boots received",
    "Unique stats",
    "Seconds slowed",
    "Hexflashes",
    "Summoner spells swapped",
    "Instant healing",
    "Items received",
];

fn parse_runes(rows: &Value) -> Vec<RuneRow> {
    array(rows)
        .iter()
        .filter_map(|r| {
            let effects: Vec<String> = array(&r["runeEffects"])
                .iter()
                .filter_map(|e| {
                    let label = EFFECTS.get(usize::try_from(e["type"].as_i64()?).ok()?)?;
                    Some(format!("{label} {}", e["value"].as_str().filter(|v| !v.is_empty())?))
                })
                .collect();
            Some(RuneRow {
                id: r["rune"].as_i64()?,
                wpa: r["wpaOverall"].as_f64()?,
                games: int(&r["occurrence"]),
                effects: effects.join(", "),
            })
        })
        .collect()
}

/// Best first, but anything few people choose goes after everything common.
fn common_first<T>(rows: &mut [T], stat: impl Fn(&T) -> (i64, f64)) {
    rows.sort_by(|a, b| {
        let ((a_games, a_wpa), (b_games, b_wpa)) = (stat(a), stat(b));
        (a_games < COMMON_GAMES)
            .cmp(&(b_games < COMMON_GAMES))
            .then(b_wpa.total_cmp(&a_wpa))
    });
}

pub fn fetch_keystones(dd: &DDragonData, base: &Base, auth: &Account) -> Result<Vec<RuneRow>, ApiError> {
    let body = json!({ "commonFilters": base.filters(dd)? });
    post("Rune/GetKeystoneData", &body, auth).map(|v: Value| parse_keystones(&v))
}

pub fn parse_keystones(rows: &Value) -> Vec<RuneRow> {
    let mut rows = parse_runes(rows);
    common_first(&mut rows, |r| (r.games, r.wpa));
    rows
}

/// Everything about a keystone's page except its secondary runes.
pub struct RunePage {
    /// The three rows under the keystone. Rune IDs are unique within a tree.
    pub primary: Vec<RuneRow>,
    /// Offense, flex, defense, over every page with this keystone.
    pub shards: [Vec<RuneRow>; 3],
    /// Secondary trees with the percent of players taking them, most common first.
    pub trees: Vec<(i64, f64)>,
}

pub fn fetch_page(dd: &DDragonData, base: &Base, keystone: i64, auth: &Account) -> Result<RunePage, ApiError> {
    let main = keystone_tree(dd, keystone).ok_or_else(|| ApiError::Other("That keystone isn't in this patch.".into()))?;
    let common = base.filters(dd)?;
    let trees = json!({ "commonFilters": common, "tree": main, "keystone": keystone });
    let shards = json!({ "commonFilters": common, "keystone": keystone });
    let (primary, trees, shards) = thread::scope(|s| {
        let trees = s.spawn(|| post::<Value>("Rune/GetSecondaryTreePlaycount", &trees, auth));
        let shards = s.spawn(|| post::<Value>("Rune/GetShardsForKeystoneAndTree", &shards, auth));
        (fetch_tree(dd, base, keystone, main, auth), join(trees), join(shards))
    });
    Ok(parse_page(primary?, &trees?, &shards?))
}

pub fn parse_page(primary: Vec<RuneRow>, trees: &Value, shards: &Value) -> RunePage {
    let mut trees: Vec<(i64, f64)> =
        array(trees).iter().map(|t| (int(&t["tree"]), float(&t["occurrence"]))).collect();
    trees.sort_by(|a, b| b.1.total_cmp(&a.1));
    RunePage { primary, shards: ["offense", "flex", "defense"].map(|row| parse_runes(&shards[row])), trees }
}

/// The rows under one tree's keystones, for pages with this keystone.
pub fn fetch_tree(
    dd: &DDragonData,
    base: &Base,
    keystone: i64,
    tree: i64,
    auth: &Account,
) -> Result<Vec<RuneRow>, ApiError> {
    let body = json!({
        "commonFilters": base.filters(dd)?,
        "keystone": keystone,
        "mainTree": keystone_tree(dd, keystone),
        "treeToLoad": tree,
    });
    post("Rune/GetRunesForKeystoneAndTree", &body, auth).map(|v: Value| parse_tree(&v))
}

pub fn parse_tree(v: &Value) -> Vec<RuneRow> {
    ["rowOnes", "rowTwos", "rowThrees"].iter().flat_map(|row| parse_runes(&v[*row])).collect()
}

/// The tree a keystone belongs to.
pub fn keystone_tree(dd: &DDragonData, keystone: i64) -> Option<i64> {
    dd.rune_trees
        .iter()
        .find(|t| t.rows.first().is_some_and(|row| row.iter().any(|r| r.id == keystone)))
        .map(|t| t.id)
}

/// The best of one row's options that people really take.
pub fn best_rune(rows: &[&RuneRow]) -> Option<i64> {
    const MIN_SHARE: f64 = 0.05;
    let total: i64 = rows.iter().map(|r| r.games).sum();
    rows.iter()
        .filter(|r| r.games >= COMMON_GAMES && r.games as f64 >= total as f64 * MIN_SHARE)
        .max_by(|a, b| a.wpa.total_cmp(&b.wpa))
        .map(|r| r.id)
}

// ---------------------------------------------------------------------------------------------
// Summoner spells
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct SpellRow {
    pub id: i64,
    pub wpa: f64,
    pub games: i64,
    /// Percent of players taking it, or of those with the first spell when looking for a partner.
    pub share: f64,
    pub winrate: f64,
}

pub fn fetch_spells(
    dd: &DDragonData,
    base: &Base,
    partner_of: Option<i64>,
    auth: &Account,
) -> Result<Vec<SpellRow>, ApiError> {
    let body = json!({ "commonFilters": base.filters(dd)?, "pairedSpell": partner_of });
    post("ChampionWinprob/GetGlobalSummonerSpellStatistics", &body, auth)
        .map(|v: Value| parse_spells(&v, partner_of.is_some()))
}

pub fn parse_spells(rows: &Value, partners: bool) -> Vec<SpellRow> {
    // Everyone takes two, so a spell's share of all spells is half its share of players.
    let players = if partners { 1.0 } else { 2.0 };
    let mut rows: Vec<SpellRow> = array(rows)
        .iter()
        .filter_map(|r| {
            Some(SpellRow {
                id: r["summonerSpell"].as_i64()?,
                wpa: r["wpaOverall"].as_f64()?,
                games: int(&r["occurrence"]),
                share: float(&r["occurrenceRelative"]) * players,
                winrate: float(&r["winrateObserved"]),
            })
        })
        .collect();
    common_first(&mut rows, |r| (r.games, r.wpa));
    rows
}

// ---------------------------------------------------------------------------------------------
// Abilities
// ---------------------------------------------------------------------------------------------

/// Levels that decide which opening is shown.
const OPENING: usize = 5;
/// Share of games (percent) with an evolution before evolutions get their own tables.
const MIN_EVOLVE_SHARE: f64 = 5.0;

/// Top laners level past 18 in current seasons.
pub fn max_level(role: Role) -> usize {
    if role == Role::Top { 20 } else { 18 }
}

/// Abilities are 0 to 3 for Q, W, E and R.
#[derive(Clone, Debug, PartialEq)]
pub struct SkillCell {
    pub ability: u8,
    /// Starting at 1.
    pub level: usize,
    pub split: Split,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OrderRow {
    pub abilities: Vec<u8>,
    pub wpa: f64,
    pub games: i64,
    pub winrate: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Skills {
    pub games: i64,
    pub cells: Vec<SkillCell>,
    /// Which ability is maxed first, second and third.
    pub orders: Vec<OrderRow>,
    /// The ability taken at each of the first levels.
    pub openers: Vec<OrderRow>,
    /// Orders by number of evolutions, for champions who evolve abilities.
    pub evolves: Vec<(i64, Vec<OrderRow>)>,
    /// Coachless's suggested ability for every level.
    pub suggested: Vec<u8>,
}

/// `picks` are abilities the player already settled on, from level 1.
///
/// These endpoints answer only Pro accounts. Their shape comes from the website's own code and
/// hasn't been checked against a real answer.
pub fn fetch_skills(dd: &DDragonData, base: &Base, picks: &[u8], auth: &Account) -> Result<Skills, ApiError> {
    let common = base.filters(dd)?;
    let statistics = |picks: &[u8]| -> Result<Value, ApiError> {
        let taken: Vec<Value> = picks
            .iter()
            .enumerate()
            .map(|(i, ability)| json!({ "level": i + 1, "ability": ability }))
            .collect();
        let body = json!({ "commonFilters": common, "constraints": taken });
        post("ChampionWinprob/GetSkillUpStatistics", &body, auth)
    };
    let suggestion = json!({ "commonFilters": common });
    let (all, openers, suggested) = thread::scope(|s| {
        // Later picks would leave no choice of opening, so openings only follow the first ones.
        let openers = (picks.len() > OPENING).then(|| s.spawn(|| statistics(&picks[..OPENING])));
        let suggested = s.spawn(|| post::<Value>("ChampionWinprob/GetSkillUpSuggestion", &suggestion, auth));
        (statistics(picks), openers.map(join), join(suggested))
    });
    let (all, openers) = (all?, openers.transpose()?);
    // The statistics stand on their own without a suggestion.
    Ok(parse_skills(&all, openers.as_ref().unwrap_or(&all), &suggested.unwrap_or_default()))
}

/// `openers` is the answer openings are read from, usually the same one.
pub fn parse_skills(v: &Value, openers: &Value, suggestion: &Value) -> Skills {
    let evolves = array(&v["evolveCombinations"]);
    let evolved: f64 = evolves.iter().map(|e| float(&e["occurrenceRelative"])).sum();
    Skills {
        games: int(&v["totalOccurrence"]),
        cells: array(&v["cells"])
            .iter()
            .filter_map(|c| {
                Some(SkillCell {
                    ability: ability(&c["ability"])?,
                    level: usize::try_from(c["level"].as_i64()?).ok()?,
                    split: Split::new(&c["wpa"], int(&c["occurrence"])),
                })
            })
            .collect(),
        orders: parse_orders(&v["topCombinations"], false),
        openers: parse_orders(&openers["topOpeners"], true),
        evolves: evolves
            .iter()
            .filter(|_| evolved >= MIN_EVOLVE_SHARE)
            .map(|e| (int(&e["evolveCount"]), parse_orders(&e["combinations"], true)))
            .filter(|(_, orders)| !orders.is_empty())
            .collect(),
        suggested: array(&suggestion["order"]).iter().filter_map(ability).collect(),
    }
}

fn ability(v: &Value) -> Option<u8> {
    v.as_u64().filter(|&a| a < 4).map(|a| a as u8)
}

/// With `points`, an ability appears once for every point put into it in a row.
fn parse_orders(rows: &Value, points: bool) -> Vec<OrderRow> {
    let mut rows: Vec<OrderRow> = array(rows)
        .iter()
        .filter(|r| int(&r["occurrence"]) >= MIN_GAMES)
        .filter_map(|r| {
            let abilities: Vec<u8> = array(&r["segments"])
                .iter()
                .filter_map(|s| Some((ability(&s["ability"])?, usize::try_from(int(&s["points"])).ok()?)))
                .flat_map(|(ability, n)| std::iter::repeat_n(ability, if points { n } else { 1 }))
                .collect();
            let wpa = r["wpa"].as_f64()?;
            (!abilities.is_empty()).then(|| OrderRow {
                abilities,
                wpa,
                games: int(&r["occurrence"]),
                winrate: float(&r["winrate"]),
            })
        })
        .collect();
    common_first(&mut rows, |r| (r.games, r.wpa));
    rows
}

/// Settles on an ability at a level, or takes the last such choice back. Levels skipped on the way
/// follow the suggestion; without one to follow, nothing changes.
pub fn pick_level(picks: &mut Vec<u8>, suggested: &[u8], level: usize, ability: u8) {
    let index = level.saturating_sub(1);
    let undo = picks.get(index) == Some(&ability);
    if index > picks.len() {
        if !suggested.starts_with(picks) || suggested.len() < index {
            return;
        }
        picks.extend_from_slice(&suggested[picks.len()..index]);
    }
    picks.truncate(index);
    if !undo {
        picks.push(ability);
    }
}

/// The highest level [`pick_level`] can act on.
pub fn reachable_level(picks: &[u8], suggested: &[u8]) -> usize {
    let known = if suggested.starts_with(picks) { suggested.len() } else { picks.len() };
    known + 1
}

// ---------------------------------------------------------------------------------------------
// Worth switching
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Item,
    Rune,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub id: i64,
    pub name: String,
    pub wpa: f64,
}

/// A champion whose usual choice loses to another common one.
#[derive(Clone, Debug, PartialEq)]
pub struct Highlight {
    pub champion: i64,
    pub kind: Kind,
    /// What is being chosen, such as `"1st item"`.
    pub slot: String,
    pub popular: Pick,
    pub better: Pick,
}

pub struct Highlights {
    pub rows: Vec<Highlight>,
    /// The role each champion is played in most.
    pub roles: Vec<(i64, Role)>,
}

pub fn fetch_highlights(
    dd: &DDragonData,
    rank: RankBracket,
    scope: PatchScope,
    auth: &Account,
) -> Result<Highlights, ApiError> {
    let (rows, roles) = thread::scope(|s| {
        let roles = s.spawn(|| api::tier_rows(dd, Role::All, rank, scope, auth).map_err(ApiError::Other));
        (api::fetch::<Value>("LandingPage/MetaHighlights", auth), join(roles))
    });
    // Without roles a champion still opens, just not always in its usual one.
    Ok(Highlights { rows: parse_highlights(dd, &rows?), roles: main_roles(&roles.unwrap_or_default()) })
}

pub fn parse_highlights(dd: &DDragonData, rows: &Value) -> Vec<Highlight> {
    let pick = |v: &Value| {
        Some(Pick { id: v["itemId"].as_i64()?, name: string(&v["name"]), wpa: v["wpa"].as_f64()? })
    };
    array(rows)
        .iter()
        .filter_map(|r| {
            Some(Highlight {
                champion: dd.resolve_champion(r["championId"].as_str()?)?.0,
                kind: match r["kind"].as_str()? {
                    "item" => Kind::Item,
                    "rune" => Kind::Rune,
                    _ => return None,
                },
                slot: string(&r["slot"]),
                popular: pick(&r["mostPicked"])?,
                better: pick(&r["bestWpa"])?,
            })
        })
        .filter(|h| h.better.wpa > h.popular.wpa)
        .collect()
}

pub fn main_roles(tier_rows: &[Value]) -> Vec<(i64, Role)> {
    let mut rows: Vec<(i64, i64, Role)> = tier_rows
        .iter()
        .map(|r| (int(&r["championId"]), int(&r["occurrence"]), Role::from_api_id(int(&r["role"]))))
        .collect();
    rows.sort_by_key(|&(champion, games, _)| (champion, Reverse(games)));
    rows.dedup_by_key(|r| r.0);
    rows.into_iter().map(|(champion, _, role)| (champion, role)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes::demo_metadata;

    fn fixture(raw: &str) -> Value {
        serde_json::from_str(raw).unwrap()
    }

    fn base(champion: Option<i64>, role: Role) -> Base {
        Base { champion, vs: None, role, rank: RankBracket::EmeraldPlus, scope: PatchScope::default() }
    }

    fn body(q: &ItemQuery) -> Value {
        q.body(&demo_metadata()).ok().expect("the demo patch exists")
    }

    #[test]
    fn item_queries_send_only_filters_that_apply() {
        let mut after = After::default();
        for (what, id) in Earlier::ALL.into_iter().zip([8008, 1055, 1043, 3124, 3085]) {
            after.set(what, Some(id));
        }
        let kog = base(Some(96), Role::Bot);
        let sent = |category, position| {
            let b = body(&ItemQuery::new(kog, category, position, after));
            ["keystone", "starterId", "firstPurchaseId", "firstLegendaryId", "secondLegendaryId"]
                .map(|k| !b[k].is_null())
        };
        assert_eq!(sent(Category::Legendary, Position::Any), [true; 5]);
        assert_eq!(sent(Category::Legendary, Position::First), [true, true, true, false, false]);
        assert_eq!(sent(Category::Legendary, Position::Second), [true, true, true, true, false]);
        assert_eq!(sent(Category::Starter, Position::Late), [true, false, false, false, false]);

        // Nothing comes "before" an item bought by every champion at once.
        let everyone = ItemQuery::new(base(None, Role::All), Category::Legendary, Position::Any, after);
        assert!(everyone.after.is_empty());
        let b = body(&everyone);
        assert_eq!(b["commonFilters"]["role"], EVERY_ROLE);
        assert!(b["commonFilters"]["championIds"].is_null());
    }

    #[test]
    fn a_supports_first_item_is_the_quest_item() {
        let q = |role, category| ItemQuery::new(base(Some(412), role), category, Position::First, After::default());
        let first = body(&q(Role::Support, Category::Legendary));
        assert_eq!((&first["itemType"], &first["itemSlots"]), (&json!(3), &Value::Null));
        let mid = body(&q(Role::Mid, Category::Support));
        assert_eq!((&mid["itemType"], &mid["itemSlots"]), (&json!(1), &json!([1])));
    }

    #[test]
    fn splits_turn_shares_into_games_and_hide_thin_ones() {
        let v = &fixture(include_str!("fixtures/explore_items.json"))["detail"];
        let splits = parse_splits(v);
        assert_eq!(splits.situations[0][0].wpa, v["deltaWhenBehind"].as_f64());
        let games: i64 = splits.situations[0].iter().map(|s| s.games).sum();
        assert!((games - splits.games).abs() <= splits.games / 1000 + 3);

        let rare = parse_splits(&json!({
            "itemOccurrence": 1000, "deltaWhenBehind": 9.0, "behindOccurrence": 5.0,
            "deltaWhenTanky": 1.2, "tankyOccurrence": 40.0, "deltaWhenSquishy": -0.4, "squishyOccurrence": 40.0,
        }));
        assert_eq!(rare.situations[0][0], Split { wpa: None, games: 50 });
        assert!(rare.behind().starts_with("Too few games"));
        assert_eq!(rare.enemies().as_deref(), Some("Best against tanky teams, worst against squishy teams."));
    }

    #[test]
    fn the_answer_for_behind_follows_the_number() {
        let says = |wpa: f64| {
            parse_splits(&json!({ "itemOccurrence": 9000, "deltaWhenBehind": wpa, "behindOccurrence": 30.0 })).behind()
        };
        assert_eq!(says(0.544), "Good when behind. It adds 0.54 points of win rate.");
        assert_eq!(says(-0.32), "Avoid it when behind. It costs 0.32 points of win rate.");
        assert_eq!(says(-0.05), "When behind, it makes little difference.");
    }

    #[test]
    fn a_lucky_niche_rune_never_leads() {
        let row = |id, wpa, games| RuneRow { id, wpa, games, effects: String::new() };
        let rows = [row(1, 3.6, 279), row(2, 0.1, 40_000), row(3, -0.2, 12_000)];
        assert_eq!(best_rune(&rows.iter().collect::<Vec<_>>()), Some(2));
        let keystones = parse_keystones(&json!([
            { "rune": 1, "wpaOverall": 3.6, "occurrence": 279 },
            { "rune": 2, "wpaOverall": 0.1, "occurrence": 40_000, "runeEffects": [{ "type": 0, "value": "552" }, { "type": 99, "value": "1" }] },
        ]));
        assert_eq!(keystones[0].id, 2);
        assert_eq!(keystones[0].effects, "Damage dealt 552");
    }

    #[test]
    fn nearly_everyone_takes_flash() {
        let v = fixture(include_str!("fixtures/explore_spells.json"));
        let flash = |rows: &[SpellRow]| rows.iter().find(|r| r.id == 4).map(|r| r.share);
        assert!(flash(&parse_spells(&v["single"], false)).is_some_and(|s| (90.0..=100.0).contains(&s)));
        let partners = parse_spells(&v["paired"], true);
        assert!(flash(&partners).is_none());
        assert!((partners.iter().map(|r| r.share).sum::<f64>() - 100.0).abs() < 1.0);
    }

    #[test]
    fn highlights_name_a_better_choice_and_a_role() {
        let dd = demo_metadata();
        let rows = parse_highlights(&dd, &fixture(include_str!("fixtures/explore_highlights.json")));
        assert!(rows.iter().any(|h| h.kind == Kind::Item) && rows.iter().any(|h| h.kind == Kind::Rune));
        assert!(rows.iter().all(|h| h.better.wpa > h.popular.wpa));
        let row = |games, role| json!({ "championId": 59, "occurrence": games, "role": role });
        assert_eq!(main_roles(&[row(10, 0), row(900, 1), row(40, 4)]), [(59, Role::Jungle)]);
    }

    #[test]
    fn skill_orders_read_segments_both_ways() {
        let order = json!([{ "segments": [{ "ability": 0, "points": 2 }, { "ability": 2, "points": 1 }], "wpa": 0.4, "occurrence": 5000, "winrate": 51.0 }]);
        let v = json!({
            "totalOccurrence": 9000,
            "cells": [{ "ability": 3, "level": 6, "wpa": 0.2, "occurrence": 8000 }, { "ability": 1, "level": 6, "wpa": 7.0, "occurrence": 3 }],
            "topCombinations": order, "topOpeners": order,
            "evolveCombinations": [{ "evolveCount": 1, "occurrenceRelative": 2.0, "combinations": order }],
        });
        let skills = parse_skills(&v, &v, &json!({ "order": [0, 1, 2] }));
        assert_eq!(skills.orders[0].abilities, [0, 2]);
        assert_eq!(skills.openers[0].abilities, [0, 0, 2]);
        assert_eq!(skills.cells[1].split.wpa, None);
        assert!(skills.evolves.is_empty());
        assert_eq!(skills.suggested, [0, 1, 2]);
    }

    #[test]
    fn picking_a_level_fills_the_ones_before_it() {
        let suggested = [0, 2, 1, 0];
        let mut picks = Vec::new();
        pick_level(&mut picks, &suggested, 3, 3);
        assert_eq!(picks, [0, 2, 3]);
        // Off the suggested path there is nothing to fill gaps with.
        assert_eq!(reachable_level(&picks, &suggested), 4);
        pick_level(&mut picks, &suggested, 6, 0);
        assert_eq!(picks, [0, 2, 3]);
        // Pressing a choice again takes it back, along with everything after it.
        pick_level(&mut picks, &suggested, 2, 2);
        assert_eq!(picks, [0]);
    }
}
