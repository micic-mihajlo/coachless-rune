//! My builds: the player's saved builds, and the editor that makes and changes them.
//!
//! Everything lives in one local file and works signed out. Every change is written at once, edits
//! in progress are kept as a draft, and deleted builds stay recoverable.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use rune::{Color, El, GridTrack, Icon, Key, KeyEvent, Latest, QuitCleanup, ScrollSpec, TextEdit, Transition, Tx, Waker, col, el, row, text, text_input};

use super::chrome::{TITLEBAR_H, unlock_button};
use super::parts::{Ctx, describe, ringed};
use super::picker::dialog;
use super::theme::{
    Palette, button, empty_state, games, heading, icon_button, notice, palette, panel, pressable,
    primary_button, quiet_button, ty, wpa, wpa_color,
};
use super::{Load, State, Tab, main_role, open_build_for, set_matchup, show_champion};
use crate::api::{self, Query};
use crate::assets::{icons, role_icon_el, ui_icon_el};
use crate::coachless::{
    BuildReport, ChampMeta, DDragonData, Pro, Role, RuneTree, SHARD_ROWS, Stat, normalize_name,
};
use crate::saved::{
    self, Champ, LastSave, Library, Loaded, MAX_ITEMS, Place, RunePage, SPELLS, SavedBuild, ShopItem,
};
use crate::{scenes, shell};

/// Edits are written as a draft this long after they are made.
const DRAFT_SECONDS: f64 = 1.0;
const CHOOSER_COLUMNS: usize = 8;
const ROW_H: f32 = 64.0;

static BACK: Icon = Icon {
    name: "saved-back",
    view: 24.0,
    body: r#"<path d="M14.8 6.5L9.2 12L14.8 17.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static FORWARD: Icon = Icon {
    name: "saved-forward",
    view: 24.0,
    body: r#"<path d="M9.2 6.5L14.8 12L9.2 17.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static PLUS: Icon = Icon {
    name: "saved-plus",
    view: 24.0,
    body: r#"<path d="M12 5.5V18.5M5.5 12H18.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
};
static COPY: Icon = Icon {
    name: "saved-copy",
    view: 24.0,
    body: r#"<rect x="8.5" y="8.5" width="11" height="11" rx="2.4" fill="none" stroke="currentColor" stroke-width="1.9"/><path d="M15.5 5.2A1.8 1.8 0 0 0 13.9 4.5H6.5A2 2 0 0 0 4.5 6.5V13.9A1.8 1.8 0 0 0 5.2 15.5" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
};
static TRASH: Icon = Icon {
    name: "saved-trash",
    view: 24.0,
    body: r#"<path d="M5 7H19M9.5 7V4.8H14.5V7M7 7L7.8 19.2H16.2L17 7" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static CHART: Icon = Icon {
    name: "saved-chart",
    view: 24.0,
    body: r#"<path d="M5.5 19V13M12 19V5M18.5 19V9.5" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"/>"#,
};

/// The file on disk.
#[derive(Default)]
enum Shelf {
    #[default]
    Unopened,
    Loading,
    Ready,
    Broken(String),
}

enum Disk {
    Loaded(Result<Box<Loaded>, String>),
    /// The revision written, or not.
    Saved(u64, Result<(), String>),
}

/// Reads and writes the file on threads of their own. `Latest` shares four slots with every network
/// request, so a save could wait there for half a minute.
#[derive(Clone, Default)]
struct DiskWorker {
    answers: Arc<Mutex<Vec<Disk>>>,
    waker: Option<Waker>,
}

impl DiskWorker {
    fn run(&self, work: impl FnOnce() -> Disk + Send + 'static) {
        let worker = self.clone();
        std::thread::spawn(move || {
            let answer = work();
            worker.answers.lock().unwrap_or_else(PoisonError::into_inner).push(answer);
            if let Some(waker) = worker.waker {
                waker();
            }
        });
    }

