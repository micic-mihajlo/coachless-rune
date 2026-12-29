//! Builds the player keeps on this PC: the build itself and its rune rules, the file they live in,
//! and copying builds over from a Coachless account.
//!
//! Functions that load, save or fetch block on disk or the network, so they run on worker threads.

use std::collections::HashSet;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::account::Account;
use crate::api::{self, ApiError, array, int, string};
use crate::assets::default_cache_dir;
use crate::coachless::{
    BuildReport, DDragonData, PatchScope, RankBracket, RecommendedBuild, Role, RuneTree, SHARD_ROWS, Slot,
};
use crate::lcu::ImportPlan;
use crate::pairings::fetch_lanes;

pub const MAX_ITEMS: usize = 6;
/// Summoner's Rift spells: Flash, Ignite, Teleport, Smite, Ghost, Exhaust, Heal, Barrier, Cleanse.
pub const SPELLS: [i64; 9] = [4, 14, 12, 11, 6, 3, 7, 21, 1];

/// Deleted builds stay recoverable until this many newer ones have been deleted.
const MAX_DELETED: usize = 20;
const VERSION: u64 = 1;
/// A debug build can run beside the installed app, and each keeps the whole library in memory, so
/// sharing one file would make them erase each other's builds.
const FILE: &str = if cfg!(debug_assertions) { "builds.debug.json" } else { "builds.json" };
/// Must match the prefix in `lcu`, which reuses the page starting with it instead of adding one.
const PAGE_PREFIX: &str = "Coachless: ";

// ---------------------------------------------------------------------------------------------
// Rune page
// ---------------------------------------------------------------------------------------------

/// A rune page, possibly unfinished. Its `pick` methods only ever accept a legal rune.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunePage {
    pub primary: Option<i64>,
    pub secondary: Option<i64>,
    /// The keystone, then one rune from each row of the primary tree.
    pub main: [Option<i64>; 4],
    /// Two runes from different rows of the secondary tree, the older choice first.
    pub minor: [Option<i64>; 2],
    /// Offense, flex, defense.
    pub shards: [Option<i64>; 3],
}

fn row_of(trees: &[RuneTree], tree: Option<i64>, rune: i64) -> Option<usize> {
    trees
        .iter()
        .find(|t| Some(t.id) == tree)?
        .rows
        .iter()
        .position(|row| row.iter().any(|r| r.id == rune))
}

impl RunePage {
    /// Reads a page from bare rune IDs, leaving out whatever breaks the rules.
    pub fn from_ids(trees: &[RuneTree], main: &[i64], minor: &[i64], shards: &[i64]) -> Self {
        let tree_of = |runes: &[i64]| {
            runes
                .iter()
                .find_map(|&id| trees.iter().find(|t| t.rows.iter().flatten().any(|r| r.id == id)))
                .map(|t| t.id)
        };
        let primary = tree_of(main);
        let mut page = Self {
            primary,
            secondary: tree_of(minor).filter(|&id| Some(id) != primary),
            ..Default::default()
        };
        for &id in main {
            page.pick_main(trees, id);
        }
        for &id in minor {
            page.pick_minor(trees, id);
        }
        for (row, &id) in shards.iter().enumerate() {
            page.pick_shard(row, id);
        }
        page
    }

    /// Changes the primary tree. Choosing the current secondary tree swaps the two.
    pub fn set_primary(&mut self, tree: i64) {
        if self.primary == Some(tree) {
            return;
        }
        if self.secondary == Some(tree) {
            self.secondary = self.primary;
            self.minor = Default::default();
        }
        self.primary = Some(tree);
        self.main = Default::default();
    }

    pub fn set_secondary(&mut self, tree: i64) {
        if self.primary != Some(tree) && self.secondary != Some(tree) {
            self.secondary = Some(tree);
            self.minor = Default::default();
        }
    }

    /// Picks a keystone or primary rune, replacing the one in its row.
    pub fn pick_main(&mut self, trees: &[RuneTree], rune: i64) {
        if let Some(slot) = row_of(trees, self.primary, rune).and_then(|row| self.main.get_mut(row)) {
            *slot = Some(rune);
        }
    }

    /// Picks a secondary rune. It replaces the one in its row, or else the older of the two.
    pub fn pick_minor(&mut self, trees: &[RuneTree], rune: i64) {
        // The first row holds keystones, which only the primary tree gives.
        let Some(row) = row_of(trees, self.secondary, rune).filter(|&row| row > 0) else {
            return;
        };
        if self.minor.contains(&Some(rune)) {
            return;
        }
        let other_row = |id: &i64| row_of(trees, self.secondary, *id) != Some(row);
        let newest_kept = self.minor.into_iter().flatten().filter(other_row).next_back();
        self.minor = match newest_kept {
            Some(kept) => [Some(kept), Some(rune)],
            None => [Some(rune), None],
        };
    }

    pub fn pick_shard(&mut self, row: usize, shard: i64) {
        if SHARD_ROWS.get(row).is_some_and(|options| options.contains(&shard)) {
            self.shards[row] = Some(shard);
        }
    }

    /// How many of the nine choices are still open.
    pub fn remaining(&self) -> usize {
        self.main.iter().chain(&self.minor).chain(&self.shards).filter(|r| r.is_none()).count()
    }

