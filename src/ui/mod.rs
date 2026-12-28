//! Application state, the actions that change it, and the root view.

pub mod account;
pub mod builds;
pub mod chrome;
pub mod compare;
pub mod draft;
pub mod explore;
pub mod home;
pub mod matchups;
pub mod parts;
pub mod picker;
pub mod proplay;
pub mod review;
pub mod roulette;
pub mod saved;
pub mod theme;
pub mod tierlist;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::credentials::Credentials;
use rune::{Cx, El, Latest, ScrollSpec, TextEdit, Transition, Tx, Waker, col, el};

use crate::account::Account;
use crate::api::{self, Query};
use crate::assets::{self, AssetStore};
use crate::coachless::{
    BuildReport, DDragonData, FunBuildEntry, PatchScope, RankBracket, RecommendedBuild, Role,
    TierEntry,
};
use crate::lcu::{ClientJob, ImportPlan, Imported, LcuState, import_build, poll_lcu};
use crate::recent::{self, Recent};
use parts::Ctx;

/// How often to ask the League client for news while the draft is on screen.
const LCU_DRAFT_SECONDS: f64 = 1.0;
/// On other tabs it only has to notice that champ select started.
const LCU_IDLE_SECONDS: f64 = 5.0;
const TOAST_SECONDS: f64 = 4.5;
const SPIN_STEPS: usize = 18;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Home,
    Builds,
    TierList,
    Roulette,
    ChampSelect,
    Stats,
    Review,
    ProPlay,
    Saved,
}

/// Parts of the champion page.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Section {
    #[default]
    Build,
    Matchups,
    Topic(explore::Topic),
}