    fn take(&self) -> Vec<Disk> {
        std::mem::take(&mut *self.answers.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    NewBuild,
    Champion,
    Matchup,
}

struct Chooser {
    purpose: Purpose,
    search: TextEdit,
    cursor: usize,
}

struct Editor {
    build: SavedBuild,
    /// The build as it was opened. `None` for a restored draft, which always has changes to keep.
    base: Option<SavedBuild>,
    name: TextEdit,
    note: TextEdit,
    search: TextEdit,
    target: Place,
    report: Option<BuildReport>,
    loading: bool,
    error: Option<String>,
}

impl Editor {
    fn new(build: SavedBuild, base: Option<SavedBuild>) -> Self {
        let target = Place::ORDER.into_iter().find(|&place| build.at(place).is_none());
        Self {
            name: TextEdit::new(&build.name),
            note: TextEdit::new(&build.note),
            search: TextEdit::new(""),
            target: target.unwrap_or(Place::Starter),
            build,
            base,
            report: None,
            loading: false,
            error: None,
        }
    }

    fn current(&self) -> SavedBuild {
        SavedBuild {
            name: self.name.text.trim().into(),
            note: self.note.text.trim().into(),
            ..self.build.clone()
        }
    }

    /// The build with its unsaved changes, if it has any.
    fn changes(&self) -> Option<SavedBuild> {
        let current = self.current();
        (self.base.as_ref() != Some(&current)).then_some(current)
    }

    /// What Coachless knows about a place, best first.
    fn stats(&self, place: Place) -> Vec<&Stat> {
        let Some(report) = &self.report else {
            return Vec::new();
        };
        if let Some(slot) = place.slot() {
            return report.slots.iter().filter(|s| s.slot == slot).flat_map(|s| &s.items).collect();
        }
        // First buys come with each recommended build, so keep the largest sample of each item.
        let mut out: Vec<&Stat> = Vec::new();
        for stat in report.builds.iter().flat_map(|b| &b.early).filter(|s| s.wpa.is_some()) {
            match out.iter_mut().find(|s| s.id == stat.id) {
                Some(known) if known.games < stat.games => *known = stat,
                Some(_) => {}
                None => out.push(stat),
            }
        }
        out.sort_by(|a, b| b.wpa.unwrap_or(0.0).total_cmp(&a.wpa.unwrap_or(0.0)));
        out
    }

    fn stat(&self, place: Place) -> Option<&Stat> {
        let id = self.build.at(place)?;
        self.stats(place).into_iter().find(|s| s.id == id)
    }

    fn restart_stats(&mut self) {
        self.report = None;
        self.loading = false;
        self.error = None;
    }
}

#[derive(Default)]
pub struct Saved {
    shelf: Shelf,
    library: Library,
    /// Goes up with every change to the library.
    revision: u64,
    /// The newest revision known to be in the file.
    written: u64,
    /// What to tell the player once a revision is in the file, oldest first.
    confirmations: Vec<(u64, String)>,
    /// Builds saved before the file had loaded.
    waiting: Vec<SavedBuild>,
    warning: Option<String>,
    save_error: Option<String>,

    search: TextEdit,
    /// Deleted on this visit, so their rows stay put and offer an undo.
    just_deleted: Vec<u64>,
    show_deleted: bool,
    importing: Option<u64>,
    fetching: bool,

    chooser: Option<Chooser>,
    editor: Option<Editor>,
    leaving: bool,
    draft_due: Option<f64>,
    shop: Option<Vec<ShopItem>>,
    shop_error: Option<String>,

    disk: DiskWorker,
    account: Latest<Result<Vec<SavedBuild>, String>>,
    stats: Latest<Result<BuildReport, String>>,
    shop_worker: Latest<Result<Vec<ShopItem>, String>>,
}

impl Saved {
    pub fn attach_waker(&mut self, waker: &Waker) {
        self.disk.waker = Some(waker.clone());
        self.account.set_waker(waker.clone());
        self.stats.set_waker(waker.clone());
        self.shop_worker.set_waker(waker.clone());
    }
}

// ---------------------------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------------------------

/// Called when the screen is shown. Loads what is missing.
pub fn open(s: &mut State) {
    s.saved.just_deleted.clear();
    ensure_loaded(s);
    load_stats(s);
}

/// Rank, patch or account changed: drop what depended on them. Reload only if on screen.
pub fn filters_changed(s: &mut State) {
    s.saved.stats.cancel();
    if let Some(e) = &mut s.saved.editor {
        e.restart_stats();
    }
    if s.account.email().is_none() {
        s.saved.account.cancel();
        s.saved.fetching = false;
    }
}

/// Snapshots and scripts must not touch the player's own file or League client.
fn hands_off(s: &State) -> bool {
    s.is_scene || shell::headless()
}

fn ensure_loaded(s: &mut State) {
    if matches!(s.saved.shelf, Shelf::Ready | Shelf::Loading) {
        return;
    }
    if hands_off(s) {
        s.saved.shelf = Shelf::Ready;
        return;
    }
    s.saved.shelf = Shelf::Loading;
    s.saved.disk.run(|| Disk::Loaded(saved::load().map(Box::new)));
}

/// Writes the library after a change. The player hears `done` once the file really has it.
fn persist(s: &mut State, done: Option<String>) {
    if hands_off(s) {
        match done {
            Some(done) if s.is_scene => s.say(done, true),
            Some(_) => s.say("Builds aren't saved in test runs.", false),
            None => {}
        }
        return;
    }
    s.saved.revision += 1;
    let revision = s.saved.revision;
    s.saved.confirmations.extend(done.map(|done| (revision, done)));
    let library = s.saved.library.clone();
    s.saved.disk.run(move || Disk::Saved(revision, saved::save(&library, revision)));
}

/// Takes the disk's answer. True when something changed on screen.
fn disk_answered(s: &mut State, answer: Disk) -> bool {
    match answer {
        Disk::Loaded(Ok(loaded)) => {
            s.saved.library = loaded.library;
            s.saved.warning = loaded.warning;
            s.saved.shelf = Shelf::Ready;
            for build in std::mem::take(&mut s.saved.waiting) {
                keep(s, build);
            }
            true
        }
        Disk::Loaded(Err(e)) => {
            if !s.saved.waiting.is_empty() {
                s.say(format!("Your build isn't saved. {e}"), false);
            }
            s.saved.shelf = Shelf::Broken(e);
            true
        }
        Disk::Saved(revision, Ok(())) => {
            s.saved.written = s.saved.written.max(revision);
            let recovered = revision == s.saved.revision && s.saved.save_error.take().is_some();
            let known = s.saved.confirmations.partition_point(|(r, _)| *r <= revision);
            let done = s.saved.confirmations.drain(..known).next_back();
            let confirmed = done.is_some();
            if let Some((_, done)) = done {
                s.say(done, true);
            }
            recovered || confirmed
        }
        // A newer write is on its way and holds everything this one did, so it decides.
        Disk::Saved(revision, Err(_)) if revision < s.saved.revision => false,
        Disk::Saved(_, Err(e)) => {
            s.saved.confirmations.clear();
            s.say(format!("Not saved. {e}"), false);
            s.saved.save_error = Some(e);
            true
        }
    }
}

/// What the file is still missing: a save in progress, edits in the open editor, or builds saved
/// while it was loading.
fn last_save(s: &mut State) -> Option<LastSave> {
    let saved = &mut s.saved;
    if !matches!(saved.shelf, Shelf::Ready) {
        return (!saved.waiting.is_empty()).then(|| LastSave::Waiting(saved.waiting.clone()));
    }
    if let Some(e) = &saved.editor {
        let changes = e.changes();
        if changes != saved.library.draft {
            saved.library.draft = changes;
            saved.revision += 1;
        }
    }
    (saved.revision > saved.written)
        .then(|| LastSave::Library(Box::new(saved.library.clone()), saved.revision))
}

/// Runs first on every quit. Windows may end the process as soon as this returns when it shuts
/// down, and Rune then skips [`on_quit_cleanup`], so only that case saves here, on the UI thread.
pub fn on_quit(s: &mut State, _tx: &mut Tx) {
    if !rune::session_ending() || hands_off(s) {
        return;
    }
    if let Some(Err(e)) = last_save(s).map(LastSave::run) {
        // Seen only if something else cancels the shutdown.
        s.say(format!("Not saved. {e}"), false);
    }
}

/// Holds an ordinary quit open, tray or not, until the last save is in the file.
pub fn on_quit_cleanup(s: &mut State, cleanup: QuitCleanup, _tx: &mut Tx) {
    if hands_off(s) {
        return;
    }
    // Dropping `cleanup` lets the app exit at once when there is nothing to save.
    if let Some(last) = last_save(s) {
        std::thread::spawn(move || {
            if let Err(e) = last.run() {
                eprintln!("coachless-rune: builds not saved on quit: {e}");
            }
            cleanup.finish();
        });
    }
}

/// Loads statistics for the build in the editor, and the item shop to search.
fn load_stats(s: &mut State) {
    if s.is_scene {
        return;
    }
    let (Some(dd), Some(e)) = (s.dd.clone(), &mut s.saved.editor) else {
        return;
    };
    if s.saved.shop.is_none() && !s.saved.shop_worker.is_pending() {
        s.saved.shop_error = None;
        s.saved.shop_worker.request(dd.ddragon_version.clone(), |version| saved::fetch_shop(&version));
    }
    if e.report.is_some() || e.loading {
        return;
    }
    let query = Query {
        champion: e.build.champion.name.clone(),
        role: e.build.role,
        rank: s.rank,
        scope: s.scope,
        vs: e.build.matchup.as_ref().map(|m| m.name.clone()).unwrap_or_default(),
    };
    e.loading = true;
    e.error = None;
    s.saved.stats.request((dd, query, s.account.clone()), |(dd, query, auth)| {
        api::fetch_builds(&dd, &query, &auth)
    });
}

fn fetch_account(s: &mut State) {
    let Some(dd) = s.dd.clone() else {
        s.say("Still connecting to Coachless. Try again in a moment.", false);
        return;
    };
    if s.is_scene || s.saved.fetching {
        return;
    }
    s.saved.fetching = true;
    s.saved
        .account
        .request((dd, s.account.clone()), |(dd, auth)| saved::fetch_account(&dd, &auth));
}

fn import_saved(s: &mut State, id: u64) {
    let Some(build) = s.saved.library.get(id) else { return };
    let keystone = match (&s.dd, build.runes.main[0]) {
        (Some(dd), Some(rune)) => dd.rune_name(rune),
        _ => "saved build".into(),
    };
    let Some(plan) = build.import_plan(&keystone) else {
        s.say("Finish this build's rune page first, then import it.", false);
        return;
    };
    if super::start_import(s, plan) {
        s.saved.importing = Some(id);
    }
}

/// Takes finished background work. True when something changed on screen.
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    for answer in s.saved.disk.take() {
        changed |= disk_answered(s, answer);
    }
    if let Some(result) = s.saved.stats.take() {
        changed = true;
        if let Some(e) = &mut s.saved.editor {
            e.loading = false;
            match result {
                Ok(report) => e.report = Some(report),
                Err(error) => e.error = Some(error),
            }
        }
    }
    if let Some(result) = s.saved.shop_worker.take() {
        changed = true;
        match result {
            Ok(shop) => s.saved.shop = Some(shop),
            Err(e) => s.saved.shop_error = Some(e),
        }
    }
    if let Some(result) = s.saved.account.take() {
        changed = true;
        s.saved.fetching = false;
        match result {
            Ok(builds) if builds.is_empty() => s.say("There are no saved builds on this Coachless account.", true),
            Ok(builds) => merge_account(s, builds),
            Err(e) => s.say(e, false),
        }
    }
    if s.saved.importing.is_some() && !s.importing {
        s.saved.importing = None;
        changed = true;
    }
    tick_draft(s, now, tx);
    changed
}

/// Keeps unsaved edits in the file, about a second behind the player.
fn tick_draft(s: &mut State, now: f64, tx: &mut Tx) {
    let Some(e) = &s.saved.editor else { return };
    let changes = e.changes();
    if s.is_scene || changes == s.saved.library.draft {
        s.saved.draft_due = None;
        return;
    }
    let due = *s.saved.draft_due.get_or_insert(now + DRAFT_SECONDS);
    if now + 0.01 < due {
        tx.wake_at(due);
        return;
    }
    s.saved.draft_due = None;
    s.saved.library.draft = changes;
    persist(s, None);
}

// ---------------------------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------------------------

/// Saves the build on screen.
pub fn save_current(s: &mut State) {
    // While a new role or matchup loads, the build on screen is about to be replaced.
    if s.build_load == Load::Loading {
        return;
    }
    let (Some(dd), Some(report), Some(build)) = (&s.dd, s.shown_report(), s.build()) else {
        s.say("There is no build here to save yet.", false);
        return;
    };
    let build = SavedBuild::from_report(dd, report, build);
    ensure_loaded(s);
    if matches!(s.saved.shelf, Shelf::Ready) {
        keep(s, build);
    } else {
        s.saved.waiting.push(build);
    }
}

fn keep(s: &mut State, build: SavedBuild) {
    let message = if s.saved.library.add(build) {
        "Saved to My builds."
    } else {
        "This build is already in My builds."
    };
    persist(s, Some(message.into()));
}

fn merge_account(s: &mut State, builds: Vec<SavedBuild>) {
    let total = builds.len();
    let added = s.saved.library.merge(builds);
    let message = match (added, total - added) {
        (0, _) => "Every build on your Coachless account is already here.".into(),
        (n, 0) => format!("{} added from Coachless.", count(n)),
        (n, known) => format!("{} added from Coachless. {known} already here.", count(n)),
    };
    persist(s, Some(message));
}

fn count(n: usize) -> String {
    if n == 1 { "1 build".into() } else { format!("{n} builds") }
}

fn delete(s: &mut State, id: u64) {
    s.saved.library.delete(id);
    s.saved.just_deleted.push(id);
    persist(s, None);
}

fn restore(s: &mut State, id: u64) {
    let restored = s.saved.library.restore(id);
    s.saved.just_deleted.retain(|&d| d != id);
    persist(s, (!restored).then(|| "This build is already in My builds.".into()));
}

fn duplicate(s: &mut State, id: u64) {
    let Some(build) = s.saved.library.get(id) else { return };
    let name = format!("{} copy", title(s.dd.as_deref(), build));
    s.saved.library.duplicate(id, name);
    persist(s, None);
}

/// Opens the live statistics for a saved build's champion, role and matchup.
fn open_live(s: &mut State, id: u64) {
    let Some(build) = s.saved.library.get(id) else { return };
    let (champion, role, matchup) = (build.champion.clone(), build.role, build.matchup.clone());
    match matchup {
        None => open_build_for(s, &champion.name, &champion.key, role),
        Some(vs) => {
            show_champion(s, &champion.name, &champion.key);
            s.role = role;
            s.tab = Tab::Builds;
            set_matchup(s, &vs.name, &vs.key);
        }
    }
}

fn edit_saved(s: &mut State, id: u64) {
    if let Some(build) = s.saved.library.get(id).cloned() {
        start_editor(s, build.clone(), Some(build));
    }
}

fn start_editor(s: &mut State, build: SavedBuild, base: Option<SavedBuild>) {
    // An older draft is about to be replaced, so it becomes a build of its own.
    if let Some(draft) = s.saved.library.draft.take() {
        let kept = s.saved.library.add(draft);
        persist(s, kept.then(|| "Your unfinished build was kept in the list.".into()));
    }
    s.saved.editor = Some(Editor::new(build, base));
    s.saved.leaving = false;
    load_stats(s);
}

fn resume_draft(s: &mut State) {
    let Some(mut draft) = s.saved.library.draft.clone() else { return };
    if s.saved.library.get(draft.id).is_none() {
        // The build it belonged to is gone, so it finishes as a new one.
        draft.id = 0;
    }
    s.saved.editor = Some(Editor::new(draft, None));
    s.saved.leaving = false;
    load_stats(s);
}

fn discard_draft(s: &mut State) {
    s.saved.editor = None;
    s.saved.leaving = false;
    s.saved.draft_due = None;
    s.saved.stats.cancel();
    if s.saved.library.draft.take().is_some() {
        persist(s, None);
    }
}

fn finish(s: &mut State) {
    let Some(e) = &s.saved.editor else { return };
    let build = e.current();
    let unchanged = build.id != 0 && e.changes().is_none();
    if !unchanged {
        s.saved.library.draft = None;
        if build.id != 0 {
            s.saved.library.update(build);
            persist(s, Some("Changes saved.".into()));
        } else {
            keep(s, build);
        }
    }
    discard_draft(s);
}

fn leave(s: &mut State) {
    if s.saved.editor.as_ref().is_some_and(|e| e.changes().is_some()) {
        s.saved.leaving = true;
    } else {
        discard_draft(s);
    }
}

fn open_chooser(s: &mut State, purpose: Purpose) {
    s.saved.chooser = Some(Chooser { purpose, search: TextEdit::new(""), cursor: 0 });
}

fn choose(s: &mut State, champion: Champ) {
    let Some(chooser) = s.saved.chooser.take() else { return };
    match chooser.purpose {
        Purpose::NewBuild => {
            let role = main_role(s, &champion.key).unwrap_or(s.role);
            let role = if role == Role::All { Role::Mid } else { role };
            let build = SavedBuild::new(champion, role);
            start_editor(s, build.clone(), Some(build));
        }
        Purpose::Champion => change_context(s, |b| b.champion = champion),
        Purpose::Matchup => change_context(s, |b| b.matchup = Some(champion)),
    }
}

/// Changes who the build is for, which changes every number beside it.
fn change_context(s: &mut State, change: impl FnOnce(&mut SavedBuild)) {
    if let Some(e) = &mut s.saved.editor {
        change(&mut e.build);
        e.restart_stats();
        load_stats(s);
    }
}

fn set_build_role(s: &mut State, role: Role) {
    change_context(s, |b| b.role = role);
}

fn edit_runes(s: &mut State, change: impl FnOnce(&mut RunePage, &[RuneTree])) {
    if let (Some(dd), Some(e)) = (&s.dd, &mut s.saved.editor) {
        change(&mut e.build.runes, &dd.rune_trees);
    }
}

fn aim(s: &mut State, place: Place) {
    if let Some(e) = &mut s.saved.editor {
        // Items are bought in order, so an empty place further along means the next free one.
        e.target = match place {
            Place::Item(i) => Place::Item(i.min(e.build.items.len()).min(MAX_ITEMS - 1)),
            other => other,
        };
        e.search = TextEdit::new("");
    }
}

/// Puts an item in the chosen place and moves on to the next empty one.
fn add_item(s: &mut State, id: i64) {
    let Some(e) = &mut s.saved.editor else { return };
    if e.build.put(e.target, id) {
        let after = Place::ORDER.iter().position(|&p| p == e.target).map_or(0, |i| i + 1);
        if let Some(&next) = Place::ORDER[after..].iter().find(|&&p| e.build.at(p).is_none()) {
            e.target = next;
        }
        e.search = TextEdit::new("");
    }
}

fn move_item(s: &mut State, from: usize, to: usize) {
    if let Some(e) = &mut s.saved.editor
        && e.build.move_item(from, to)
    {
        e.target = Place::Item(to.min(e.build.items.len() - 1));
    }
}

fn clear_target(s: &mut State) {
    if let Some(e) = &mut s.saved.editor {
        e.build.clear(e.target);
        let place = e.target;
        aim(s, place);
    }
}

fn swap_spells(s: &mut State) {
    if let Some(e) = &mut s.saved.editor {
        e.build.spells.reverse();
    }
}

// Each edits a field that can be gone by the time an event reaches it.

fn name_field(s: &mut State) -> Option<&mut TextEdit> {
    s.saved.editor.as_mut().map(|e| &mut e.name)
}

fn note_field(s: &mut State) -> Option<&mut TextEdit> {
    s.saved.editor.as_mut().map(|e| &mut e.note)
}

fn item_field(s: &mut State) -> Option<&mut TextEdit> {
    s.saved.editor.as_mut().map(|e| &mut e.search)
}

fn chooser_field(s: &mut State) -> Option<&mut TextEdit> {
    s.saved.chooser.as_mut().map(|c| &mut c.search)
}

// ---------------------------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------------------------

/// The build's own name, or its keystone and first item.
fn title(dd: Option<&DDragonData>, b: &SavedBuild) -> String {
    if !b.name.is_empty() {
        return b.name.clone();
    }
    let parts: Vec<String> = dd
        .map(|dd| {
            let keystone = b.runes.main[0].map(|id| dd.rune_name(id));
            let item = b.items.first().map(|&id| dd.item_name(id));
            keystone.into_iter().chain(item).collect()
        })
        .unwrap_or_default();
    if parts.is_empty() { format!("{} build", b.champion.name) } else { parts.join(", ") }
}

/// Fills the window and scrolls inside it, so dialogs and the editor's bar stay put.
pub fn view(c: &Ctx) -> El {
    let saved = &c.s.saved;
    let mut root = el().key("saved").w_full().h(c.h);
    root = match &saved.editor {
        Some(e) => {
            let key = &e.build.champion.key;
            let tint = c.s.assets.champion_centered_splash(key).and_then(|_| c.s.assets.tint(key));
            editor(&Ctx { s: c.s, p: palette(tint), w: c.w, h: c.h }, e, root)
        }
        None => root.child(scroller("saved-list", c.page(list(c))).h_full()),
    };
    if let Some(chooser) = &saved.chooser {
        root = root.child(chooser_dialog(c, chooser));
    }
    if saved.leaving {
        root = root.child(leave_dialog(c));
    }
    root
}

fn scroller(key: &str, content: El) -> El {
    col()
        .key(key)
        .w_full()
        .scroll(ScrollSpec { stick_bottom: false })
        .child(content)
        .transition(Transition::none())
}

fn search_box(field: El, p: &Palette) -> El {
    row()
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .radius(10.0)
        .fill(Color::srgba(0xFFFFFF0D))
        .child(ui_icon_el(&icons::SEARCH, 14.0, p.muted))
        .child(field.color(p.text).grow(1.0).shrink())
}

fn list(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let page = col().w_full().pt(TITLEBAR_H + 36.0).pb(48.0).gap(16.0);
    match &s.saved.shelf {
        // The file opens in a blink, so a loading message would only flash.
        Shelf::Unopened | Shelf::Loading => return page,
        Shelf::Broken(why) => {
            let retry = button("saved-reload", Some(&icons::REFRESH), "Try again", p, ensure_loaded);
            return page.child(empty_state("Couldn't open your saved builds", why, Some(retry), p));
        }
        Shelf::Ready => {}
    }
    let library = &s.saved.library;
    let page = page.child(list_header(c)).children(notices(c));
    let groups = groups(s);
    let body = if !groups.is_empty() {
        col().key("groups").w_full().gap(14.0).children(groups.values().map(|builds| group(c, builds)))
    } else if library.live().next().is_some() {
        empty_state("No saved build matches", "Search by champion, role, name or note.", None, p)
    } else {
        let new = primary_button("saved-first", Some(&PLUS), "New build", p, |s: &mut State| {
            open_chooser(s, Purpose::NewBuild);
        });
        let body = "Press Save on any champion's build, or make one of your own.";
        col()
            .w_full()
            .child(empty_state("No saved builds yet", body, Some(new), p))
            .children(s.account.email().is_none().then(|| {
                let message = "Have builds saved on coachless.gg? Sign in to copy them here.";
                notice(message, Some(unlock_button(c, "saved-sign-in")), p)
            }))
    };
    page.child(body).children(deleted_section(c))
}

fn list_header(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let field = text_input(&s.saved.search, ty::LABEL)
        .key("saved-search")
        .label("Search your builds")
        .placeholder("Search your builds", p.faint)
        .single_line()
        .on_edit(|s: &mut State| &mut s.saved.search);
    let has_builds = s.saved.library.live().next().is_some();
    let fetch = s.account.email().is_some().then(|| {
        let label = if s.saved.fetching { "Importing" } else { "Import from Coachless" };
        button("saved-account", None, label, p, fetch_account).shrink_by(0.0).disabled(s.saved.fetching)
    });
    let new = has_builds.then(|| {
        primary_button("saved-new", Some(&PLUS), "New build", p, |s: &mut State| {
            open_chooser(s, Purpose::NewBuild);
        })
        .shrink_by(0.0)
    });
    row()
        .key("saved-header")
        .w_full()
        .items_center()
        .gap(10.0)
        .child(text("My builds").font(ty::TITLE).color(p.text))
        .child(el().grow(1.0))
        .children(has_builds.then(|| search_box(field, p).w(220.0)))
        .children(fetch)
        .children(new)
}

fn notices(c: &Ctx) -> Vec<El> {
    let (s, p) = (c.s, &c.p);
    let mut out = Vec::new();
    if let Some(error) = &s.saved.save_error {
        let retry = button("saved-retry", Some(&icons::REFRESH), "Try again", p, |s: &mut State| {
            persist(s, Some("Your builds are saved.".into()));
        })
        .shrink_by(0.0);
        out.push(notice(error, Some(retry), p).key("saved-error"));
    }
    if let Some(warning) = &s.saved.warning {
        let close = icon_button("saved-warning-close", &icons::CLOSE, "Dismiss", p, |s: &mut State| {
            s.saved.warning = None;
        });
        out.push(notice(warning, Some(close.shrink_by(0.0)), p).key("saved-warning"));
    }
    if let Some(draft) = &s.saved.library.draft {
        let message = format!(
            "You have unsaved changes to {}, {}.",
            draft.champion.name,
            title(s.dd.as_deref(), draft)
        );
        let actions = row()
            .gap(8.0)
            .shrink_by(0.0)
            .child(button("draft-discard", None, "Discard", p, discard_draft))
            .child(button("draft-resume", None, "Continue", p, resume_draft));
        out.push(notice(&message, Some(actions), p).key("saved-draft"));
    }
    out
}

/// Builds to list, by champion name. A build deleted on this visit keeps its row.
fn groups(s: &State) -> BTreeMap<&str, Vec<&SavedBuild>> {
    let query = s.saved.search.text.to_lowercase();
    let mut out: BTreeMap<&str, Vec<&SavedBuild>> = BTreeMap::new();
    for b in &s.saved.library.builds {
        let listed = b.deleted.is_none() || s.saved.just_deleted.contains(&b.id);
        if listed && matches(s.dd.as_deref(), b, &query) {
            out.entry(&b.champion.name).or_default().push(b);
        }
    }
    out
}

fn matches(dd: Option<&DDragonData>, b: &SavedBuild, query: &str) -> bool {
    if query.trim().is_empty() {
        return true;
    }
    let vs = b.matchup.as_ref().map_or("", |m| m.name.as_str());
    let words = format!("{} {} {vs} {} {}", b.champion.name, b.role.label(), title(dd, b), b.note).to_lowercase();
    query.split_whitespace().all(|word| words.contains(word))
}

fn group(c: &Ctx, builds: &[&SavedBuild]) -> El {
    let p = &c.p;
    let Some(champion) = builds.first().map(|b| &b.champion) else {
        return el();
    };
    let art_h = (36.0 + ROW_H * builds.len() as f32).clamp(112.0, 210.0);
    let art = c
        .loading_art(&champion.key, &champion.name, if c.compact() { 88.0 } else { 108.0 }, art_h, 14.0)
        .shrink_by(0.0);
    let live = builds.iter().filter(|b| b.deleted.is_none()).count();
    let head = row()
        .h(32.0)
        .px(10.0)
        .gap(9.0)
        .items_center()
        .child(heading(&champion.name, p))
        .children((live > 1).then(|| text(count(live)).font(ty::LABEL).color(p.faint)));
    let rows = builds
        .iter()
        .map(|b| if b.deleted.is_some() { deleted_row(c, b) } else { build_row(c, b) });
    panel(p).key(format!("group-{}", champion.id)).padding(14.0).child(
        row()
            .w_full()
            .items_start()
            .gap(if c.compact() { 10.0 } else { 14.0 })
            .child(art)
            .child(col().grow(1.0).min_w(0.0).gap(2.0).child(head).children(rows)),
    )
}

/// An empty square where an item, rune or spell will go.
fn blank(size: f32, radius: f32) -> El {
    el().size(size, size).shrink_by(0.0).radius(radius).fill(Color::srgba(0xFFFFFF0A))
}

fn item_or_blank(c: &Ctx, id: Option<i64>, size: f32) -> El {
    match (id, &c.s.dd) {
        (Some(id), Some(dd)) => {
            let name = dd.item_name(id);
            c.item(id, &name, size).help(name)
        }
        (Some(id), None) => c.item(id, "", size),
        (None, _) => blank(size, size * 0.24),
    }
}

fn spell_or_blank(c: &Ctx, id: Option<i64>, size: f32) -> El {
    match (id, &c.s.dd) {
        (Some(id), Some(dd)) => c.spell(&dd.spell_key(id), &dd.spell_name(id), size),
        _ => blank(size, size * 0.24),
    }
}

fn build_row(c: &Ctx, b: &SavedBuild) -> El {
    let (s, p, id) = (c.s, &c.p, b.id);
    let dd = s.dd.as_deref();
    let small = c.compact();
    let name = title(dd, b);
    let mut about = b.role.label().to_string();
    if let Some(vs) = &b.matchup {
        about += &format!(" vs {}", vs.name);
    }
    if !b.note.is_empty() {
        about += &format!(". {}", b.note);
    }
    let heading = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(3.0)
        .child(text(&name).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(&name))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .items_center()
                .child(role_icon_el(b.role, 12.0, p.faint).shrink_by(0.0))
                .child(text(&about).font(ty::LABEL).color(p.muted).truncate().help_when_truncated(&about).shrink()),
        );

