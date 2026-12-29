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
use crate::cache::{ANSWERS, Edition};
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
/// Loads quicker than this go unmentioned. Most answers are already on this PC, and a message that
/// is gone in a moment only flickers.
const LOADING_SECONDS: f64 = 0.15;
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
pub enum TierSort {
    /// By tier, then by win rate inside each.
    Tier,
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
    /// The sidebar shows only its icons.
    pub folded: bool,
    pub rank: RankBracket,
    pub scope: PatchScope,
    /// The card at the front of Home's stack.
    pub spotlight: usize,
    /// Rank and patch while the player is still choosing them.
    pub filters: Option<(RankBracket, PatchScope)>,
    pub dd: Option<Arc<DDragonData>>,
    /// The edition each of these was asked for in. A newer one means asking again.
    dd_from: Edition,
    report_from: Edition,
    list_from: Edition,
    fun_from: Edition,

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
    /// Whether the player has scrolled to the item tables since opening this champion. They take
    /// six requests, so until then builds load without them.
    pub tables: bool,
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
    /// Where something started loading, and when.
    loading: Option<((Tab, Section), f64)>,
    /// Whether that has taken long enough to say so. See [`Ctx::loading`].
    pub slow: bool,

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
    dd_worker: Latest<Result<Option<DDragonData>, String>>,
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
            folded: false,
            spotlight: 1,
            rank: RankBracket::EmeraldPlus,
            scope: PatchScope::default(),
            filters: None,
            dd: None,
            dd_from: Edition::default(),
            report_from: Edition::default(),
            list_from: Edition::default(),
            fun_from: Edition::default(),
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
            tables: false,
            comparing: false,
            pinned: None,
            tl_role: Role::All,
            tl_sort: TierSort::Tier,
            tl_search: TextEdit::new(""),
            off_meta_only: false,
            tier_list: Vec::new(),
            fun_role: Role::All,
            fun_builds: Vec::new(),
            roulette_pick: 0,
            roulette_anim: RouletteAnim::Idle,
            list_load: Load::Idle,
            list_error: None,
            loading: None,
            slow: false,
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
            dd_worker: Latest::default(),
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
        ANSWERS.attach_waker(waker.clone());
        self.dd_worker.set_waker(waker.clone());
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
                    && p.build.core() == build.core())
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
    s.dd_from = ANSWERS.edition();
    s.build_worker.request((), |()| {
        let account = crate::account::restore(api::API, Credentials::system());
        // On the side, so numbers already saved on this PC don't wait for Coachless to answer.
        let unchecked = account.clone();
        std::thread::spawn(move || {
            let _ = unchecked.bearer(None);
            ANSWERS.tidy();
        });
        BuildResult::Meta(Box::new(api::load_metadata()), account, recent::load())
    });
}

pub fn request_builds(s: &mut State) {
    if s.is_scene {
        return;
    }
    if s.dd.is_none() {
        request_meta(s);
        return;
    }
    if s.champ_name.is_empty() {
        return;
    }
    s.build_load = Load::Loading;
    s.build_error = None;
    ask_for_builds(s);
    open_part(s);
    // The champion's win, pick and ban rates come from the tier list, which new filters clear.
    if s.tab == Tab::Builds && s.tier_list.is_empty() && s.list_load == Load::Idle {
        request_list(s);
    }
}

/// Asks for the open champion's builds. Unless [`State::build_load`] says they are loading, this
/// only updates the ones on screen, and [`poll`] puts the newer numbers in quietly.
fn ask_for_builds(s: &mut State) {
    let Some(dd) = s.dd.clone() else { return };
    let query = Query {
        champion: s.champ_name.clone(),
        role: s.role,
        rank: s.rank,
        scope: s.scope,
        vs: s.vs_name.clone(),
    };
    s.report_from = ANSWERS.edition();
    let tables = s.tables;
    s.build_worker.request((dd, query, s.account.clone()), move |(dd, q, auth)| {
        BuildResult::Report(api::fetch_builds(&dd, &q, &auth, tables))
    });
}