    /// Six runes, then the three shards, once the page is finished.
    fn perks(&self) -> Option<Vec<i64>> {
        self.main.iter().chain(&self.minor).chain(&self.shards).copied().collect()
    }
}

// ---------------------------------------------------------------------------------------------
// Builds
// ---------------------------------------------------------------------------------------------

/// Name and key are stored too, so the list still reads properly without a connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Champ {
    pub id: i64,
    pub name: String,
    pub key: String,
}

impl Champ {
    fn from_id(dd: &DDragonData, id: i64) -> Self {
        Self { id, name: dd.champ_name(id), key: dd.champ_key(id) }
    }
}

/// Where an item goes in a build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Starter,
    /// The component or boots bought on the first trip back to base.
    FirstBuy,
    Boots,
    /// A finished item, counted from zero in the order it is bought.
    Item(usize),
}

impl Place {
    /// Every place, in the order a build is bought.
    pub const ORDER: [Place; 9] = [
        Place::Starter,
        Place::FirstBuy,
        Place::Item(0),
        Place::Boots,
        Place::Item(1),
        Place::Item(2),
        Place::Item(3),
        Place::Item(4),
        Place::Item(5),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Place::Starter => "Start",
            Place::FirstBuy => "First buy",
            Place::Boots => "Boots",
            Place::Item(i) => ["1st item", "2nd item", "3rd item", "4th", "5th", "6th"][i.min(MAX_ITEMS - 1)],
        }
    }

    /// The Coachless slot with statistics for this place.
    pub fn slot(self) -> Option<Slot> {
        match self {
            Place::Starter => Some(Slot::Starter),
            Place::FirstBuy => None,
            Place::Boots => Some(Slot::Boots),
            Place::Item(0) => Some(Slot::First),
            Place::Item(1) => Some(Slot::Second),
            Place::Item(2) => Some(Slot::Third),
            Place::Item(_) => Some(Slot::Late),
        }
    }
}