    let keystone = match (dd, b.runes.main[0]) {
        (Some(dd), Some(id)) => {
            let name = dd.rune_name(id);
            c.rune(&dd.rune_icon(id), &name, 32.0).help(name)
        }
        _ => blank(32.0, 16.0),
    };
    let secondary = match dd.and_then(|dd| dd.tree(b.runes.secondary?)) {
        Some(tree) => c.rune(&tree.icon, &tree.name, 18.0).help(&tree.name),
        None => blank(18.0, 9.0),
    };
    let size = if small { 25.0 } else { 28.0 };
    let icons_row = |gap: f32| row().gap(gap).items_center().shrink_by(0.0);
    let runes = icons_row(5.0).child(keystone).child(secondary);
    let spells = icons_row(3.0).children(b.spells.map(|id| spell_or_blank(c, id, 23.0)));
    let items = icons_row(3.0)
        .child(item_or_blank(c, b.starter, size))
        .child(el().w(4.0))
        .children((0..MAX_ITEMS).map(|i| item_or_blank(c, b.at(Place::Item(i)), size)))
        .child(el().w(4.0))
        .child(item_or_blank(c, b.boots, size));

    let main = pressable(
        row()
            .key(format!("saved-{id}"))
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(ROW_H - 6.0)
            .px(10.0)
            .gap(if small { 14.0 } else { 20.0 })
            .items_center()
            .radius(12.0),
        p,
        move |s: &mut State| edit_saved(s, id),
    )
    .press_scale(1.0)
    .label(format!("Edit {name}, {} {}", b.champion.name, b.role.label()))
    .child(heading)
    .child(runes)
    .child(spells)
    .child(items);