/// The item tables came into view.
fn show_tables(s: &mut State) {
    if !std::mem::replace(&mut s.tables, true) && !s.is_scene {
        ask_for_builds(s);
    }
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
        s.fun_from = ANSWERS.edition();
        s.fun_builds.clear();
        s.roulette_anim = RouletteAnim::Idle;
        s.list_worker.request((), move |()| {
            ListResult::Fun(api::fetch_fun_builds(&dd, role, rank, scope, &auth))
        });
    } else {
        let role = s.tl_role;
        s.list_from = ANSWERS.edition();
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
        // New picks would spin the reel back to the start, so they only come in on a new visit.
        Tab::Roulette => s.fun_builds.is_empty() || s.fun_from != ANSWERS.edition(),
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

pub fn open_filters(s: &mut State) {
    s.filters = Some((s.rank, s.scope));
}

/// Closing the dialog is what applies it. Coachless is only asked when something changed.
pub fn close_filters(s: &mut State) {
    if let Some(chosen) = s.filters.take()
        && chosen != (s.rank, s.scope)
    {
        change_filters(s, |s| (s.rank, s.scope) = chosen);
    }
}

fn show_champion(s: &mut State, name: &str, key: &str) {
    s.champ_name = name.into();
    s.champ_key = key.into();
    s.build_index = 0;
    s.tables = false;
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

/// Coachless stopped accepting the sign-in, so Premium filters no longer apply.
fn session_ended(s: &mut State) {
    s.account = Account::default();
    change_filters(s, |s| s.scope.extra = 0);
    s.say("Coachless signed you out. Sign in again for Premium stats.", false);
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

/// Puts newer numbers in the build on screen, wherever it is in the list now.
fn update_report(s: &mut State, report: BuildReport) {
    let open = s.build().map(RecommendedBuild::core);
    s.build_index = report.builds.iter().position(|b| Some(b.core()) == open).unwrap_or(0);
    s.report = Some(report);
}

/// Takes in newer patches and names. The chosen patch stays chosen, except that the newest one
/// gives way to a newer one.
fn update_metadata(s: &mut State, dd: DDragonData) {
    let patches = |dd: &DDragonData| -> Vec<_> { dd.patches.iter().map(|p| (p.major, p.patch)).collect() };
    let now = patches(&dd);
    let before = s.dd.replace(Arc::new(dd)).map_or_else(Vec::new, |old| patches(&old));
    if now == before {
        return;
    }
    let index = match s.scope.index {
        0 => 0,
        i => now.iter().position(|p| before.get(i) == Some(p)).unwrap_or(0),
    };
    // Answers are looked up by their patch's place in the list, and the places have changed.
    matchups::forget(s);
    explore::forget(s);
    change_filters(s, |s| s.scope.index = index);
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

/// Asks again for what's on screen when there may be newer numbers. The ones it shows stay up until
/// those land. The other screens do the same in their own `poll`.
fn renew(s: &mut State, tx: &Tx) {
    let Some(dd) = s.dd.clone().filter(|_| !s.is_scene && tx.window_visible()) else { return };
    let edition = ANSWERS.edition();
    if s.dd_from != edition {
        s.dd_from = edition;
        s.dd_worker.request(dd, |dd| api::newer_metadata(&dd));
    }
    let list_shown = s.list_load == Load::Idle && !s.tier_list.is_empty();
    let build_shown = s.build_load == Load::Idle && s.shown_report().is_some();
    match s.tab {
        Tab::Home | Tab::TierList if list_shown && s.list_from != edition => request_list(s),
        Tab::Builds | Tab::ChampSelect if build_shown && s.report_from != edition => ask_for_builds(s),
        _ => {}
    }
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

/// Notices when what a screen waits for takes long enough to mention.
fn tick_loading(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if s.is_scene {
        return false;
    }
    let busy = (s.dd.is_none() && s.build_error.is_none())
        || s.build_load == Load::Loading
        || s.list_load == Load::Loading
        || s.matchups.loading()
        || s.explore.loading()
        || s.draft.loading();
    let place = (s.tab, s.section);
    s.loading = busy.then(|| s.loading.filter(|(at, _)| *at == place).unwrap_or((place, now)));
    let due = s.loading.map(|(_, since)| since + LOADING_SECONDS);
    let slow = due.is_some_and(|due| now + 0.002 >= due);
    if let Some(due) = due.filter(|_| !slow) {
        tx.wake_at(due);
    }
    std::mem::replace(&mut s.slow, slow) != slow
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

    if let Some(Ok(Some(dd))) = s.dd_worker.take() {
        changed = true;
        update_metadata(s, dd);
    }
    if let Some(result) = s.build_worker.take() {
        changed = true;
        let updating = s.build_load == Load::Idle;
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
            // Without newer numbers, the ones on screen are still the best there are.
            BuildResult::Report(result) if updating => {
                if let Ok(report) = result {
                    update_report(s, report);
                }
            }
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
                // Without Premium the dialog stays open to say so.
                s.account_open &= !s.account.has_pro();
                tx.animated();
                if !saved {
                    s.say("Signed in, but Windows couldn't save it. You'll sign in again next time.", false);
                } else if s.account.has_pro() {
                    s.say("Signed in. Premium stats are unlocked.", true);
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
    if let Some(why) = ANSWERS.take_trouble() {
        changed = true;
        tx.animated();
        s.say(format!("{why} Showing the last stats it sent."), false);
    }
    renew(s, tx);
    changed |= tick_loading(s, now, tx);
    changed | tick_toast(s, now, tx)
}

// ---------------------------------------------------------------------------------------------
// Root view
// ---------------------------------------------------------------------------------------------

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let (window_w, insets) = (cx.window_width(), cx.chrome_insets());
    let side = chrome::sidebar_w(s, window_w);
    let c = Ctx::new(s, window_w - side, cx.window_height());
    let page = match s.tab {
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
                .pin(Some(side), Some(0.0), Some(0.0), Some(0.0))
                .scroll(ScrollSpec { stick_bottom: false })
                // Keeps what scrolls away clear of the window's own buttons.
                .scroll_edge_fade(24.0)
                // Rows reached by keyboard stop clear of a table's labels.
                .scroll_margin_sides([chrome::TITLEBAR_H + 44.0, 0.0, 12.0, 0.0])
                .child(page)
                .transition(Transition::none()),
        )
        .child(chrome::strip(side))
        .child(chrome::sidebar(&c, window_w, insets.leading));
    if s.tab == Tab::Saved {
        root = root.children(saved::dialogs(&c));
    }
    if let Some((rank, scope)) = s.filters {
        root = root.child(chrome::filters(&c, rank, scope));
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
    use crate::coachless::Patch;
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
    fn newer_numbers_stay_with_the_build_the_player_chose() {
        let mut s = demo();
        open_jax(&mut s);
        select_build(&mut s, 1);
        let chosen = s.build().unwrap().core();
        let mut newer = scenes::jax_report();
        newer.builds.reverse();
        newer.builds.iter_mut().for_each(|b| b.games += 1);
        update_report(&mut s, newer);
        assert_eq!(s.build().unwrap().core(), chosen);
        assert_ne!(s.build_index, 1);
    }

    #[test]
    fn item_tables_are_wanted_until_another_champion_opens() {
        let mut s = demo();
        assert!(!s.tables);
        show_tables(&mut s);
        // They are still on screen, so another role has to bring its own.
        set_role(&mut s, Role::Mid);
        assert!(s.tables);
        choose_champion(&mut s, PickerMode::Champion, "Jax", "Jax");
        assert!(!s.tables);
    }

    #[test]
    fn a_new_patch_replaces_the_newest_but_never_a_chosen_one() {
        for (chosen, label) in [(0, "16.25"), (1, "16.23")] {
            let mut s = State::default();
            scenes::tier_list(&mut s);
            s.scope.index = chosen;
            let mut dd = scenes::demo_metadata();
            dd.patches.iter_mut().for_each(|p| p.matches += 1);
            update_metadata(&mut s, dd.clone());
            assert!(!s.tier_list.is_empty(), "more games on the same patches change nothing else");
            let new = Patch { label: "16.25".into(), major: 16, patch: 25, matches: 1 };
            dd.patches.insert(0, new);
            update_metadata(&mut s, dd);
            assert_eq!(s.dd.as_ref().unwrap().patch_label(s.scope), label);
            assert!(s.tier_list.is_empty(), "numbers filed under the old places are gone");
        }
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