mod role_id {
    use super::Role;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(role: &Role, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_i64(role.api_id())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Role, D::Error> {
        i64::deserialize(d).map(Role::from_api_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedBuild {
    /// Zero until the build joins the library.
    #[serde(default)]
    pub id: u64,
    pub champion: Champ,
    #[serde(with = "role_id")]
    pub role: Role,
    #[serde(default)]
    pub matchup: Option<Champ>,
    /// Empty when the player hasn't named it.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub runes: RunePage,
    #[serde(default)]
    pub spells: [Option<i64>; 2],
    #[serde(default)]
    pub starter: Option<i64>,
    #[serde(default)]
    pub first_buy: Option<i64>,
    #[serde(default)]
    pub boots: Option<i64>,
    #[serde(default)]
    pub items: Vec<i64>,
    /// The build's ID on coachless.gg, for one copied from there.
    #[serde(default)]
    pub account_id: Option<i64>,
    /// When it was deleted, in Unix seconds.
    #[serde(default)]
    pub deleted: Option<u64>,
}

impl SavedBuild {
    pub fn new(champion: Champ, role: Role) -> Self {
        Self {
            id: 0,
            champion,
            role,
            matchup: None,
            name: String::new(),
            note: String::new(),
            runes: RunePage::default(),
            spells: [None; 2],
            starter: None,
            first_buy: None,
            boots: None,
            items: Vec::new(),
            account_id: None,
            deleted: None,
        }
    }

    /// The recommended build on screen, with the leading option in every slot.
    pub fn from_report(dd: &DDragonData, report: &BuildReport, b: &RecommendedBuild) -> Self {
        let champ = |name: &str| dd.resolve_champion(name).map(|(id, _)| Champ::from_id(dd, id));
        let champion = champ(&report.champion).unwrap_or_else(|| Champ {
            id: 0,
            name: report.champion.clone(),
            key: report.champion_key.clone(),
        });
        let options = |slot| b.slot(slot).into_iter().flat_map(|s| s.items.iter().map(|i| i.id));
        let (main, minor) = b.runes.split_at(b.runes.len().min(4));

        let mut build = Self::new(champion, report.role);
        build.matchup = report.vs.as_deref().and_then(champ);
        build.runes = RunePage::from_ids(&dd.rune_trees, main, minor, &b.shards);
        if let Some(duo) = report.spell_duos.first() {
            for &id in duo.spell_ids.iter().take(2) {
                build.toggle_spell(id);
            }
        }
        build.starter = options(Slot::Starter).next();
        build.boots = options(Slot::Boots).next();
        let path = [b.first_item_id, b.second_item_id]
            .into_iter()
            .chain(options(Slot::Third).take(1))
            .chain(options(Slot::Late));
        for id in path.filter(|&id| id > 0) {
            build.put(Place::Item(build.items.len()), id);
        }
        build
    }

    pub fn at(&self, place: Place) -> Option<i64> {
        match place {
            Place::Starter => self.starter,
            Place::FirstBuy => self.first_buy,
            Place::Boots => self.boots,
            Place::Item(i) => self.items.get(i).copied(),
        }
    }

    pub fn uses(&self, item: i64) -> bool {
        Place::ORDER.iter().any(|&place| self.at(place) == Some(item))
    }

    /// Puts an item in a place, replacing what was there. Refuses one the build already has.
    pub fn put(&mut self, place: Place, item: i64) -> bool {
        if self.uses(item) {
            return false;
        }
        match place {
            Place::Starter => self.starter = Some(item),
            Place::FirstBuy => self.first_buy = Some(item),
            Place::Boots => self.boots = Some(item),
            Place::Item(i) if i < self.items.len() => self.items[i] = item,
            Place::Item(_) if self.items.len() < MAX_ITEMS => self.items.push(item),
            Place::Item(_) => return false,
        }
        true
    }

    pub fn clear(&mut self, place: Place) {
        match place {
            Place::Starter => self.starter = None,
            Place::FirstBuy => self.first_buy = None,
            Place::Boots => self.boots = None,
            Place::Item(i) if i < self.items.len() => {
                self.items.remove(i);
            }
            Place::Item(_) => {}
        }
    }

    /// Moves an item to another position, keeping the rest in order. False when nothing moved.
    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        if from >= self.items.len() || from == to {
            return false;
        }
        let item = self.items.remove(from);
        self.items.insert(to.min(self.items.len()), item);
        true
    }

    /// Adds a spell, or takes it out if it is already picked. A third one replaces the second.
    pub fn toggle_spell(&mut self, id: i64) {
        if let Some(slot) = self.spells.iter_mut().find(|s| **s == Some(id)) {
            *slot = None;
        } else if self.spells[0].is_none() {
            self.spells[0] = Some(id);
        } else {
            self.spells[1] = Some(id);
        }
    }

    /// Whether both describe the same build, whatever they are called.
    pub fn same_as(&self, other: &Self) -> bool {
        let runes = |b: &Self| {
            let mut page = b.runes;
            page.minor.sort_unstable();
            page
        };
        let spells = |b: &Self| {
            let mut pair = b.spells;
            pair.sort_unstable();
            pair
        };
        let vs = |b: &Self| b.matchup.as_ref().map(|m| m.id);
        self.champion.id == other.champion.id
            && self.role == other.role
            && vs(self) == vs(other)
            && runes(self) == runes(other)
            && spells(self) == spells(other)
            && Place::ORDER.iter().all(|&place| self.at(place) == other.at(place))
    }

    /// `None` until the rune page is finished.
    pub fn import_plan(&self, keystone: &str) -> Option<ImportPlan> {
        Some(ImportPlan {
            title: format!("{PAGE_PREFIX}{}, {keystone}", self.champion.name),
            primary_tree: self.runes.primary?,
            secondary_tree: self.runes.secondary?,
            perks: self.runes.perks()?,
            spells: self.spells[0].zip(self.spells[1]).map(|(a, b)| [a, b]),
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Library
// ---------------------------------------------------------------------------------------------

/// Everything in the file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Library {
    #[serde(default)]
    version: u64,
    /// Newest first. Deleted builds keep their place, so undo puts them back where they were.
    pub builds: Vec<SavedBuild>,
    /// Edits in progress, so a crash or a closed window doesn't lose them.
    #[serde(default)]
    pub draft: Option<SavedBuild>,
}

impl Library {
    pub fn live(&self) -> impl Iterator<Item = &SavedBuild> {
        self.builds.iter().filter(|b| b.deleted.is_none())
    }

    pub fn get(&self, id: u64) -> Option<&SavedBuild> {
        self.live().find(|b| b.id == id)
    }

    fn next_id(&self) -> u64 {
        self.builds.iter().map(|b| b.id).max().unwrap_or(0) + 1
    }

    /// Whether the list already has this build. One with a new name or note is different, because
    /// those are the player's own words.
    fn has(&self, build: &SavedBuild) -> bool {
        let says_nothing_new = |new: &str, old: &str| new.is_empty() || new == old;
        self.live().any(|b| {
            b.same_as(build)
                && says_nothing_new(&build.name, &b.name)
                && says_nothing_new(&build.note, &b.note)
        })
    }

    /// Adds a build at the top. False when it is already there.
    pub fn add(&mut self, mut build: SavedBuild) -> bool {
        if self.has(&build) {
            return false;
        }
        build.id = self.next_id();
        build.deleted = None;
        self.builds.insert(0, build);
        true
    }

    /// Replaces a build with its edited version.
    pub fn update(&mut self, build: SavedBuild) {
        match self.builds.iter_mut().find(|b| b.id == build.id) {
            Some(old) => *old = build,
            None => {
                self.add(build);
            }
        }
    }

    /// Copies a build in right after the original.
    pub fn duplicate(&mut self, id: u64, name: String) {
        let Some(at) = self.builds.iter().position(|b| b.id == id) else {
            return;
        };
        let copy = SavedBuild { id: self.next_id(), name, account_id: None, ..self.builds[at].clone() };
        self.builds.insert(at + 1, copy);
    }

    pub fn delete(&mut self, id: u64) {
        self.delete_at(id, now());
    }

    fn delete_at(&mut self, id: u64, time: u64) {
        if let Some(b) = self.builds.iter_mut().find(|b| b.id == id) {
            b.deleted = Some(time);
        }
        let mut deleted: Vec<(u64, u64)> =
            self.builds.iter().filter_map(|b| Some((b.deleted?, b.id))).collect();
        if deleted.len() > MAX_DELETED {
            deleted.sort_unstable();
            let forgotten = &deleted[..deleted.len() - MAX_DELETED];
            self.builds.retain(|b| !forgotten.iter().any(|&(_, id)| id == b.id));
        }
    }

    /// Brings a deleted build back to its place. False when the same build has been saved again
    /// since: that one stays, and the deleted copy goes.
    pub fn restore(&mut self, id: u64) -> bool {
        let Some(at) = self.builds.iter().position(|b| b.id == id && b.deleted.is_some()) else {
            return false;
        };
        let mut build = self.builds.remove(at);
        build.deleted = None;
        if self.has(&build) {
            return false;
        }
        // Copied from the account again since, but this one was edited here: keep both, with only
        // the new copy standing for the account's build.
        if build.account_id.is_some() && self.live().any(|b| b.account_id == build.account_id) {
            build.account_id = None;
        }
        self.builds.insert(at, build);
        true
    }

    /// Adds builds from an account after the player's own, skipping those already here. Returns
    /// how many were new.
    pub fn merge(&mut self, incoming: Vec<SavedBuild>) -> usize {
        let before = self.builds.len();
        for mut build in incoming {
            let known = self.live().any(|b| {
                (b.account_id.is_some() && b.account_id == build.account_id) || b.same_as(&build)
            });
            if !known {
                build.id = self.next_id();
                self.builds.push(build);
            }
        }
        self.builds.len() - before
    }

    /// Repairs what a hand-edited or partly recovered file could get wrong.
    fn tidy(&mut self) {
        self.version = VERSION;
        let mut seen = HashSet::from([0]);
        for i in 0..self.builds.len() {
            if !seen.insert(self.builds[i].id) {
                self.builds[i].id = self.next_id();
                seen.insert(self.builds[i].id);
            }
            self.builds[i].items.truncate(MAX_ITEMS);
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// ---------------------------------------------------------------------------------------------
// File
// ---------------------------------------------------------------------------------------------

#[derive(Debug)]
pub struct Loaded {
    pub library: Library,
    /// What the player should know when the file was damaged.
    pub warning: Option<String>,
}

fn path() -> Result<PathBuf, String> {
    let cache = default_cache_dir();
    let dir = cache.parent().ok_or("Windows has no folder for saved builds.")?;
    Ok(dir.join(FILE))
}

/// Held by whoever is using the file. Keeps the newest revision written to it.
fn lock_file() -> MutexGuard<'static, u64> {
    static WRITTEN: Mutex<u64> = Mutex::new(0);
    WRITTEN.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn load() -> Result<Loaded, String> {
    let _file = lock_file();
    load_from(&path()?)
}

/// Fails only when the file must not be touched: it is there but can't be read, or a newer version
/// of the app wrote it.
fn load_from(path: &Path) -> Result<Loaded, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let mut library = Library::default();
            library.tidy();
            return Ok(Loaded { library, warning: None });
        }
        Err(e) => return Err(format!("Windows couldn't read {} ({e}).", path.display())),
    };
    let value: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    if value["version"].as_u64().is_some_and(|v| v > VERSION) {
        return Err("A newer version of this app saved these builds. Update the app to open them.".into());
    }
    if let Ok(mut library) = Library::deserialize(&value) {
        library.tidy();
        return Ok(Loaded { library, warning: None });
    }

    // Keep the damaged file before anything replaces it, then rescue the builds that still read.
    let kept = set_aside(path)?;
    let mut library = Library {
        builds: array(&value["builds"]).iter().filter_map(|b| SavedBuild::deserialize(b).ok()).collect(),
        draft: SavedBuild::deserialize(&value["draft"]).ok(),
        ..Default::default()
    };
    library.tidy();
    write_to(path, &library)?;
    let warning = format!(
        "Your saved builds file was damaged. Builds recovered: {}. The original is kept as {}.",
        library.live().count(),
        kept.display(),
    );
    Ok(Loaded { library, warning: Some(warning) })
}

fn set_aside(path: &Path) -> Result<PathBuf, String> {
    let stamp = now();
    let copy = (0..)
        .map(|n| path.with_file_name(format!("builds-damaged-{stamp}-{n}.json")))
        .find(|p| !p.exists())
        .ok_or("There is no free name for a copy of the damaged file.")?;
    fs::copy(path, &copy)
        .map_err(|e| format!("Your saved builds file is damaged, and Windows couldn't copy it ({e})."))?;
    Ok(copy)
}

/// Saves the library. `revision` grows with every change, so a slow write that finishes late never
/// replaces a newer one.
pub fn save(library: &Library, revision: u64) -> Result<(), String> {
    let mut written = lock_file();
    if revision > *written {
        write_to(&path()?, library)?;
        *written = revision;
    }
    Ok(())
}

/// What still has to reach the file when the app quits.
#[derive(Debug, PartialEq)]
pub enum LastSave {
    Library(Box<Library>, u64),
    /// Builds saved before the file had been read.
    Waiting(Vec<SavedBuild>),
}

impl LastSave {
    pub fn run(self) -> Result<(), String> {
        match self {
            LastSave::Library(library, revision) => save(&library, revision),
            LastSave::Waiting(builds) => {
                let _file = lock_file();
                add_to_file(&path()?, builds)
            }
        }
    }
}

fn add_to_file(path: &Path, builds: Vec<SavedBuild>) -> Result<(), String> {
    let mut library = load_from(path)?.library;
    for build in builds {
        library.add(build);
    }
    write_to(path, &library)
}

/// Writes a temporary file and renames it over the old one, so a crash leaves one or the other.
fn write_to(path: &Path, library: &Library) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let temporary = path.with_extension("json.tmp");
        let mut file = fs::File::create(&temporary)?;
        file.write_all(&serde_json::to_vec(library)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    };
    write().map_err(|e| format!("Couldn't save your builds ({e})."))
}

// ---------------------------------------------------------------------------------------------
// Coachless account
// ---------------------------------------------------------------------------------------------

/// Reads the builds saved on coachless.gg. Nothing is ever written to the account.
pub fn fetch_account(dd: &DDragonData, auth: &Account) -> Result<Vec<SavedBuild>, String> {
    let rows: Value = api::fetch("User/GetSavedBuilds", auth).map_err(|e| match e {
        ApiError::Locked => "Coachless only keeps saved builds for accounts with Premium.".into(),
        other => other.message(),
    })?;
    let rows = rows.as_array().ok_or("Coachless sent saved builds this version can't read.")?;
    // The site also saves builds for every role at once. Those go to the champion's main role.
    let lanes = if rows.iter().any(|r| playable_role(&r["role"]).is_none()) {
        fetch_lanes(dd, RankBracket::All, PatchScope::default(), auth)?
    } else {
        Vec::new()
    };
    let main_role = |champion: i64| {
        lanes
            .iter()
            .filter(|l| l.champion_id == champion)
            .max_by_key(|l| l.games)
            .map_or(Role::Top, |l| l.role)
    };
    Ok(rows.iter().filter_map(|r| parse_account_build(dd, r, main_role)).collect())
}

fn playable_role(v: &Value) -> Option<Role> {
    v.as_i64().filter(|id| (0..5).contains(id)).map(Role::from_api_id)
}

/// Reads the fields the site's build creator sends and its editor reads back.
fn parse_account_build(dd: &DDragonData, r: &Value, main_role: impl Fn(i64) -> Role) -> Option<SavedBuild> {
    let champ = |v: &Value| {
        let id = array(v).first()?.as_i64()?;
        dd.champs_by_id.contains_key(&id).then(|| Champ::from_id(dd, id))
    };
    let id = |key: &str| r[key].as_i64().filter(|&id| id > 0);
    let some = |keys: &[&str]| -> Vec<i64> { keys.iter().filter_map(|key| id(key)).collect() };

    let champion = champ(&r["championIds"])?;
    let role = playable_role(&r["role"]).unwrap_or_else(|| main_role(champion.id));
    let mut build = SavedBuild::new(champion, role);
    build.account_id = r["id"].as_i64();
    build.matchup = champ(&r["matchupChampionIds"]);
    build.runes = RunePage::from_ids(
        &dd.rune_trees,
        &some(&["keystone", "mainOne", "mainTwo", "mainThree"]),
        &some(&["secondaryOne", "secondaryTwo"]),
        // Shards are read by row, so a missing one must keep its place.
        &["offense", "flex", "defense"].map(|key| int(&r[key])),
    );
    build.spells = [id("spellOne"), id("spellTwo")];
    build.starter = id("starterItemId");
    build.first_buy = id("firstPurchaseId");
    build.boots = id("bootsId");
    for item in some(&[
        "firstLegendaryId",
        "secondLegendaryId",
        "thirdLegendaryId",
        "fourthLegendaryId",
        "fifthLegendaryId",
        "sixthLegendaryId",
    ]) {
        build.put(Place::Item(build.items.len()), item);
    }
    Some(build)
}

// ---------------------------------------------------------------------------------------------
// Item shop
// ---------------------------------------------------------------------------------------------

/// An item sold on Summoner's Rift.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShopItem {
    pub id: i64,
    pub name: String,
    gold: i64,
    depth: i64,
    boots: bool,
    builds_into: bool,
    /// A finished support quest item: cheap, but it takes the place of a full item.
    quest: bool,
}

impl ShopItem {
    fn finished(&self) -> bool {
        !self.boots && (self.gold >= 2000 || (self.gold >= 1500 && !self.builds_into))
    }

    /// Whether the item makes sense in a place, so search never offers a component as a 3rd item.
    pub fn fits(&self, place: Place, role: Role) -> bool {
        match place {
            Place::Starter => self.depth == 1 && self.gold <= 500,
            Place::FirstBuy => (250..=1500).contains(&self.gold) && !self.finished() && !self.quest,
            Place::Boots => self.boots && self.depth > 1,
            Place::Item(_) => self.finished() || (self.quest && role == Role::Support),
        }
    }
}

pub fn fetch_shop(version: &str) -> Result<Vec<ShopItem>, String> {
    api::get(&format!("https://ddragon.leagueoflegends.com/cdn/{version}/data/en_US/item.json"))
        .map(|v: Value| parse_shop(&v))
}

/// Riot lists every mode's items together, with copies of the same item under other IDs.
pub fn parse_shop(v: &Value) -> Vec<ShopItem> {
    let has_tag = |info: &Value, tag: &str| array(&info["tags"]).iter().any(|t| t == tag);
    let items = &v["data"];
    let mut out: Vec<ShopItem> = items
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(id, info)| {
            let id: i64 = id.parse().ok()?;
            let sold = info["gold"]["purchasable"] == true
                && info["maps"]["11"] == true
                && info["inStore"] != false
                && info["requiredAlly"].is_null()
                && info["requiredChampion"].is_null()
                && !has_tag(info, "Consumable")
                && !has_tag(info, "Trinket");
            let depth = info["depth"].as_i64().unwrap_or(1);
            // Some upgraded boots lack the tag, but what they are made from has it.
            let boots = has_tag(info, "Boots")
                || array(&info["from"])
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|part| has_tag(&items[part], "Boots"));
            sold.then(|| ShopItem {
                id,
                name: string(&info["name"]),
                gold: int(&info["gold"]["total"]),
                depth,
                boots,
                builds_into: !array(&info["into"]).is_empty(),
                quest: depth > 1 && has_tag(info, "GoldPer") && int(&info["gold"]["total"]) < 1000,
            })
        })
        .collect();
    // Summoner's Rift has the original, which is always the lowest ID.
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes::{demo_metadata, jax_report};
    use serde_json::json;

    const PRECISION: i64 = 8000;
    const DOMINATION: i64 = 8100;
    const RESOLVE: i64 = 8400;

    fn jax(index: usize) -> SavedBuild {
        let report = jax_report();
        SavedBuild::from_report(&demo_metadata(), &report, &report.builds[index])
    }

    /// An empty folder of its own for each test.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("coachless-rune-saved-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn runes(dd: &DDragonData, tree: i64, row: usize) -> Vec<i64> {
        dd.tree(tree).unwrap().rows[row].iter().map(|r| r.id).collect()
    }

    #[test]
    fn primary_runes_take_one_per_row_from_their_own_tree() {
        let dd = demo_metadata();
        let mut page = RunePage::default();
        page.set_primary(PRECISION);
        let keystones = runes(&dd, PRECISION, 0);
        page.pick_main(&dd.rune_trees, keystones[0]);
        page.pick_main(&dd.rune_trees, keystones[1]);
        page.pick_main(&dd.rune_trees, runes(&dd, RESOLVE, 1)[0]);
        assert_eq!(page.main, [Some(keystones[1]), None, None, None]);
    }

    #[test]
    fn secondary_runes_come_from_two_rows_and_never_a_keystone() {
        let dd = demo_metadata();
        let trees = &dd.rune_trees;
        let mut page = RunePage::default();
        page.set_primary(PRECISION);
        page.set_secondary(PRECISION);
        assert_eq!(page.secondary, None);
        page.set_secondary(RESOLVE);
        page.pick_minor(trees, runes(&dd, RESOLVE, 0)[0]);
        assert_eq!(page.minor, [None, None]);

        let [one, two, three] = [1, 2, 3].map(|row| runes(&dd, RESOLVE, row));
        page.pick_minor(trees, one[0]);
        page.pick_minor(trees, one[1]);
        assert_eq!(page.minor, [Some(one[1]), None]);
        page.pick_minor(trees, two[0]);
        page.pick_minor(trees, one[2]);
        assert_eq!(page.minor, [Some(two[0]), Some(one[2])]);
        // A third row replaces the older choice.
        page.pick_minor(trees, three[0]);
        assert_eq!(page.minor, [Some(one[2]), Some(three[0])]);
    }

    #[test]
    fn the_two_trees_always_differ() {
        let mut page = RunePage::default();
        page.set_primary(PRECISION);
        page.set_secondary(RESOLVE);
        page.set_primary(RESOLVE);
        assert_eq!((page.primary, page.secondary), (Some(RESOLVE), Some(PRECISION)));
        page.set_primary(DOMINATION);
        assert_eq!((page.primary, page.secondary), (Some(DOMINATION), Some(PRECISION)));
    }

    #[test]
    fn only_a_finished_page_can_be_imported() {
        let mut build = jax(0);
        let plan = build.import_plan("Lethal Tempo").unwrap();
        assert_eq!(plan.perks, [8008, 8009, 9105, 8014, 8304, 8347, 5008, 5008, 5013]);
        assert_eq!((plan.primary_tree, plan.secondary_tree, plan.spells), (8000, 8300, Some([4, 14])));
        // Same title as the Builds page gives, or League would fill up with pages.
        let report = jax_report();
        let expected = ImportPlan::new("Jax", &report.builds[0], report.spell_duos.first()).unwrap();
        assert_eq!(plan, expected);

        build.runes.shards[1] = None;
        assert_eq!(build.runes.remaining(), 1);
        assert!(build.import_plan("Lethal Tempo").is_none());
    }

    #[test]
    fn shards_stay_in_their_rows() {
        let mut page = RunePage::default();
        page.pick_shard(0, 5011);
        page.pick_shard(3, 5008);
        assert_eq!(page.shards, [None; 3]);
        page.pick_shard(2, 5011);
        assert_eq!(page.shards, [None, None, Some(5011)]);
    }

    #[test]
    fn a_report_becomes_a_full_build_without_repeats() {
        let build = jax(0);
        assert_eq!(build.starter, Some(1055));
        assert_eq!(&build.items[..2], &[2510, 4633]);
        assert_eq!(build.items.len(), MAX_ITEMS);
        let unique: HashSet<i64> = build.items.iter().copied().collect();
        assert_eq!(unique.len(), MAX_ITEMS);
    }

    #[test]
    fn items_move_replace_and_never_repeat() {
        let mut build = SavedBuild::new(Champ { id: 24, name: "Jax".into(), key: "Jax".into() }, Role::Top);
        for id in [10, 20, 30] {
            assert!(build.put(Place::Item(5), id));
        }
        assert!(!build.put(Place::Boots, 20));
        assert!(build.move_item(0, 2));
        assert_eq!(build.items, [20, 30, 10]);
        assert!(build.move_item(2, 0));
        assert!(!build.move_item(7, 0));
        assert!(build.put(Place::Item(1), 40));
        assert_eq!(build.items, [10, 40, 30]);
        build.clear(Place::Item(0));
        assert_eq!(build.items, [40, 30]);
    }

    #[test]
    fn saving_the_same_build_twice_keeps_one() {
        let mut library = Library::default();
        assert!(library.add(jax(0)));
        let mut reordered = jax(0);
        reordered.runes.minor.reverse();
        reordered.spells.reverse();
        assert!(!library.add(reordered));
        assert!(library.add(jax(1)));

        // A new note is worth keeping, and a different matchup is a different build.
        let noted = SavedBuild { note: "Into tanks".into(), ..jax(0) };
        assert!(library.add(noted));
        let matchup = SavedBuild { matchup: Some(jax(0).champion), ..jax(0) };
        assert!(library.add(matchup));
        assert_eq!(library.live().count(), 4);
        let ids: HashSet<u64> = library.builds.iter().map(|b| b.id).collect();
        assert_eq!(ids.len(), 4);
    }

    #[test]
    fn deleted_builds_come_back_where_they_were() {
        let mut library = Library::default();
        library.add(jax(0));
        library.add(jax(1));
        library.add(jax(2));
        let before = library.clone();
        let id = library.builds[1].id;
        library.delete(id);
        assert!(library.get(id).is_none() && library.live().count() == 2);
        assert!(library.restore(id));
        assert_eq!(library, before);
    }

    #[test]
    fn undo_never_leaves_two_copies_of_a_build() {
        // Saved again after deleting it.
        let mut library = Library::default();
        library.add(jax(0));
        library.delete(1);
        assert!(library.add(jax(0)));
        assert!(!library.restore(1));
        assert_eq!(library.builds.len(), 1);
        assert_eq!(library.live().count(), 1);

        // Copied from the account again.
        let from_account = SavedBuild { account_id: Some(71), ..jax(1) };
        let mut library = Library::default();
        library.merge(vec![from_account.clone()]);
        library.delete(1);
        assert_eq!(library.merge(vec![from_account]), 1);
        assert!(!library.restore(1));
        assert_eq!(library.live().count(), 1);
    }

    #[test]
    fn undo_keeps_edits_made_to_an_account_build() {
        let from_account = SavedBuild { account_id: Some(71), ..jax(1) };
        let mut library = Library::default();
        library.merge(vec![from_account.clone()]);
        library.update(SavedBuild { note: "Into tanks".into(), ..library.builds[0].clone() });
        library.delete(1);
        library.merge(vec![from_account]);
        assert!(library.restore(1));
        assert_eq!(library.get(1).unwrap().note, "Into tanks");
        assert_eq!(library.live().filter(|b| b.account_id == Some(71)).count(), 1);
    }

    #[test]
    fn only_the_oldest_deleted_builds_are_forgotten() {
        let mut library = Library::default();
        library.add(jax(0));
        for _ in 0..=MAX_DELETED {
            library.duplicate(1, "Copy".into());
        }
        for id in 2..=MAX_DELETED as u64 + 2 {
            library.delete_at(id, 1000 - id);
        }
        assert_eq!(library.builds.len(), MAX_DELETED + 1);
        assert!(library.get(1).is_some());
        // The last one deleted has the earliest time, so it is the one that goes.
        assert!(library.builds.iter().all(|b| b.id != MAX_DELETED as u64 + 2));
    }

    #[test]
    fn a_library_survives_the_file() {
        let path = folder("round-trip").join("builds.json");
        assert_eq!(load_from(&path).unwrap().library.builds.len(), 0);
        let mut library = Library::default();
        library.add(SavedBuild { name: "Split push".into(), note: "Против Fiora".into(), ..jax(0) });
        library.add(SavedBuild { role: Role::Support, matchup: Some(jax(0).champion), ..jax(1) });
        library.delete(1);
        library.draft = Some(jax(2));
        library.tidy();
        write_to(&path, &library).unwrap();
        // Saving over an existing file has to work too.
        write_to(&path, &library).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.library, library);
        assert!(loaded.warning.is_none());
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    fn kept_aside(path: &Path) -> Vec<Vec<u8>> {
        fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p != path)
            .map(|p| fs::read(p).unwrap())
            .collect()
    }