    let busy = s.saved.importing.is_some() || s.importing;
    let send = move |s: &mut State| import_saved(s, id);
    let import = if small {
        icon_button(&format!("send-{id}"), &icons::DOWNLOAD, "Import to League", p, send)
    } else {
        let label = if s.saved.importing == Some(id) { "Importing" } else { "Import to League" };
        button(&format!("send-{id}"), Some(&icons::DOWNLOAD), label, p, send).shrink_by(0.0)
    };
    let actions = row()
        .gap(2.0)
        .items_center()
        .shrink_by(0.0)
        .child(import.disabled(busy))
        .child(icon_button(&format!("live-{id}"), &CHART, "Open live stats", p, move |s: &mut State| open_live(s, id)))
        .child(icon_button(&format!("copy-{id}"), &COPY, "Duplicate", p, move |s: &mut State| duplicate(s, id)))
        .child(icon_button(&format!("delete-{id}"), &TRASH, "Delete", p, move |s: &mut State| delete(s, id)));
    row()
        .key(format!("saved-row-{id}"))
        .w_full()
        .h(ROW_H)
        .gap(8.0)
        .items_center()
        .transition(Transition::none())
        .child(main)
        .child(actions)
}

/// Stands in for a row that was just deleted, so nothing jumps and the undo is where it was.
fn deleted_row(c: &Ctx, b: &SavedBuild) -> El {
    let (p, id) = (&c.p, b.id);
    row()
        .key(format!("deleted-row-{id}"))
        .w_full()
        .h(ROW_H)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .transition(Transition::none())
        .child(
            text(format!("Deleted {}", title(c.s.dd.as_deref(), b)))
                .font(ty::BODY)
                .color(p.faint)
                .truncate()
                .shrink(),
        )
        .child(quiet_button(&format!("undo-{id}"), None, "Undo", p, move |s: &mut State| restore(s, id)))
}