impl Tab {
    /// Tabs in the titlebar. Roulette opens from the tier list and home, saved builds from builds.
    pub const NAV: [Tab; 7] =
        [Tab::Home, Tab::Builds, Tab::TierList, Tab::Stats, Tab::ChampSelect, Tab::Review, Tab::ProPlay];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Home => "Home",
            Tab::Builds => "Builds",
            Tab::TierList => "Tier list",
            Tab::Roulette => "Roulette",
            Tab::ChampSelect => "Champ select",
            Tab::Stats => "Stats",
            Tab::Review => "Review",
            Tab::ProPlay => "Pro play",
            Tab::Saved => "My builds",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickerMode {
    Champion,
    Matchup,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Menu {
    Patch,
    Rank,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TierSort {
    Winrate,
    Pick,
    Ban,
    Games,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum RouletteAnim {
    #[default]
    Idle,
    Spinning {
        steps_left: usize,
        next_at: f64,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Load {
    #[default]
    Idle,
    Loading,
}

/// Progress of the sign-in form. Who is signed in lives in [`State::account`].
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum SignIn {
    #[default]
    Idle,
    Checking,
    Failed(String),
}

pub struct Toast {
    pub message: String,
    pub good: bool,
    until: Option<f64>,
}

/// A build held for comparison while the player browses.
#[derive(Clone)]
pub struct Pinned {
    pub champion: String,
    pub champion_key: String,
    pub role: Role,
    pub patch: String,
    pub build: RecommendedBuild,
}

pub enum BuildResult {
    Meta(Box<Result<DDragonData, String>>, Account, Vec<Recent>),
    Report(Result<BuildReport, String>),
}

pub enum ListResult {
    Tier(Result<Vec<TierEntry>, String>),
    Fun(Result<Vec<FunBuildEntry>, String>),
}

pub struct State {
    pub tab: Tab,
    pub menu: Option<Menu>,
    pub rank: RankBracket,
    pub scope: PatchScope,
    pub dd: Option<Arc<DDragonData>>,

    pub recent: Vec<Recent>,
    pub role: Role,
    /// Empty until the player opens a champion.
    pub champ_name: String,
    pub champ_key: String,
    pub vs_name: String,
    pub vs_key: String,
    pub report: Option<BuildReport>,
    pub build_index: usize,
    pub build_load: Load,
    pub build_error: Option<String>,
    pub section: Section,
    pub comparing: bool,
    pub pinned: Option<Pinned>,

    pub tl_role: Role,
    pub tl_sort: TierSort,
    pub tl_search: TextEdit,
    pub off_meta_only: bool,
    pub tier_list: Vec<TierEntry>,
    pub fun_role: Role,
    pub fun_builds: Vec<FunBuildEntry>,
    pub roulette_pick: usize,
    pub roulette_anim: RouletteAnim,
    pub list_load: Load,
    pub list_error: Option<String>,

    pub picker_open: Option<PickerMode>,
    pub picker_search: TextEdit,
    pub picker_tag: Option<&'static str>,
    pub picker_cursor: usize,

    pub account_open: bool,
    pub account: Account,
    pub sign_in: SignIn,
    pub email_edit: TextEdit,
    pub password_edit: TextEdit,
    pub remember: bool,

    pub lcu: LcuState,
    lcu_next_poll: Option<f64>,
    pub importing: bool,
    pub toast: Option<Toast>,

    pub draft: draft::Draft,
    pub matchups: matchups::Matchups,
    pub explore: explore::Explore,
    pub review: review::Review,
    pub proplay: proplay::ProPlay,
    pub saved: saved::Saved,

    pub is_scene: bool,
    pub assets: AssetStore,
    assets_dirty: Arc<AtomicBool>,
    build_worker: Latest<BuildResult>,
    list_worker: Latest<ListResult>,
    lcu_worker: ClientJob<LcuState>,
    import_worker: ClientJob<Result<Imported, String>>,
    sign_in_worker: Latest<Result<(Account, bool), String>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            tab: Tab::Home,
            menu: None,
            rank: RankBracket::EmeraldPlus,
            scope: PatchScope::default(),
            dd: None,
            recent: Vec::new(),
            role: Role::Mid,
            champ_name: String::new(),
            champ_key: String::new(),
            vs_name: String::new(),
            vs_key: String::new(),
            report: None,
            build_index: 0,
            build_load: Load::Loading,
            build_error: None,
            section: Section::default(),
            comparing: false,
            pinned: None,
            tl_role: Role::All,
            tl_sort: TierSort::Winrate,
            tl_search: TextEdit::new(""),
            off_meta_only: false,
            tier_list: Vec::new(),
            fun_role: Role::All,
            fun_builds: Vec::new(),
            roulette_pick: 0,
            roulette_anim: RouletteAnim::Idle,
            list_load: Load::Idle,
            list_error: None,
            picker_open: None,
            picker_search: TextEdit::new(""),
            picker_tag: None,
            picker_cursor: 0,
            account_open: false,
            account: Account::default(),
            sign_in: SignIn::Idle,
            email_edit: TextEdit::new(""),
            password_edit: TextEdit::new(""),
            remember: false,
            lcu: LcuState::default(),
            lcu_next_poll: None,
            importing: false,
            toast: None,
            draft: Default::default(),
            matchups: Default::default(),
            explore: Default::default(),
            review: Default::default(),
            proplay: Default::default(),
            saved: Default::default(),
            is_scene: false,
            assets: AssetStore::default(),
            assets_dirty: Arc::new(AtomicBool::new(false)),
            build_worker: Latest::default(),
            list_worker: Latest::default(),
            lcu_worker: ClientJob::default(),
            import_worker: ClientJob::default(),
            sign_in_worker: Latest::default(),
        }
    }
}

impl State {
    pub fn attach_waker(&mut self, waker: Waker) {
        self.build_worker.set_waker(waker.clone());
        self.list_worker.set_waker(waker.clone());
        self.lcu_worker.set_waker(waker.clone());
        self.import_worker.set_waker(waker.clone());
        self.sign_in_worker.set_waker(waker.clone());
        self.draft.attach_waker(&waker);
        self.matchups.attach_waker(&waker);
        self.explore.attach_waker(&waker);
        self.review.attach_waker(&waker);
        self.proplay.attach_waker(&waker);
        self.saved.attach_waker(&waker);
        let dirty = self.assets_dirty.clone();
        self.assets.attach_waker(Arc::new(move || {
            dirty.store(true, Ordering::Release);
            waker();
        }));
    }

    pub fn dd_ver(&self) -> &str {
        self.dd
            .as_ref()
            .map_or(assets::DEFAULT_DDRAGON_VERSION, |d| d.ddragon_version.as_str())
    }

    /// Whether every requested image is loaded and drawn, for headless captures.
    pub fn settled(&self) -> bool {
        self.assets.all_ready() && !self.assets_dirty.load(Ordering::Acquire)
    }

    /// The loaded report, unless it belongs to a champion no longer on screen: numbers must never
    /// appear under another champion's name while the next report loads.
    pub fn shown_report(&self) -> Option<&BuildReport> {
        self.report.as_ref().filter(|r| r.champion_key == self.champ_key)
    }

    pub fn build(&self) -> Option<&RecommendedBuild> {
        let report = self.shown_report()?;
        report.builds.get(self.build_index).or(report.builds.first())
    }

    fn pin(&self, index: usize) -> Option<Pinned> {
        let report = self.report.as_ref()?;
        Some(Pinned {
            champion: report.champion.clone(),
            champion_key: report.champion_key.clone(),
            role: report.role,
            patch: report.patch.clone(),
            build: report.builds.get(index)?.clone(),
        })
    }

    /// The pinned build, unless it is the build already on screen.
    pub fn comparison(&self) -> Option<&Pinned> {
        let (report, build) = (self.shown_report()?, self.build()?);
        self.pinned.as_ref().filter(|p| {
            self.comparing
                && !(p.champion_key == report.champion_key
                    && p.role == report.role
                    && p.patch == report.patch
                    && p.build.keystone_id == build.keystone_id
                    && p.build.first_item_id == build.first_item_id
                    && p.build.second_item_id == build.second_item_id)
        })
    }

    pub fn say(&mut self, message: impl Into<String>, good: bool) {
        self.toast = Some(Toast { message: message.into(), good, until: None });
    }
}

// ---------------------------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------------------------

pub fn request_meta(s: &mut State) {
    s.assets.retry_failed();
    s.build_load = Load::Loading;
    s.build_error = None;
    s.build_worker.request((), |()| {
        let account = crate::account::restore(api::API, Credentials::system());
        BuildResult::Meta(Box::new(api::load_metadata()), account, recent::load())
    });
}

pub fn request_builds(s: &mut State) {
    if s.is_scene {
        return;
    }
    let Some(dd) = s.dd.clone() else {
        request_meta(s);
        return;
    };
    if s.champ_name.is_empty() {
        return;
    }
    let query = Query {
        champion: s.champ_name.clone(),
        role: s.role,
        rank: s.rank,
        scope: s.scope,
        vs: s.vs_name.clone(),
    };
    s.build_load = Load::Loading;
    s.build_error = None;
    s.build_worker.request((dd, query, s.account.clone()), |(dd, q, auth)| {
        BuildResult::Report(api::fetch_builds(&dd, &q, &auth))
    });
    open_part(s);
}

/// Loads the open part of the champion page. Runs again whenever the champion or filters change.
fn open_part(s: &mut State) {
    match s.section {
        Section::Build => {}
        Section::Matchups => matchups::open(s),
        Section::Topic(topic) => explore::open_section(s, topic),
    }
}

pub fn set_section(s: &mut State, section: Section) {
    s.section = section;
    open_part(s);
}

fn request_list(s: &mut State) {
    if s.is_scene {
        return;
    }
    let Some(dd) = s.dd.clone() else {
        return;
    };
    let (rank, scope, auth) = (s.rank, s.scope, s.account.clone());
    s.list_load = Load::Loading;
    s.list_error = None;
    if s.tab == Tab::Roulette {
        let role = s.fun_role;
        s.fun_builds.clear();
        s.roulette_anim = RouletteAnim::Idle;
        s.list_worker.request((), move |()| {
            ListResult::Fun(api::fetch_fun_builds(&dd, role, rank, scope, &auth))
        });
    } else {
        let role = s.tl_role;
        s.list_worker.request((), move |()| {
            ListResult::Tier(api::fetch_tier_list(&dd, role, rank, scope, &auth))
        });
    }
}

fn request_lcu(s: &mut State) {
    if let Some(dd) = s.dd.clone()
        && !s.is_scene
    {
        // Does nothing while the last look is still under way.
        s.lcu_worker.start(move || poll_lcu(&dd));
    }
}

/// Loads whatever the current tab shows. Lists reload because rank or patch may have changed.
pub fn refresh(s: &mut State) {
    match s.tab {
        Tab::Builds => request_builds(s),
        Tab::Home | Tab::TierList | Tab::Roulette => request_list(s),
        Tab::ChampSelect => {
            request_lcu(s);
            request_builds(s);
            draft::open(s);
        }
        Tab::Stats => explore::open(s),
        Tab::Review => review::open(s),
        Tab::ProPlay => proplay::open(s),
        Tab::Saved => saved::open(s),
    }
}

// ---------------------------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------------------------

pub fn open_tab(s: &mut State, tab: Tab) {
    s.tab = tab;
    if tab == Tab::Home && s.tl_role != Role::All {
        // Home compares lanes, so it needs the whole list back.
        s.tl_role = Role::All;
        s.tier_list.clear();
    }
    let empty = match tab {
        Tab::Builds => s.report.is_none() && s.build_load == Load::Idle,
        Tab::Home | Tab::TierList => s.tier_list.is_empty(),
        Tab::Roulette => s.fun_builds.is_empty(),
        Tab::ChampSelect => {
            request_lcu(s);
            draft::open(s);
            false
        }
        // These decide for themselves what is missing.
        Tab::Stats | Tab::Review | Tab::ProPlay | Tab::Saved => true,
    };
    if empty {
        refresh(s);
    }
}

/// Rank and patch apply everywhere, so data cached for the other tabs is stale.
pub fn change_filters(s: &mut State, change: impl FnOnce(&mut State)) {
    change(s);
    s.tier_list.clear();
    s.fun_builds.clear();
    draft::filters_changed(s);
    matchups::filters_changed(s);
    explore::filters_changed(s);
    review::filters_changed(s);
    proplay::filters_changed(s);
    saved::filters_changed(s);
    if !matches!(s.tab, Tab::Builds | Tab::ChampSelect) {
        request_builds(s);
    }
    refresh(s);
}

fn show_champion(s: &mut State, name: &str, key: &str) {
    s.champ_name = name.into();
    s.champ_key = key.into();
    s.build_index = 0;
}

/// The role a champion is played in most, once the full tier list has loaded.
fn main_role(s: &State, key: &str) -> Option<Role> {
    s.tier_list
        .iter()
        .filter(|e| s.tl_role == Role::All && e.champion_key == key)
        .max_by_key(|e| e.games)
        .map(|e| e.role)
}

pub fn open_build_for(s: &mut State, name: &str, key: &str, role: Role) {
    show_champion(s, name, key);
    s.vs_name.clear();
    s.vs_key.clear();
    s.role = role;
    s.tab = Tab::Builds;
    request_builds(s);
}

pub fn set_role(s: &mut State, role: Role) {
    if draft::choose_role(s, role) {
        return;
    }
    s.role = role;
    s.build_index = 0;
    request_builds(s);
}

pub fn set_matchup(s: &mut State, name: &str, key: &str) {
    s.vs_name = name.into();
    s.vs_key = key.into();
    request_builds(s);
}

pub fn open_picker(s: &mut State, mode: PickerMode) {
    s.menu = None;
    s.picker_open = Some(mode);
    s.picker_search = TextEdit::new("");
    s.picker_tag = None;
    s.picker_cursor = 0;
}

pub fn choose_champion(s: &mut State, mode: PickerMode, name: &str, key: &str) {
    s.picker_open = None;
    match mode {
        PickerMode::Champion => {
            // While there's a pick to make, the draft decides the role and the page stays.
            if draft::preview(s, key) {
                return;
            }
            show_champion(s, name, key);
            s.tab = Tab::Builds;
            s.role = main_role(s, key).unwrap_or(s.role);
            request_builds(s);
        }
        PickerMode::Matchup => set_matchup(s, name, key),
    }
}

pub fn select_build(s: &mut State, index: usize) {
    // Choosing the pinned build swaps the two sides instead of comparing a build with itself.
    let previous = s.comparison().is_some().then(|| s.pin(s.build_index)).flatten();
    s.build_index = index;
    if previous.is_some() && s.comparison().is_none() {
        s.pinned = previous;
    }
}

pub fn toggle_compare(s: &mut State) {
    if s.comparing {
        s.comparing = false;
        s.pinned = None;
        return;
    }
    let others = s.report.as_ref().map_or(0, |r| r.builds.len());
    if others == 0 {
        return;
    }
    s.comparing = true;
    if others > 1 {
        s.pinned = s.pin(usize::from(s.build_index == 0));
    } else {
        s.pinned = s.pin(s.build_index);
        s.say("Build pinned. Open another champion or role to compare.", true);
    }
}

pub fn import(s: &mut State) {
    // While a new role or matchup loads, the build on screen is about to be replaced.
    if s.build_load == Load::Loading {
        return;
    }
    let Some(report) = s.shown_report() else { return };
    let Some(plan) = s
        .build()
        .and_then(|b| ImportPlan::new(&report.champion, b, report.spell_duos.first()))
    else {
        s.say("This build has no complete rune page to import.", false);
        return;
    };
    start_import(s, plan);
}

/// Sends a rune page to the League client, unless another import is under way. `s.importing` is
/// true until it ends, and [`poll`] tells the player how it went. True when the import started.
pub fn start_import(s: &mut State, plan: ImportPlan) -> bool {
    // Snapshots and scripts run against live data, but must never change someone's League client.
    if s.is_scene || crate::shell::headless() {
        s.say("Imports are off in headless runs.", false);
        return false;
    }
    if s.importing {
        return false;
    }
    s.importing = s.import_worker.start(move || import_build(&plan));
    s.importing
}

pub fn open_account(s: &mut State) {
    s.menu = None;
    s.account_open = true;
    if s.sign_in != SignIn::Checking {
        s.sign_in = SignIn::Idle;
    }
}

pub fn close_account(s: &mut State) {
    s.account_open = false;
    s.password_edit = TextEdit::new("");
}

pub fn sign_in(s: &mut State) {
    if s.sign_in == SignIn::Checking {
        return;
    }
    let (email, password) = (s.email_edit.text.trim().to_string(), s.password_edit.text.to_string());
    if email.is_empty() || password.is_empty() {
        s.sign_in = SignIn::Failed("Enter your email and password.".into());
        return;
    }
    // Startup may still be restoring a saved sign-in, which must not replace this one.
    if s.dd.is_none() {
        s.sign_in = SignIn::Failed("Still connecting to Coachless. Try again in a moment.".into());
        return;
    }
    s.sign_in = SignIn::Checking;
    s.sign_in_worker.request((email, password, s.remember), |(email, password, remember)| {
        crate::account::sign_in(api::API, Credentials::system(), &email, &password, remember)
    });
}

pub fn sign_out(s: &mut State) {
    let account = std::mem::take(&mut s.account);
    std::thread::spawn(move || account.sign_out());
    change_filters(s, |s| s.scope.extra = 0);
}

/// Coachless stopped accepting the sign-in, so Pro filters no longer apply.
fn session_ended(s: &mut State) {
    s.account = Account::default();
    change_filters(s, |s| s.scope.extra = 0);
    s.say("Coachless signed you out. Sign in again for Pro stats.", false);
}

/// Takes the answer to [`request_builds`].
fn land_report(s: &mut State, result: Result<BuildReport, String>) {
    match result {
        Ok(report) => {
            s.champ_name = report.champion.clone();
            s.champ_key = report.champion_key.clone();
            // A look at a suggestion isn't a champion the player chose.
            if !draft::previewing(s) {
                remember_champion(s, &report);
            }
            s.report = Some(report);
        }
        Err(e) => {
            // The old report may be for another role or patch, and must not be imported as this one.
            s.report = None;
            s.build_error = Some(e);
        }
    }
}

/// Puts the open champion at the front of the recent list on the home page.
fn remember_champion(s: &mut State, report: &BuildReport) {
    recent::remember(&mut s.recent, &report.champion, &report.champion_key, report.role);
    // Snapshots must not rewrite the player's own history.
    if !s.is_scene && !crate::shell::headless() {
        let list = s.recent.clone();
        std::thread::spawn(move || recent::save(&list));
    }
}

// ---------------------------------------------------------------------------------------------
// Frame-driven work
// ---------------------------------------------------------------------------------------------

pub fn start_spin(s: &mut State, tx: &mut Tx) {
    if s.fun_builds.len() < 2 || s.roulette_anim != RouletteAnim::Idle {
        return;
    }
    // A varying number of steps past one full lap always lands somewhere new.
    let len = s.fun_builds.len();
    let jitter = (tx.clock() * 1000.0) as usize % (len - 1);
    let next_at = tx.clock() + 0.03;
    s.roulette_anim = RouletteAnim::Spinning { steps_left: SPIN_STEPS / len * len + 1 + jitter, next_at };
    tx.wake_at(next_at);
}

/// Moves the reel one card. Each step retargets a running spring, so the reel glides and slows
/// down rather than ticking.
pub fn tick_spin(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let RouletteAnim::Spinning { steps_left, next_at } = s.roulette_anim else {
        return false;
    };
    if now + 0.002 < next_at {
        tx.wake_at(next_at);
        return false;
    }
    tx.animated();
    s.roulette_pick = (s.roulette_pick + 1) % s.fun_builds.len().max(1);
    let left = steps_left - 1;
    if left == 0 {
        s.roulette_anim = RouletteAnim::Idle;
        return true;
    }
    let done = 1.0 - (left as f64 / (SPIN_STEPS as f64 + 4.0)).min(1.0);
    let next_at = now + 0.06 + 0.26 * done.powi(3);
    s.roulette_anim = RouletteAnim::Spinning { steps_left: left, next_at };
    tx.wake_at(next_at);
    true
}

/// Polls the League client: often on its own tab, now and then on the others, and never while the
/// window is hidden.
fn tick_lcu(s: &mut State, now: f64, tx: &mut Tx) {
    let own_tab = s.tab == Tab::ChampSelect;
    // A headless capture of another tab has no use for the client, and must settle.
    if s.is_scene || s.dd.is_none() || !tx.window_visible() || (!own_tab && crate::shell::headless()) {
        s.lcu_next_poll = None;
        return;
    }
    let next = now + if own_tab { LCU_DRAFT_SECONDS } else { LCU_IDLE_SECONDS };
    // Opening the tab brings a slow poll forward.
    let due = s.lcu_next_poll.map_or(now, |due| due.min(next));
    if now + 0.01 < due {
        s.lcu_next_poll = Some(due);
        tx.wake_at(due);
        return;
    }
    s.lcu_next_poll = Some(next);
    tx.wake_at(next);
    request_lcu(s);
}

fn tick_toast(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(toast) = &mut s.toast else {
        return false;
    };
    let until = *toast.until.get_or_insert(now + TOAST_SECONDS);
    if now < until {
        if !s.is_scene {
            tx.wake_at(until);
        }
        return false;
    }
    s.toast = None;
    tx.animated();
    true
}

pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = s.assets_dirty.swap(false, Ordering::AcqRel);
    changed |= tick_spin(s, now, tx);
    tick_lcu(s, now, tx);
    // Before the draft's own work, which counts down from the time left in this answer.
    if let Some(lcu) = s.lcu_worker.take() {
        changed |= draft::follow(s, lcu, now);
    }
    // Before the screens' own work, so they see at once that `importing` ended.
    if let Some(result) = s.import_worker.take() {
        changed = true;
        s.importing = false;
        tx.animated();
        match result {
            Ok(Imported { spells: true }) => s.say("Runes and summoner spells imported.", true),
            Ok(Imported { spells: false }) => {
                s.say("Runes imported. Spells can be set once you're in champ select.", true);
            }
            Err(e) => s.say(e, false),
        }
    }
    changed |= draft::poll(s, now, tx);
    changed |= matchups::poll(s, now, tx);
    changed |= explore::poll(s, now, tx);
    changed |= review::poll(s, now, tx);
    changed |= proplay::poll(s, now, tx);
    changed |= saved::poll(s, now, tx);

    if let Some(result) = s.build_worker.take() {
        changed = true;
        s.build_load = Load::Idle;
        match result {
            BuildResult::Meta(meta, account, recent) => match *meta {
                Ok(dd) => {
                    s.account = account;
                    s.recent = recent;
                    s.dd = Some(Arc::new(dd));
                    request_builds(s);
                    if s.tab != Tab::Builds {
                        refresh(s);
                    }
                }
                Err(e) => s.build_error = Some(e),
            },
            BuildResult::Report(result) => {
                if result.is_ok() {
                    tx.animated();
                }
                land_report(s, result);
            }
        }
    }
    if let Some(result) = s.list_worker.take() {
        changed = true;
        s.list_load = Load::Idle;
        match result {
            ListResult::Tier(Ok(rows)) => s.tier_list = rows,
            ListResult::Fun(Ok(rows)) => {
                s.roulette_pick = 0;
                s.fun_builds = rows;
            }
            ListResult::Tier(Err(e)) | ListResult::Fun(Err(e)) => s.list_error = Some(e),
        }
    }
    if let Some(result) = s.sign_in_worker.take() {
        changed = true;
        s.password_edit = TextEdit::new("");
        match result {
            Ok((account, saved)) => {
                s.account = account;
                s.sign_in = SignIn::Idle;
                // Without Pro the dialog stays open to say so.
                s.account_open &= !s.account.has_pro();
                tx.animated();
                if !saved {
                    s.say("Signed in, but Windows couldn't save it. You'll sign in again next time.", false);
                } else if s.account.has_pro() {
                    s.say("Signed in. Pro stats are unlocked.", true);
                }
                change_filters(s, |_| {});
            }
            Err(e) => {
                s.sign_in = SignIn::Failed(e);
                if s.account_open {
                    tx.focus("password", false);
                }
            }
        }
    }
    if s.account.ended() {
        changed = true;
        tx.animated();
        session_ended(s);
    }
    changed | tick_toast(s, now, tx)
}

// ---------------------------------------------------------------------------------------------
// Root view
// ---------------------------------------------------------------------------------------------

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let tint_key = match s.tab {
        Tab::Builds => Some(s.champ_key.as_str()).filter(|k| !k.is_empty()),
        Tab::ChampSelect => s.lcu.local_champion.is_some().then_some(s.champ_key.as_str()),
        Tab::Roulette => s.fun_builds.get(s.roulette_pick).map(|b| b.champion_key.as_str()),
        Tab::Home | Tab::TierList | Tab::Stats | Tab::Review | Tab::ProPlay | Tab::Saved => None,
    };
    let c = Ctx {
        s,
        p: theme::palette(tint_key.and_then(|k| {
            // The tint is worked out while the splash loads, so ask for it on every page.
            s.assets.champion_centered_splash(k)?;
            s.assets.tint(k)
        })),
        w: cx.window_width(),
        h: cx.window_height(),
    };
    let stage = match s.tab {
        Tab::Home => home::view(&c),
        Tab::Builds => builds::view(&c),
        Tab::TierList => tierlist::view(&c),
        Tab::Roulette => roulette::view(&c),
        Tab::ChampSelect => draft::view(&c),
        Tab::Stats => explore::view(&c),
        Tab::Review => review::view(&c),
        Tab::ProPlay => proplay::view(&c),
        Tab::Saved => saved::view(&c),
    };

    let mut root = el()
        .key("root")
        .w_full()
        .h_full()
        .fill(c.p.bg)
        .child(
            col()
                .key(format!("stage-{}", s.tab.label()))
                .w_full()
                .h_full()
                .scroll(ScrollSpec { stick_bottom: false })
                .child(stage)
                .transition(Transition::none()),
        )
        .child(chrome::titlebar(&c, cx.chrome_insets().trailing));
    if let Some(menu) = s.menu {
        root = root.child(chrome::menu(&c, menu));
    }
    if let Some(mode) = s.picker_open {
        root = root.child(picker::view(&c, mode));
    }
    if s.account_open {
        root = root.child(account::view(&c));
    }
    if let Some(toast) = &s.toast {
        root = root.child(chrome::toast(&c, toast));
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes;

    fn demo() -> State {
        let mut s = State::default();
        scenes::builds(&mut s);
        s
    }

    fn open_jax(s: &mut State) {
        choose_champion(s, PickerMode::Champion, "Jax", "Jax");
        s.report = Some(scenes::jax_report());
    }

    fn pinned_name(s: &State) -> Option<String> {
        s.comparison().map(|p| format!("{} {}", p.champion, p.build.keystone))
    }

    #[test]
    fn comparing_a_single_build_waits_for_a_second_champion() {
        let mut s = demo();
        assert_eq!(s.report.as_ref().unwrap().builds.len(), 1);
        toggle_compare(&mut s);
        assert!(s.comparing && s.comparison().is_none());
        open_jax(&mut s);
        assert_eq!(pinned_name(&s).as_deref(), Some("Kog'Maw Lethal Tempo"));
        toggle_compare(&mut s);
        assert!(s.pinned.is_none());
    }

    #[test]
    fn numbers_never_show_under_another_champions_name() {
        let mut s = demo();
        assert!(s.build().is_some());
        choose_champion(&mut s, PickerMode::Champion, "Jax", "Jax");
        assert!(s.shown_report().is_none() && s.build().is_none());
        import(&mut s);
        assert!(!s.importing);
    }

    #[test]
    fn a_failed_load_leaves_nothing_to_import() {
        let mut s = demo();
        set_matchup(&mut s, "Draven", "Draven");
        set_role(&mut s, Role::Jungle);
        land_report(&mut s, Err("No answer.".into()));
        assert!(s.build().is_none() && s.build_error.is_some());
        // Trying again asks for the same thing.
        assert_eq!((s.champ_key.as_str(), s.vs_key.as_str(), s.role), ("KogMaw", "Draven", Role::Jungle));
    }

    #[test]
    fn losing_the_sign_in_drops_numbers_from_combined_patches() {
        let mut s = State::default();
        scenes::tier_list(&mut s);
        s.account = Account::preview("you@example.com", true);
        s.scope.extra = 2;
        session_ended(&mut s);
        assert_eq!(s.scope.extra, 0);
        assert!(s.tier_list.is_empty() && s.account.email().is_none());
    }

    #[test]
    fn choosing_the_pinned_build_swaps_sides() {
        let mut s = demo();
        open_jax(&mut s);
        toggle_compare(&mut s);
        let first = s.pin(0).unwrap().build.first_item_id;
        let second = s.pin(1).unwrap().build.first_item_id;
        assert_eq!(s.comparison().unwrap().build.first_item_id, second);
        select_build(&mut s, 1);
        assert_eq!(s.build().unwrap().first_item_id, second);
        assert_eq!(s.comparison().unwrap().build.first_item_id, first);
    }

    #[test]
    fn champions_open_in_their_main_role_except_during_a_draft() {
        let mut s = State::default();
        scenes::tier_list(&mut s);
        s.role = Role::Bot;
        choose_champion(&mut s, PickerMode::Champion, "Thresh", "Thresh");
        assert_eq!((s.tab, s.role), (Tab::Builds, Role::Support));
        draft::scene_pick(&mut s);
        choose_champion(&mut s, PickerMode::Champion, "Jinx", "Jinx");
        assert_eq!((s.tab, s.role, s.champ_key.as_str()), (Tab::ChampSelect, Role::Bot, "Jinx"));
        // With the pick made there is nothing left to preview, so it opens as a normal build.
        draft::scene_locked(&mut s);
        choose_champion(&mut s, PickerMode::Champion, "Jinx", "Jinx");
        assert_eq!(s.tab, Tab::Builds);
    }

    #[test]
    fn home_drops_a_tier_list_filtered_to_one_role() {
        let mut s = State::default();
        scenes::tier_list(&mut s);
        open_tab(&mut s, Tab::Home);
        assert!(!s.tier_list.is_empty());
        s.tl_role = Role::Jungle;
        open_tab(&mut s, Tab::Home);
        assert!(s.tier_list.is_empty() && s.tl_role == Role::All);
    }

    #[test]
    fn an_incomplete_sign_in_never_sends_a_request() {
        let mut s = demo();
        s.email_edit = TextEdit::new("me@x.gg");
        sign_in(&mut s);
        assert!(matches!(s.sign_in, SignIn::Failed(_)));
        s.password_edit = TextEdit::new("pw");
        close_account(&mut s);
        assert!(s.password_edit.text.is_empty());
    }
}