    #[test]
    fn a_damaged_file_is_kept_aside() {
        let path = folder("damaged").join("builds.json");
        fs::write(&path, b"{\"version\":1,\"builds\":[{\"cha").unwrap();
        let loaded = load_from(&path).unwrap();
        assert!(loaded.library.builds.is_empty() && loaded.warning.is_some());
        assert_eq!(kept_aside(&path), [b"{\"version\":1,\"builds\":[{\"cha".to_vec()]);
        // The next start is clean.
        assert!(load_from(&path).unwrap().warning.is_none());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn one_unreadable_build_does_not_take_the_others_with_it() {
        let path = folder("salvage").join("builds.json");
        let mut library = Library::default();
        library.add(jax(0));
        library.add(jax(1));
        let mut value = serde_json::to_value(&library).unwrap();
        value["builds"][0]["items"] = json!("none");
        let bytes = serde_json::to_vec(&value).unwrap();
        fs::write(&path, &bytes).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.library.builds, [library.builds[1].clone()]);
        assert_eq!(kept_aside(&path), [bytes]);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_newer_file_is_left_alone() {
        let path = folder("newer").join("builds.json");
        let bytes = br#"{"version":2,"shelves":[]}"#;
        fs::write(&path, bytes).unwrap();
        assert!(load_from(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn builds_saved_before_loading_join_the_file_on_quit() {
        let path = folder("quit").join("builds.json");
        let mut library = Library::default();
        library.add(SavedBuild { name: "Kept".into(), ..jax(0) });
        library.draft = Some(jax(2));
        write_to(&path, &library).unwrap();
        // One is new, the other is in the file already.
        add_to_file(&path, vec![jax(1), jax(0)]).unwrap();
        let after = load_from(&path).unwrap().library;
        assert_eq!(after.live().count(), 2);
        assert!(after.live().any(|b| b.same_as(&jax(1))) && after.live().any(|b| b.name == "Kept"));
        assert_eq!(after.draft, library.draft);

        // A file this version must not touch stays as it is, even now.
        let newer = br#"{"version":2}"#;
        fs::write(&path, newer).unwrap();
        assert!(add_to_file(&path, vec![jax(1)]).is_err());
        assert_eq!(fs::read(&path).unwrap(), newer);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// Written from the fields in the site's own code, not recorded from an account.
    fn account_row() -> Value {
        json!({
            "id": 71, "championIds": [24], "matchupChampionIds": null, "matchupGroup": null, "role": 0,
            "spellOne": 4, "spellTwo": 14,
            "keystone": 8008, "mainOne": 8009, "mainTwo": 9105, "mainThree": 8014,
            "secondaryOne": 8304, "secondaryTwo": 8347,
            "offense": 5008, "flex": null, "defense": 5013,
            "starterItemId": 1055, "firstPurchaseId": 3057, "bootsId": 3111,
            "firstLegendaryId": 3078, "secondLegendaryId": 3053, "thirdLegendaryId": null,
            "fourthLegendaryId": null, "fifthLegendaryId": null, "sixthLegendaryId": null,
        })
    }

    #[test]
    fn account_builds_are_read_and_merged_once() {
        let dd = demo_metadata();
        let read = |row: &Value| parse_account_build(&dd, row, |_| Role::Jungle);
        let build = read(&account_row()).unwrap();
        assert_eq!((build.champion.name.as_str(), build.role), ("Jax", Role::Top));
        assert_eq!(build.runes.shards, [Some(5008), None, Some(5013)]);
        assert_eq!(build.items, [3078, 3053]);
        assert_eq!((build.first_buy, build.boots), (Some(3057), Some(3111)));

        let mut library = Library::default();
        assert_eq!(library.merge(vec![build.clone()]), 1);
        // Edited here since: importing again must neither overwrite nor repeat it.
        let mut edited = library.builds[0].clone();
        edited.clear(Place::Boots);
        library.update(edited.clone());
        assert_eq!(library.merge(vec![build]), 0);
        assert_eq!(library.builds, [edited]);
    }

    #[test]
    fn account_builds_without_a_role_or_champion_are_handled() {
        let dd = demo_metadata();
        let mut row = account_row();
        row["role"] = json!(5);
        assert_eq!(parse_account_build(&dd, &row, |_| Role::Jungle).unwrap().role, Role::Jungle);
        row["championIds"] = Value::Null;
        assert!(parse_account_build(&dd, &row, |_| Role::Jungle).is_none());
    }

    #[test]
    fn the_shop_offers_items_where_they_belong() {
        let shop = parse_shop(&serde_json::from_str(include_str!("fixtures/saved_shop.json")).unwrap());
        let fits = |name: &str, place, role| {
            let found: Vec<&ShopItem> = shop.iter().filter(|i| i.name == name).collect();
            assert_eq!(found.len(), 1, "{name}");
            found[0].fits(place, role)
        };
        let third = Place::Item(2);
        assert!(fits("Trinity Force", third, Role::Top));
        assert!(fits("Manamune", third, Role::Top));
        assert!(!fits("Sheen", third, Role::Top) && fits("Sheen", Place::FirstBuy, Role::Top));
        assert!(!fits("Seeker's Armguard", third, Role::Mid));
        assert!(fits("Gunmetal Greaves", Place::Boots, Role::Bot));
        assert!(!fits("Gunmetal Greaves", third, Role::Bot) && !fits("Boots", Place::Boots, Role::Bot));
        assert!(fits("Doran's Blade", Place::Starter, Role::Top));
        assert!(fits("Bloodsong", third, Role::Support) && !fits("Bloodsong", third, Role::Mid));
        // Upgrades that can't be bought, wards, and the copies from other modes.
        assert!(shop.iter().all(|i| i.name != "Muramana" && i.name != "Stealth Ward"));
        assert!(shop.iter().any(|i| i.id == 2065) && shop.iter().all(|i| i.id != 322065));
    }
}