fn deleted_section(c: &Ctx) -> Option<El> {
    let (s, p) = (c.s, &c.p);
    let mut deleted: Vec<&SavedBuild> = s
        .saved
        .library
        .builds
        .iter()
        .filter(|b| b.deleted.is_some() && !s.saved.just_deleted.contains(&b.id))
        .collect();
    if deleted.is_empty() {
        return None;
    }
    deleted.sort_by_key(|b| std::cmp::Reverse(b.deleted));
    let open = s.saved.show_deleted;
    let toggle = quiet_button(
        "saved-deleted",
        None,
        &format!("{} recently deleted, {}", if open { "Hide" } else { "Show" }, deleted.len()),
        p,
        |s: &mut State| s.saved.show_deleted = !s.saved.show_deleted,
    )
    .expanded(open);
    let rows = open.then(|| {
        panel(p).padding(12.0).children(deleted.into_iter().map(|b| {
            let id = b.id;
            row()
                .key(format!("trash-{id}"))
                .w_full()
                .h(44.0)
                .px(8.0)
                .gap(12.0)
                .items_center()
                .child(c.portrait(&b.champion.key, &b.champion.name, 28.0))
                .child(text(&b.champion.name).font(ty::BODY_STRONG).color(p.muted).shrink_by(0.0))
                .child(
                    text(title(s.dd.as_deref(), b)).font(ty::LABEL).color(p.faint).truncate().grow(1.0).shrink(),
                )
                .child(quiet_button(&format!("restore-{id}"), None, "Restore", p, move |s: &mut State| restore(s, id)))
        }))
    });
    Some(col().key("recently-deleted").w_full().pt(8.0).gap(8.0).items_start().child(toggle).children(rows))
}

// ---------------------------------------------------------------------------------------------
// Editor
// ---------------------------------------------------------------------------------------------

fn editor(c: &Ctx, e: &Editor, root: El) -> El {
    let p = &c.p;
    let changes = e.changes().is_some();
    let bar = row()
        .key("editor-bar")
        .w_full()
        .h(56.0)
        .gap(12.0)
        .items_center()
        .child(button("editor-back", Some(&BACK), "My builds", p, leave).shrink_by(0.0))
        .child(el().grow(1.0))
        .children(changes.then(|| text("Unsaved changes").font(ty::LABEL).color(p.muted)))
        .child(primary_button("editor-done", Some(&icons::CHECK), "Done", p, finish).shrink_by(0.0));
    let columns = el()
        .key("editor-columns")
        .w_full()
        .grid_columns(&[GridTrack::minmax(GridTrack::fixed(0.0), GridTrack::fr(1.0)), GridTrack::fixed(360.0)])
        .gap(16.0)
        .items_start()
        .child(col().gap(16.0).child(items_panel(c, e)).child(spells_panel(c, e)))
        .child(runes_panel(c, &e.build.runes));
    let content = col().w_full().pt(20.0).pb(48.0).gap(24.0).child(identity(c, e)).child(columns);
    root.child(c.splash(&e.build.champion.key, 380.0, 0.5)).child(
        col()
            .w_full()
            .h_full()
            .pt(TITLEBAR_H)
            .child(c.page(bar).shrink_by(0.0))
            .child(
                scroller("saved-editor", c.page(content))
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll_edge_fade(20.0),
            ),
    )
}

fn identity(c: &Ctx, e: &Editor) -> El {
    let (s, p, b) = (c.s, &c.p, &e.build);
    let unnamed = SavedBuild { name: String::new(), ..b.clone() };
    let name = text_input(&e.name, ty::TITLE)
        .key("build-name")
        .label("Build name")
        .placeholder(title(s.dd.as_deref(), &unnamed), p.muted)
        .single_line()
        .max_len(60)
        .color(p.text)
        .w_full()
        .on_edit_opt(name_field);
    let note = text_input(&e.note, ty::BODY)
        .key("build-note")
        .label("Note")
        .placeholder("Add a note, such as when to pick this", p.faint)
        .single_line()
        .max_len(240)
        .color(p.text)
        .w_full()
        .on_edit_opt(note_field);
    let portrait = pressable(el().key("editor-champion").radius(20.0).shrink_by(0.0), p, |s: &mut State| {
        open_chooser(s, Purpose::Champion);
    })
    .label(format!("{}. Change champion", b.champion.name))
    .help("Change champion")
    .child(c.portrait(&b.champion.key, &b.champion.name, 84.0));
    row()
        .key("identity")
        .w_full()
        .gap(20.0)
        .items_center()
        .child(portrait)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .max_w(560.0)
                .gap(2.0)
                .child(name)
                .child(note),
        )
        .child(el().grow(1.0))
        .child(
            col()
                .items_end()
                .gap(8.0)
                .shrink_by(0.0)
                .child(c.role_control("editor-role", &Role::ALL_PLAYABLE, b.role, set_build_role))
                .child(matchup(c, b)),
        )
}

fn matchup(c: &Ctx, b: &SavedBuild) -> El {
    let p = &c.p;
    let mut chip = row()
        .key("editor-matchup")
        .h(36.0)
        .px(if b.matchup.is_some() { 6.0 } else { 12.0 })
        .gap(8.0)
        .items_center()
        .radius(11.0)
        .fill(Color::srgba(0xFFFFFF0D));
    chip = match &b.matchup {
        Some(vs) => chip
            .child(c.portrait(&vs.key, &vs.name, 26.0))
            .child(el().pr(6.0).child(text(format!("vs {}", vs.name)).font(ty::LABEL_STRONG).color(p.text))),
        None => chip
            .child(ui_icon_el(&icons::SWORDS, 14.0, p.muted))
            .child(text("Add matchup").font(ty::LABEL_STRONG).color(p.muted)),
    };
    row()
        .gap(4.0)
        .items_center()
        .child(pressable(chip, p, |s: &mut State| open_chooser(s, Purpose::Matchup)))
        .children(b.matchup.is_some().then(|| {
            icon_button("editor-matchup-clear", &icons::CLOSE, "Clear matchup", p, |s: &mut State| {
                change_context(s, |b| b.matchup = None);
            })
        }))
}

/// Payload of an item dragged to another position.
struct DraggedItem(usize);

fn items_panel(c: &Ctx, e: &Editor) -> El {
    let (p, b) = (&c.p, &e.build);
    let mut actions = row().h(32.0).gap(2.0).items_center();
    if b.at(e.target).is_some() {
        if let Place::Item(i) = e.target {
            let last = b.items.len() - 1;
            actions = actions
                .children((i > 0).then(|| {
                    icon_button("item-earlier", &BACK, "Buy earlier", p, move |s: &mut State| move_item(s, i, i - 1))
                }))
                .children((i < last).then(|| {
                    icon_button("item-later", &FORWARD, "Buy later", p, move |s: &mut State| move_item(s, i, i + 1))
                }));
        }
        actions = actions.child(icon_button("item-remove", &TRASH, "Remove item", p, clear_target));
    }
    panel(p)
        .gap(14.0)
        .child(row().w_full().items_center().justify_between().child(heading("Items", p)).child(actions))
        .child(
            el().w_full()
                .equal_columns(Place::ORDER.len())
                .children(Place::ORDER.iter().map(|&place| item_tile(c, e, place))),
        )
        .child(el().w_full().h(1.0).fill(p.line))
        .child(finder(c, e))
}

fn item_tile(c: &Ctx, e: &Editor, place: Place) -> El {
    const SIZE: f32 = 42.0;
    let p = &c.p;
    let id = e.build.at(place);
    let on = e.target == place;
    let icon = match id {
        Some(_) => item_or_blank(c, id, SIZE),
        None => blank(SIZE, SIZE * 0.24).center().child(ui_icon_el(&PLUS, 14.0, p.faint)),
    };
    let stat = e.stat(place);
    let icon = match stat {
        Some(stat) => icon.help(describe(stat)),
        None => icon,
    };
    let name = id.zip(c.s.dd.as_ref()).map_or_else(|| "empty".into(), |(id, dd)| dd.item_name(id));
    let mut tile = pressable(
        col().key(format!("place-{}", place.label())).w_full().min_w(0.0).py(6.0).gap(5.0).items_center().radius(12.0),
        p,
        move |s: &mut State| aim(s, place),
    )
    .checked(on)
    .label(format!("{}, {name}", place.label()))
    .child(text(place.label()).font(ty::SMALL).color(if on { p.text } else { p.muted }).truncate())
    .child(ringed(icon, SIZE, SIZE * 0.24, if on { p.tint } else { Color::TRANSPARENT }))
    .child(
        // Always the same height, so tiles don't move when numbers arrive.
        el().h(16.0)
            .center()
            .children(stat.map(|s| text(wpa(s.wpa)).font(ty::NUM_SMALL).color(wpa_color(s.wpa, p)))),
    );
    if let Place::Item(to) = place {
        tile = tile.on_payload_drop_as(move |s: &mut State, dragged: &DraggedItem, _, _| {
            move_item(s, dragged.0, to);
        });
        if id.is_some() {
            tile = tile.drag_payload(DraggedItem(to));
        }
    }
    tile
}

