//! Application state, the actions that change it, and the root view.

pub mod account;
pub mod builds;
pub mod chrome;
pub mod compare;
pub mod home;
pub mod lcu_view;
pub mod parts;
pub mod picker;
pub mod roulette;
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
use crate::lcu::{ImportPlan, Imported, LcuState, import_build, poll_lcu};
use crate::recent::{self, Recent};
use parts::Ctx;

const LCU_POLL_SECONDS: f64 = 3.0;
const TOAST_SECONDS: f64 = 4.5;
const SPIN_STEPS: usize = 18;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Home,
    Builds,
    TierList,
    Roulette,
    ChampSelect,
}

impl Tab {
    pub const ALL: [Tab; 5] =
        [Tab::Home, Tab::Builds, Tab::TierList, Tab::Roulette, Tab::ChampSelect];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Home => "Home",
            Tab::Builds => "Builds",
            Tab::TierList => "Tier list",
            Tab::Roulette => "Roulette",
            Tab::ChampSelect => "Champ select",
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

    pub is_scene: bool,
    pub assets: AssetStore,
    assets_dirty: Arc<AtomicBool>,
    build_worker: Latest<BuildResult>,
    list_worker: Latest<ListResult>,
    lcu_worker: Latest<LcuState>,
    import_worker: Latest<Result<Imported, String>>,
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
            is_scene: false,
            assets: AssetStore::default(),
            assets_dirty: Arc::new(AtomicBool::new(false)),
            build_worker: Latest::default(),
            list_worker: Latest::default(),
            lcu_worker: Latest::default(),
            import_worker: Latest::default(),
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

    fn say(&mut self, message: impl Into<String>, good: bool) {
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
        && !s.lcu_worker.is_pending()
    {
        s.lcu_worker.request(dd, |dd| poll_lcu(&dd));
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
        }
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
            false
        }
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
    if matches!(s.tab, Tab::Home | Tab::TierList | Tab::Roulette) {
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
            show_champion(s, name, key);
            // In champ select the draft decides the role.
            if s.tab != Tab::ChampSelect {
                s.tab = Tab::Builds;
                s.role = main_role(s, key).unwrap_or(s.role);
            }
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
    // Snapshots and scripts run against live data, but must never change someone's League client.
    if s.is_scene || rune::is_headless() {
        s.say("Imports are off in headless runs.", false);
        return;
    }
    if s.importing {
        return;
    }
    s.importing = true;
    s.import_worker.request(plan, |p| import_build(&p));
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

/// Puts the open champion at the front of the recent list on the home page.
fn remember_champion(s: &mut State, report: &BuildReport) {
    recent::remember(&mut s.recent, &report.champion, &report.champion_key, report.role);
    // Snapshots must not rewrite the player's own history.
    if !s.is_scene && !rune::is_headless() {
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

/// Polls the League client only while its tab is open.
fn tick_lcu(s: &mut State, now: f64, tx: &mut Tx) {
    if s.is_scene || s.tab != Tab::ChampSelect {
        s.lcu_next_poll = None;
        return;
    }
    let due = *s.lcu_next_poll.get_or_insert(now + LCU_POLL_SECONDS);
    if now + 0.01 < due {
        tx.wake_at(due);
        return;
    }
    let next = now + LCU_POLL_SECONDS;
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

/// Follows the draft: loads a build when the player's champion, role or lane opponent changes.
fn apply_lcu(s: &mut State, lcu: LcuState) {
    let changed = lcu.local_champion != s.lcu.local_champion
        || lcu.local_role != s.lcu.local_role
        || lcu.lane_opponent != s.lcu.lane_opponent;
    s.lcu = lcu;
    let Some(name) = s.lcu.local_champion.clone().filter(|_| changed) else {
        return;
    };
    let key = assets::normalize_champion_key(&name);
    show_champion(s, &name, &key);
    if let Some(role) = s.lcu.local_role {
        s.role = role;
    }
    s.vs_name = s.lcu.lane_opponent.clone().unwrap_or_default();
    s.vs_key = assets::normalize_champion_key(&s.vs_name);
    request_builds(s);
}

pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = s.assets_dirty.swap(false, Ordering::AcqRel);
    changed |= tick_spin(s, now, tx);
    tick_lcu(s, now, tx);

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
            BuildResult::Report(Ok(report)) => {
                s.champ_name = report.champion.clone();
                s.champ_key = report.champion_key.clone();
                remember_champion(s, &report);
                s.report = Some(report);
                tx.animated();
            }
            BuildResult::Report(Err(e)) => s.build_error = Some(e),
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
    if let Some(lcu) = s.lcu_worker.take() {
        changed = true;
        apply_lcu(s, lcu);
    }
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
        s.account = Account::default();
        s.scope.extra = 0;
        tx.animated();
        s.say("Coachless signed you out. Sign in again for Pro stats.", false);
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
        Tab::Home | Tab::TierList => None,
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
        Tab::ChampSelect => lcu_view::view(&c),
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
    fn draft_changes_reload_only_when_something_relevant_changed() {
        let mut s = demo();
        let draft = |enemy: &str| LcuState {
            connected: true,
            in_champ_select: true,
            local_champion: Some("Jax".into()),
            local_role: Some(Role::Top),
            lane_opponent: Some(enemy.into()),
            ..Default::default()
        };
        apply_lcu(&mut s, draft("Aatrox"));
        assert_eq!((s.champ_key.as_str(), s.vs_key.as_str(), s.role), ("Jax", "Aatrox", Role::Top));
        // The player picks another opponent by hand; the next identical poll must not undo it.
        set_matchup(&mut s, "Fiora", "Fiora");
        apply_lcu(&mut s, draft("Aatrox"));
        assert_eq!(s.vs_key, "Fiora");
    }

    #[test]
    fn champions_open_in_their_main_role_except_during_a_draft() {
        let mut s = State::default();
        scenes::tier_list(&mut s);
        s.role = Role::Bot;
        choose_champion(&mut s, PickerMode::Champion, "Thresh", "Thresh");
        assert_eq!((s.tab, s.role), (Tab::Builds, Role::Support));
        s.tab = Tab::ChampSelect;
        s.role = Role::Mid;
        choose_champion(&mut s, PickerMode::Champion, "Thresh", "Thresh");
        assert_eq!((s.tab, s.role), (Tab::ChampSelect, Role::Mid));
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