struct Offer<'a> {
    id: i64,
    name: &'a str,
    stat: Option<&'a Stat>,
}

/// Items to add in the chosen place: everything with enough games, then whatever else matches.
fn offers<'a>(s: &'a State, e: &'a Editor) -> Vec<Offer<'a>> {
    let query = normalize_name(&e.search.text);
    let wanted = |id: i64, name: &str| !e.build.uses(id) && normalize_name(name).contains(&query);
    let stats = e.stats(e.target);
    let mut out: Vec<Offer> = stats
        .iter()
        .filter(|stat| wanted(stat.id, &stat.name))
        .map(|&stat| Offer { id: stat.id, name: &stat.name, stat: Some(stat) })
        .collect();
    if !query.is_empty() {
        let shop = s.saved.shop.iter().flatten();
        out.extend(
            shop.filter(|i| i.fits(e.target, e.build.role) && wanted(i.id, &i.name))
                .filter(|i| stats.iter().all(|stat| stat.id != i.id))
                .map(|i| Offer { id: i.id, name: &i.name, stat: None }),
        );
    }
    out
}

fn finder(c: &Ctx, e: &Editor) -> El {
    let (s, p) = (c.s, &c.p);
    let field = text_input(&e.search, ty::LABEL)
        .key("item-search")
        .label("Search items")
        .placeholder("Search items", p.faint)
        .single_line()
        .on_edit_opt(item_field)
        .on_submit(|s: &mut State, _| {
            // Return adds the first match, but never an item nobody searched for.
            let first = s
                .saved
                .editor
                .as_ref()
                .filter(|e| !e.search.text.trim().is_empty())
                .and_then(|e| offers(s, e).first().map(|o| o.id));
            if let Some(id) = first {
                add_item(s, id);
            }
        });
    let searching = !e.search.text.trim().is_empty();
    let columns = if c.compact() { 1 } else { 2 };
    let offers = offers(s, e);
    let results = if offers.is_empty() {
        let message = if e.loading {
            "Loading win probability for each item."
        } else if searching && s.saved.shop.is_none() && s.saved.shop_error.is_none() {
            "Loading the item list."
        } else if searching {
            "No item by that name fits here."
        } else if e.report.is_none() {
            "Win probability isn't available. You can still search for items by name."
        } else {
            "Not enough games to compare items here. Search for one by name."
        };
        el().w_full().h(80.0).center().child(text(message).font(ty::BODY).color(p.muted))
    } else {
        el().w_full().equal_columns(columns).gaps(0.0, 16.0).children(
            offers.iter().take(7 * columns).enumerate().map(|(i, offer)| offer_row(c, offer, searching && i == 0)),
        )
    };
    let failed = e.error.as_ref().or(s.saved.shop_error.as_ref()).map(|why| {
        let retry = button("editor-retry", Some(&icons::REFRESH), "Try again", p, load_stats).shrink_by(0.0);
        row()
            .key("editor-error")
            .w_full()
            .gap(12.0)
            .items_center()
            .justify_between()
            .child(text(why).font(ty::BODY).color(p.muted).wrap().shrink())
            .child(retry)
    });
    let locked = matches!(e.report.as_ref().and_then(|r| r.matchup.as_ref()), Some(Pro::Locked)).then(|| {
        row()
            .key("editor-locked")
            .w_full()
            .gap(12.0)
            .items_center()
            .justify_between()
            .child(
                text("Matchup numbers need Coachless Pro. These are against everyone.")
                    .font(ty::LABEL)
                    .color(p.muted)
                    .wrap()
                    .shrink(),
            )
            .child(unlock_button(c, "editor-unlock").shrink_by(0.0))
    });
    col()
        .w_full()
        .gap(12.0)
        .child(
            row()
                .w_full()
                .gap(16.0)
                .items_center()
                .child(search_box(field, p).w(220.0).shrink_by(0.0))
                .child(
                    text(context(s, e))
                        .font(ty::LABEL)
                        .color(p.muted)
                        .truncate()
                        .help_when_truncated(context(s, e))
                        .grow(1.0)
                        .shrink(),
                )
                .child(text("WPA, games").font(ty::LABEL).color(p.faint).help("Win probability added, and the games it comes from").shrink_by(0.0)),
        )
        .children(locked)
        .children(failed)
        .child(results)
}

/// Exactly which games the numbers come from.
fn context(s: &State, e: &Editor) -> String {
    let Some(report) = &e.report else {
        return String::new();
    };
    let against = match (&report.vs, &report.matchup) {
        (Some(vs), Some(Pro::Ready(()))) => format!(" against {vs}"),
        _ => String::new(),
    };
    format!(
        "{} {}{against}, {}, patch {}",
        report.champion,
        report.role.label().to_lowercase(),
        s.rank.label(),
        report.patch
    )
}

fn offer_row(c: &Ctx, offer: &Offer, first: bool) -> El {
    let (p, id) = (&c.p, offer.id);
    let value = offer.stat.and_then(|s| s.wpa);
    let sample = offer.stat.map(|s| games(s.games)).unwrap_or_default();
    pressable(
        row()
            .key(format!("offer-{id}"))
            .w_full()
            .min_w(0.0)
            .h(40.0)
            .px(8.0)
            .gap(10.0)
            .items_center()
            .radius(10.0)
            .fill(if first { Color::srgba(0xFFFFFF12) } else { Color::TRANSPARENT }),
        p,
        move |s: &mut State| add_item(s, id),
    )
    .press_scale(1.0)
    .label(format!("Add {}", offer.name))
    .transition(Transition::none())
    .child(c.item(id, offer.name, 28.0))
    .child(
        text(offer.name)
            .font(ty::LABEL)
            .color(p.text)
            .truncate()
            .help_when_truncated(offer.name)
            .grow(1.0)
            .shrink(),
    )
    .child(
        row()
            .w(42.0)
            .shrink_by(0.0)
            .justify_end()
            .child(text(wpa(value)).font(ty::NUM).color(wpa_color(value, p))),
    )
    .child(
        row()
            .w(38.0)
            .shrink_by(0.0)
            .justify_end()
            .child(text(sample).font(ty::NUM_SMALL).color(p.faint)),
    )
}

fn spells_panel(c: &Ctx, e: &Editor) -> El {
    let (s, p) = (c.s, &c.p);
    let picked = e.build.spells;
    let full = picked.iter().all(Option::is_some);
    let result = e.report.as_ref().and_then(|r| {
        r.spell_duos
            .iter()
            .find(|d| full && d.spell_ids.len() == 2 && d.spell_ids.iter().all(|&id| picked.contains(&Some(id))))
    });
    let options = s.dd.iter().flat_map(|dd| {
        SPELLS.map(|id| {
            let name = dd.spell_name(id);
            let on = picked.contains(&Some(id));
            let icon = c.spell(&dd.spell_key(id), &name, 28.0);
            pressable(el().key(format!("spell-{id}")).size(34.0, 34.0).radius(10.0).center(), p, move |s: &mut State| {
                if let Some(e) = &mut s.saved.editor {
                    e.build.toggle_spell(id);
                }
            })
            .checked(on)
            .label(name)
            .border(1.5, if on { p.tint } else { Color::TRANSPARENT })
            .child(icon.opacity(if on || !full { 1.0 } else { 0.5 }))
        })
    });
    panel(p)
        .gap(14.0)
        .child(
            row()
                .w_full()
                .items_baseline()
                .justify_between()
                .child(heading("Summoner spells", p))
                .children(result.map(|duo| {
                    row()
                        .gap(8.0)
                        .items_baseline()
                        .child(text(wpa(duo.wpa)).font(ty::NUM).color(wpa_color(duo.wpa, p)))
                        .child(text(format!("in {} games", games(duo.games))).font(ty::NUM_SMALL).color(p.faint))
                })),
        )
        .child(
            row()
                .w_full()
                .gap(20.0)
                .items_center()
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .shrink_by(0.0)
                        .children(picked.map(|id| spell_or_blank(c, id, 36.0)))
                        .children(full.then(|| {
                            icon_button("spell-swap", &icons::SHUFFLE, "Swap which key each spell is on", p, swap_spells)
                        })),
                )
                .child(row().flex_wrap().gap(3.0).shrink().children(options)),
        )
}

fn runes_panel(c: &Ctx, page: &RunePage) -> El {
    let p = &c.p;
    let left = page.remaining();
    let status = if left == 0 { "Ready to import".into() } else { format!("{left} left to pick") };
    let out = panel(p).gap(14.0).child(
        row()
            .w_full()
            .items_baseline()
            .justify_between()
            .child(heading("Runes", p))
            .child(text(status).font(ty::LABEL).color(p.muted)),
    );
    let Some(dd) = &c.s.dd else {
        return out.child(text("Runes are still loading.").font(ty::BODY).color(p.muted));
    };

    let primary = tree_row(c, &dd.rune_trees, page.primary, None, "primary", |page, id| page.set_primary(id));
    let secondary = tree_row(c, &dd.rune_trees, page.secondary, page.primary, "secondary", |page, id| {
        page.set_secondary(id);
    });
    let mut main_rows = col().w_full().gap(8.0);
    if let Some(tree) = page.primary.and_then(|id| dd.tree(id)) {
        for (i, runes) in tree.rows.iter().enumerate() {
            let size = if i == 0 { 38.0 } else { 30.0 };
            let options = runes.iter().map(|r| (r.id, r.icon.as_str(), r.name.as_str()));
            let picked = page.main.get(i).copied().flatten();
            main_rows = main_rows.child(rune_row(c, options, picked, picked.is_none(), size, |id| {
                move |s: &mut State| edit_runes(s, |page, trees| page.pick_main(trees, id))
            }));
        }
    }
    let mut minor_rows = col().w_full().gap(6.0);
    if let Some(tree) = page.secondary.and_then(|id| dd.tree(id)) {
        for runes in tree.rows.iter().skip(1) {
            let options = runes.iter().map(|r| (r.id, r.icon.as_str(), r.name.as_str()));
            let picked = page.minor.into_iter().flatten().find(|id| runes.iter().any(|r| r.id == *id));
            let open = picked.is_none() && page.minor.contains(&None);
            minor_rows = minor_rows.child(rune_row(c, options, picked, open, 30.0, |id| {
                move |s: &mut State| edit_runes(s, |page, trees| page.pick_minor(trees, id))
            }));
        }
    }
    let mut shard_rows = col().w_full().pt(14.0).gap(4.0).border_sides([1.0, 0.0, 0.0, 0.0], p.line);
    for (row, ids) in SHARD_ROWS.iter().enumerate() {
        let shards = ids.map(|id| (id, dd.rune_icon(id), dd.rune_name(id)));
        let options = shards.iter().map(|(id, icon, name)| (*id, icon.as_str(), name.as_str()));
        let picked = page.shards[row];
        shard_rows = shard_rows.child(
            rune_row(c, options, picked, picked.is_none(), 22.0, |id| {
                move |s: &mut State| edit_runes(s, |page, _| page.pick_shard(row, id))
            })
            .key(format!("shards-{row}")),
        );
    }
    out.child(primary)
        .children(page.primary.is_some().then_some(main_rows))
        .child(col().w_full().pt(14.0).border_sides([1.0, 0.0, 0.0, 0.0], p.line).child(secondary))
        .children(page.secondary.is_some().then_some(minor_rows))
        .child(shard_rows)
}

/// Every tree as an icon, without the one the other half of the page already uses.
fn tree_row(
    c: &Ctx,
    trees: &[RuneTree],
    picked: Option<i64>,
    taken: Option<i64>,
    group: &str,
    pick: fn(&mut RunePage, i64),
) -> El {
    let p = &c.p;
    let name = trees.iter().find(|t| Some(t.id) == picked).map(|t| t.name.as_str());
    let icons = trees.iter().filter(|t| Some(t.id) != taken).map(|t| {
        let (id, on) = (t.id, Some(t.id) == picked);
        let icon = c.rune(&t.icon, &t.name, 20.0);
        pressable(el().key(format!("{group}-{id}")).size(34.0, 34.0).radius(10.0).center(), p, move |s: &mut State| {
            edit_runes(s, |page, _| pick(page, id));
        })
        .checked(on)
        .label(&t.name)
        .help(&t.name)
        .fill(if on { p.raised } else { Color::TRANSPARENT })
        .child(if on || picked.is_none() { icon } else { icon.grayscale(1.0).opacity(0.5) })
    });
    let hint = if taken.is_some() { "Second tree" } else { "Main tree" };
    row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(row().w(186.0).shrink_by(0.0).gap(3.0).items_center().children(icons))
        .child(match name {
            Some(name) => text(name).font(ty::HEADING).color(p.text).truncate().shrink(),
            None => text(hint).font(ty::LABEL).color(p.muted).truncate().shrink(),
        })
}

/// One row of the page: the chosen rune lit and named. `open` rows still need a choice, so their
/// runes stay in colour.
fn rune_row<'a, F: Fn(&mut State) + 'static>(
    c: &Ctx,
    options: impl Iterator<Item = (i64, &'a str, &'a str)>,
    picked: Option<i64>,
    open: bool,
    size: f32,
    pick: impl Fn(i64) -> F,
) -> El {
    let p = &c.p;
    // Wide enough for the trees with four keystones, so every row's text lines up.
    let mut icons = row().gap(if size > 30.0 { 3.0 } else { 6.0 }).items_center().w(186.0).shrink_by(0.0);
    let mut chosen = None;
    for (id, icon, name) in options {
        let on = picked == Some(id);
        let art = c.rune(icon, name, size);
        let cell = pressable(
            el().key(format!("rune-{id}")).size(size + 6.0, size + 6.0).radius(size).center(),
            p,
            pick(id),
        )
        .checked(on)
        .label(name)
        .help(name);
        icons = icons.child(if on {
            chosen = Some(name);
            cell.fill(p.raised).border(1.5, p.tint).child(art)
        } else if open {
            cell.child(art.opacity(0.85))
        } else {
            cell.child(art.grayscale(1.0).opacity(0.42))
        });
    }
    row().w_full().gap(10.0).items_center().child(icons).children(chosen.map(|name| {
        text(name).font(ty::LABEL).color(p.text).truncate().help_when_truncated(name).grow(1.0).shrink()
    }))
}

// ---------------------------------------------------------------------------------------------
// Dialogs
// ---------------------------------------------------------------------------------------------

fn leave_dialog(c: &Ctx) -> El {
    let p = &c.p;
    let content = col()
        .padding(26.0)
        .gap(8.0)
        .child(text("Keep your changes?").font(ty::TITLE).color(p.text))
        .child(text("Discarding them can't be undone.").font(ty::BODY).color(p.muted).wrap())
        .child(
            row()
                .w_full()
                .pt(14.0)
                .gap(8.0)
                .justify_end()
                .child(button("leave-discard", None, "Discard", p, discard_draft))
                .child(primary_button("leave-keep", None, "Keep changes", p, finish).autofocus()),
        );
    dialog("saved-leaving", 400.0, p, |s| s.saved.leaving = false, content)
}

fn found<'a>(s: &'a State, chooser: &Chooser) -> Vec<&'a ChampMeta> {
    s.dd.as_ref().map(|dd| dd.search_champions(&chooser.search.text, None)).unwrap_or_default()
}

fn to_champ(meta: &ChampMeta) -> Champ {
    Champ { id: meta.id, name: meta.name.clone(), key: meta.key.clone() }
}

/// Champion search for the editor. It works like the main picker, which always opens a build page.
fn chooser_dialog(c: &Ctx, chooser: &Chooser) -> El {
    let (s, p) = (c.s, &c.p);
    let found = found(s, chooser);
    let cursor = chooser.cursor.min(found.len().saturating_sub(1));
    let prompt = match chooser.purpose {
        Purpose::NewBuild => "Who is this build for?",
        Purpose::Champion => "Find a champion",
        Purpose::Matchup => "Who is it against?",
    };
    let search = row()
        .w_full()
        .h(60.0)
        .px(22.0)
        .gap(12.0)
        .items_center()
        .child(ui_icon_el(&icons::SEARCH, 18.0, p.muted))
        .child(
            text_input(&chooser.search, ty::HEADING)
                .key("chooser-search")
                .label("Search champions")
                .placeholder(prompt, p.faint)
                .single_line()
                .color(p.text)
                .grow(1.0)
                .shrink()
                .autofocus()
                .on_edit_opt(chooser_field)
                .on_input_change(|s: &mut State, _| {
                    if let Some(chooser) = &mut s.saved.chooser {
                        chooser.cursor = 0;
                    }
                })
                .on_input_key(chooser_key),
        )
        .child(text("Esc").font(ty::LABEL).color(p.faint));
    let results = if found.is_empty() {
        let message = if s.dd.is_none() { "Champions are still loading." } else { "No champion by that name." };
        el().w_full().py(80.0).center().child(text(message).font(ty::BODY).color(p.muted))
    } else {
        el().w_full().equal_columns(CHOOSER_COLUMNS).gap(4.0).children(found.iter().enumerate().map(|(i, meta)| {
            let on = i == cursor;
            let champion = to_champ(meta);
            pressable(
                col()
                    .key(format!("choose-{}", meta.key))
                    .w_full()
                    .min_w(0.0)
                    .py(9.0)
                    .gap(7.0)
                    .items_center()
                    .radius(14.0)
                    .fill(if on { Color::srgba(0xFFFFFF17) } else { Color::TRANSPARENT }),
                p,
                move |s: &mut State| choose(s, champion.clone()),
            )
            .label(&meta.name)
            .child(c.portrait(&meta.key, &meta.name, 54.0))
            .child(text(&meta.name).font(ty::SMALL).color(if on { p.text } else { p.muted }).truncate())
        }))
    };
    let content = col()
        .h_full()
        .max_h(580.0)
        .child(search)
        .child(el().w_full().h(1.0).fill(p.line))
        .child(
            scroller("chooser-results", results)
                .grow(1.0)
                .min_h(0.0)
                .px(16.0)
                .py(12.0)
                .scroll_edge_fade(20.0),
        );
    dialog("saved-chooser", 820.0, p, |s| s.saved.chooser = None, content)
}

fn chooser_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(chooser) = &s.saved.chooser else { return false };
    let found = found(s, chooser);
    let Some(last) = found.len().checked_sub(1) else { return false };
    let at = chooser.cursor.min(last);
    // Left and right belong to the caret until there is nothing left to edit.
    let empty = chooser.search.text.is_empty();
    let to = match ev.key {
        Key::Down => (at + CHOOSER_COLUMNS).min(last),
        Key::Up => at.saturating_sub(CHOOSER_COLUMNS),
        Key::Right if empty => (at + 1).min(last),
        Key::Left if empty => at.saturating_sub(1),
        Key::Enter => {
            let champion = to_champ(found[at]);
            tx.instant();
            choose(s, champion);
            return true;
        }
        _ => return false,
    };
    let key = format!("choose-{}", found[to].key);
    if let Some(chooser) = &mut s.saved.chooser {
        chooser.cursor = to;
    }
    tx.instant();
    tx.scroll_into_view(key);
    true
}

// ---------------------------------------------------------------------------------------------
// Scenes
// ---------------------------------------------------------------------------------------------

pub fn scene_list(s: &mut State) {
    scenes::base(s, Tab::Saved);
    let dd = scenes::demo_metadata();
    let champ = |name: &str| {
        let (id, name) = dd.resolve_champion(name)?;
        Some(Champ { id, key: dd.champ_key(id), name })
    };
    let (jax, kog) = (scenes::jax_report(), scenes::report("kogmaw_bot", "Kog'Maw", Role::Bot));
    let saved = |report: &BuildReport, i: usize| SavedBuild::from_report(&dd, report, &report.builds[i]);
    let builds = [
        SavedBuild { matchup: champ("Draven"), note: "Play safe until the second item".into(), ..saved(&kog, 0) },
        saved(&jax, 3),
        SavedBuild {
            name: "Grasp into tanks".into(),
            matchup: champ("Nautilus"),
            note: "Short trades, then split".into(),
            ..saved(&jax, 1)
        },
        SavedBuild { name: "Default".into(), ..saved(&jax, 0) },
    ];
    s.saved.shelf = Shelf::Ready;
    for build in builds {
        s.saved.library.add(build);
    }
}

pub fn scene_editor(s: &mut State) {
    scene_list(s);
    let parse = |raw: &str| serde_json::from_str::<serde_json::Value>(raw).expect("fixture is valid JSON");
    let dd = scenes::demo_metadata();
    let mut report = scenes::jax_report();
    let starters = parse(include_str!("../fixtures/saved_jax_starter.json"));
    report.slots.insert(0, api::parse_slot(&dd, crate::coachless::Slot::Starter, &starters));
    s.saved.shop = Some(saved::parse_shop(&parse(include_str!("../fixtures/saved_shop.json"))));

    let Some(base) = s.saved.library.live().next().cloned() else { return };
    let mut build = base.clone();
    build.items.truncate(2);
    let mut e = Editor::new(build, Some(base));
    e.target = Place::Item(2);
    e.report = Some(report);
    s.saved.editor = Some(e);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editing() -> State {
        let mut s = State::default();
        scene_editor(&mut s);
        s
    }

    fn editor(s: &State) -> &Editor {
        s.saved.editor.as_ref().unwrap()
    }

    #[test]
    fn saving_twice_says_so_instead_of_repeating() {
        let mut s = State::default();
        scenes::builds(&mut s);
        save_current(&mut s);
        let first = s.toast.as_ref().unwrap().message.clone();
        save_current(&mut s);
        assert_eq!(s.saved.library.live().count(), 1);
        assert_ne!(s.toast.as_ref().unwrap().message, first);
    }

    #[test]
    fn saved_is_said_only_once_the_file_has_it() {
        let mut s = State::default();
        s.saved.revision = 2;
        s.saved.confirmations = vec![(1, "Saved to My builds.".into())];
        // The first write failed, but the second carries the same build.
        assert!(!disk_answered(&mut s, Disk::Saved(1, Err("Disk full.".into()))));
        assert!(s.toast.is_none());
        assert!(disk_answered(&mut s, Disk::Saved(2, Ok(()))));
        let toast = s.toast.take().unwrap();
        assert!(toast.good && toast.message == "Saved to My builds.");

        s.saved.revision = 3;
        s.saved.confirmations = vec![(3, "Changes saved.".into())];
        assert!(disk_answered(&mut s, Disk::Saved(3, Err("Disk full.".into()))));
        assert!(!s.toast.as_ref().unwrap().good && s.saved.save_error.is_some());
        assert!(s.saved.confirmations.is_empty());
    }

    #[test]
    fn quitting_saves_the_open_editor_as_a_draft() {
        let mut s = editing();
        let edited = editor(&s).current();
        let Some(LastSave::Library(library, 1)) = last_save(&mut s) else {
            panic!("the edits are not in the file yet");
        };
        assert_eq!(library.draft, Some(edited));
        // Once they are, quitting has nothing left to do.
        s.saved.written = 1;
        assert_eq!(last_save(&mut s), None);
    }

    #[test]
    fn quitting_saves_a_change_still_being_written() {
        let mut s = State::default();
        scene_list(&mut s);
        assert_eq!(last_save(&mut s), None);
        s.saved.revision = 5;
        s.saved.written = 4;
        assert!(matches!(last_save(&mut s), Some(LastSave::Library(_, 5))));
    }

    #[test]
    fn quitting_while_loading_keeps_waiting_builds() {
        let mut s = editing();
        let build = editor(&s).current();
        s.saved.editor = None;
        for shelf in [Shelf::Loading, Shelf::Broken("Busy.".into())] {
            s.saved.shelf = shelf;
            s.saved.waiting = vec![build.clone()];
            assert_eq!(last_save(&mut s), Some(LastSave::Waiting(vec![build.clone()])));
            s.saved.waiting.clear();
            assert_eq!(last_save(&mut s), None);
        }
    }

    #[test]
    fn leaving_with_changes_asks_first() {
        let mut s = editing();
        let id = editor(&s).build.id;
        leave(&mut s);
        assert!(s.saved.leaving && s.saved.editor.is_some());
        finish(&mut s);
        assert!(!s.saved.leaving && s.saved.editor.is_none());
        assert_eq!(s.saved.library.get(id).unwrap().items.len(), 2);
        // Nothing changed this time, so there is nothing to ask.
        edit_saved(&mut s, id);
        leave(&mut s);
        assert!(!s.saved.leaving && s.saved.editor.is_none());
    }

    #[test]
    fn opening_another_build_keeps_an_older_draft() {
        let mut s = editing();
        let draft = SavedBuild { note: "half done".into(), ..editor(&s).current() };
        s.saved.editor = None;
        s.saved.library.draft = Some(draft);
        let before = s.saved.library.live().count();
        edit_saved(&mut s, 1);
        assert_eq!(s.saved.library.live().count(), before + 1);
        assert!(s.saved.library.live().any(|b| b.note == "half done"));
    }

    #[test]
    fn items_are_offered_by_win_probability_without_repeats() {
        let mut s = editing();
        let e = editor(&s);
        let list = offers(&s, e);
        assert!(list.is_sorted_by(|a, b| a.stat.unwrap().wpa >= b.stat.unwrap().wpa));
        assert!(list.iter().all(|o| !e.build.items.contains(&o.id)));
        let best = list[0].id;
        add_item(&mut s, best);
        assert_eq!(editor(&s).build.items[2], best);
        assert_eq!(editor(&s).target, Place::Item(3));
        assert!(offers(&s, editor(&s)).iter().all(|o| o.id != best));
    }

    #[test]
    fn numbers_go_when_the_champion_role_or_matchup_changes() {
        let mut s = editing();
        assert!(editor(&s).stat(Place::Item(0)).is_some());
        set_build_role(&mut s, Role::Jungle);
        assert!(editor(&s).stat(Place::Item(0)).is_none() && offers(&s, editor(&s)).is_empty());
    }

    #[test]
    fn search_covers_names_notes_roles_and_matchups() {
        let mut s = State::default();
        scene_list(&mut s);
        let mut hits = |query: &str| {
            s.saved.search = TextEdit::new(query);
            groups(&s).values().map(Vec::len).sum::<usize>()
        };
        assert_eq!(hits(""), 4);
        assert_eq!(hits("jax"), 3);
        assert_eq!(hits("jax GRASP"), 1);
        assert_eq!(hits("draven"), 1);
        assert_eq!(hits("split"), 1);
        assert_eq!(hits("garen"), 0);
    }

    #[test]
    fn a_deleted_build_offers_its_undo_until_the_next_visit() {
        let mut s = State::default();
        scene_list(&mut s);
        delete(&mut s, 1);
        let shown = |s: &State| groups(s).values().map(Vec::len).sum::<usize>();
        assert_eq!((shown(&s), s.saved.library.live().count()), (4, 3));
        open(&mut s);
        assert_eq!(shown(&s), 3);
        restore(&mut s, 1);
        assert_eq!((shown(&s), s.saved.library.live().count()), (4, 4));
    }

    #[test]
    fn icons_pass_the_svg_checks() {
        for icon in [&BACK, &FORWARD, &PLUS, &COPY, &TRASH, &CHART] {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{}</svg>"#, icon.body);
            assert!(rune::admit_icon_svg(&svg).is_ok(), "{}", icon.name);
        }
    }
}
