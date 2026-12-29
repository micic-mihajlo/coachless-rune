//! Champ select: the draft, pick and ban advice, enemy roles, and the build for your champion.
//!
//! The page answers one question at a time, following the draft: who to ban, what to pick, how to
//! play it. Everything here only reads the League client.

use std::borrow::Cow;
use std::f32::consts::{FRAC_PI_2, PI};

use rune::tok::{TextStyle, motion};
use rune::{
    Align, Color, El, GridTrack, Latest, SurfaceFit,
    Transition, Tx, Waker, col, el, row, text,
};

use super::builds::{draft_body, import_button};
use super::chrome::{TITLEBAR_H, filters_button};
use super::parts::{Ctx, PAGE_TOP, shade, standing};
use super::theme::{
    CONTROL_H, STEP, STEPS, Palette, button, empty_state, games, heading, list_row, notice, panel, pressable,
    quiet_button, rate_color, segment, segments, signal, sort_mark, stacked, sticky_labels, table_body, tag,
    ty, winrate_color, winrate_signal, wpa_color,
};
use super::{Load, State, Tab, open_tab, request_builds, show_champion};
use crate::api::array;
use crate::assets::{icons, ready_pixels, role_icon_el, ui_icon_el};
use crate::cache::{ANSWERS, Edition};
use crate::coachless::{BuildReport, Pro, Role};
use crate::draft::{Advice, Reason, RoleGuess, Suggestion, advise, threat, wanted};
use crate::lcu::{DraftPhase, DraftSlot, LcuState, Mastery, PickState};
use crate::pairings::{
    LaneStat, Pairing, PairingBook, Pairings, fetch_lanes, fetch_pairings, parse_lanes,
};
use crate::scenes;

/// Pairing requests running at once. Every `Latest` shares four threads, so this leaves room for
/// the build.
const FETCHES: usize = 2;
/// Polls disagree slightly about the time left. Smaller differences don't move the countdown.
const RESYNC_SECONDS: f64 = 0.8;
/// How sure the engine must be before an enemy becomes the matchup by itself.
const LIKELY_OPPONENT: f64 = 0.5;
/// A role this likely is shown without a percentage.
const SURE_ROLE: f64 = 0.9;
/// Effects below this many win rate points are noise to a player, so lists leave them out.
const NOTABLE_POINTS: f64 = 0.5;
const POPULAR_PICK_RATE: f64 = 5.0;
const STRONG_WINRATE: f64 = 50.5;
/// Below this many games a win rate says little by itself.
const FEW_GAMES: i64 = 1_000;
/// Rows listed of the champions the player knows, and of everyone else.
const OWN_ROWS: usize = 8;
const OTHER_ROWS: usize = 12;
const BAN_ROWS: usize = 8;
const ROW_H: f32 = 50.0;
const ROW_PAD: f32 = 16.0;
/// The labels at the top of a group of rows, and the space between groups.
const GROUP_H: f32 = 38.0;
const GROUPS_GAP: f32 = 10.0;
const BANS_PER_TEAM: usize = 5;

/// The question on screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Ban,
    Pick,
    Build,
}

/// What the player decided by hand. Every draft starts without any.
#[derive(Default)]
struct Choices {
    role: Option<Role>,
    /// Champion ID of the enemy they expect in lane.
    opponent: Option<i64>,
    /// Champion ID being previewed.
    preview: Option<i64>,
    /// Champion ID of the possible ban being looked at.
    threat: Option<i64>,
    step: Option<Step>,
}

#[derive(Default)]
struct Fetch {
    worker: Latest<Result<Pairings, String>>,
    job: Option<(i64, Role)>,
}

#[derive(Default)]
pub struct Draft {
    lanes: Vec<LaneStat>,
    lanes_worker: Latest<Result<Vec<LaneStat>, String>>,
    lanes_error: Option<String>,
    /// The edition the lanes and the book were last asked for in.
    from: Edition,
    book: PairingBook,
    /// Pairings in the book that may have newer numbers.
    dated: Vec<(i64, Role)>,
    fetches: [Fetch; FETCHES],
    /// Pairings that didn't load. Tried again when the draft moves on.
    failed: Vec<(i64, Role)>,
    advice: Advice,
    choices: Choices,
    /// When the current turn ends, on the app's clock.
    deadline: Option<f64>,
    seconds: Option<u32>,
    missed_poll: bool,
}

impl Draft {
    pub fn attach_waker(&mut self, waker: &Waker) {
        self.lanes_worker.set_waker(waker.clone());
        for fetch in &self.fetches {
            fetch.worker.set_waker(waker.clone());
        }
    }

    pub fn loading(&self) -> bool {
        self.lanes_worker.is_pending() || self.fetches.iter().any(|f| f.job.is_some())
    }

    /// Moves finished pairings into the book. True when any request ended.
    fn collect(&mut self) -> bool {
        let mut ended = false;
        for fetch in &mut self.fetches {
            if fetch.worker.is_pending() {
                continue;
            }
            let Some(job) = fetch.job.take() else { continue };
            ended = true;
            match fetch.worker.take() {
                Some(Ok(pairings)) => {
                    self.book.insert(job, pairings);
                }
                // Without newer numbers, the ones in use are still the best there are.
                Some(Err(_)) | None if self.book.contains_key(&job) => {}
                Some(Err(_)) | None => self.failed.push(job),
            }
        }
        ended
    }
}

// ---------------------------------------------------------------------------------------------
// Reading the draft
// ---------------------------------------------------------------------------------------------

fn local(lcu: &LcuState) -> Option<&DraftSlot> {
    lcu.allies.iter().find(|a| a.is_local)
}

fn local_champion(lcu: &LcuState) -> Option<i64> {
    local(lcu).map(|l| l.champion_id).filter(|&id| id > 0)
}

fn locked(lcu: &LcuState) -> bool {
    local(lcu).is_some_and(|l| l.state == PickState::Locked)
}

/// Whether enemy picks or roles are visible. Blind pick and ARAM show neither. A custom draft has
/// no assigned roles but does show enemies.
fn advisable(lcu: &LcuState) -> bool {
    lcu.has_roles || lcu.enemies.iter().any(|e| e.champion_id > 0)
}

fn on_screen(s: &State) -> bool {
    s.tab == Tab::ChampSelect && s.lcu.in_champ_select
}

fn auto_step(lcu: &LcuState) -> Step {
    if locked(lcu) || !advisable(lcu) {
        Step::Build
    } else if lcu.phase == DraftPhase::Banning {
        Step::Ban
    } else {
        Step::Pick
    }
}

fn step(s: &State) -> Step {
    let auto = auto_step(&s.lcu);
    if locked(&s.lcu) { auto } else { s.draft.choices.step.unwrap_or(auto) }
}

fn role(s: &State) -> Option<Role> {
    s.draft.choices.role.or(s.lcu.local_role)
}

fn opponent(s: &State) -> Option<&DraftSlot> {
    let enemies = &s.lcu.enemies;
    let chosen = s.draft.choices.opponent.and_then(|id| enemies.iter().find(|e| e.champion_id == id));
    chosen.or_else(|| {
        let (index, chance) = s.draft.advice.opponent?;
        enemies.get(index).filter(|e| e.champion_id > 0 && chance >= LIKELY_OPPONENT)
    })
}

/// The draft with the player's own corrections in it, as the engine should see it.
fn informed(s: &State) -> Cow<'_, LcuState> {
    let lcu = &s.lcu;
    let Some(role) = role(s) else {
        return Cow::Borrowed(lcu);
    };
    let chosen = s.draft.choices.opponent;
    let roles_hidden = !lcu.has_roles && advisable(lcu);
    if chosen.is_none() && !roles_hidden && lcu.local_role == Some(role) {
        return Cow::Borrowed(lcu);
    }
    let mut lcu = lcu.clone();
    lcu.has_roles |= roles_hidden;
    if lcu.local_role != Some(role) {
        // Whoever had this role swapped with the player.
        let before = lcu.local_role.replace(role);
        for ally in &mut lcu.allies {
            if ally.is_local {
                ally.role = Some(role);
            } else if ally.role == Some(role) {
                ally.role = before;
            }
        }
    }
    if let Some(id) = chosen.filter(|id| lcu.enemies.iter().any(|e| e.champion_id == *id)) {
        for enemy in &mut lcu.enemies {
            if enemy.champion_id == id {
                enemy.role = Some(role);
            } else if enemy.role == Some(role) {
                enemy.role = None;
            }
        }
    }
    Cow::Owned(lcu)
}

/// The pick to lead with. A champion the player knows comes before a stronger one they don't.
fn top_pick(s: &State) -> Option<&Suggestion> {
    let picks = &s.draft.advice.picks;
    picks.iter().find(|p| p.in_pool).or(picks.first())
}

/// The possible ban in focus: the one being looked at, else the worst.
fn top_threat(s: &State) -> Option<&Suggestion> {
    let bans = &s.draft.advice.bans;
    bans.iter().find(|b| Some(b.champion_id) == s.draft.choices.threat).or(bans.first())
}

/// The champion in focus: the one being previewed, else the player's own, else the top suggestion.
fn focus(s: &State) -> Option<i64> {
    s.draft.choices.preview.or_else(|| local_champion(&s.lcu)).or_else(|| {
        (step(s) != Step::Ban && advisable(&s.lcu)).then(|| top_pick(s).map(|p| p.champion_id)).flatten()
    })
}

fn suggestion(s: &State, id: i64) -> Option<&Suggestion> {
    let advice = &s.draft.advice;
    advice.picks.iter().chain(&advice.current).find(|p| p.champion_id == id)
}

fn lane_stat(s: &State, id: i64, role: Role) -> Option<&LaneStat> {
    s.draft.lanes.iter().find(|l| l.champion_id == id && l.role == role)
}

/// The role to load a build for. Without one from the draft, where the champion is played most.
fn build_role(s: &State, id: Option<i64>) -> Role {
    role(s)
        .or_else(|| {
            let played = s.draft.lanes.iter().filter(|l| Some(l.champion_id) == id);
            played.max_by_key(|l| l.games).map(|l| l.role)
        })
        .unwrap_or(s.role)
}

/// Whether the build on screen is for a champion the player only looked at.
pub fn previewing(s: &State) -> bool {
    on_screen(s)
        && local(&s.lcu).and_then(|l| l.champion_key.as_deref()) != Some(s.champ_key.as_str())
}

/// Whether `now` is another draft than `before`. The window may have been hidden in between, so the
/// end of the old draft can go unseen, and the client doesn't always say which game a draft is for.
fn is_new_draft(before: &LcuState, now: &LcuState) -> bool {
    if !now.in_champ_select || !before.in_champ_select {
        return now.in_champ_select;
    }
    let known = before.draft_id != 0 && now.draft_id != 0;
    let bans = |lcu: &LcuState, id: &i64| lcu.ally_bans.contains(id) || lcu.enemy_bans.contains(id);
    let ban_lost = before.ally_bans.iter().chain(&before.enemy_bans).any(|id| !bans(now, id));
    let seats = |lcu: &LcuState| -> Vec<i64> {
        let slots = lcu.allies.iter().chain(&lcu.enemies);
        slots.filter(|p| p.state == PickState::Locked).map(|p| p.cell_id).collect()
    };
    let (locked_before, locked_now) = (seats(before), seats(now));
    let pick_lost = locked_before.iter().any(|seat| !locked_now.contains(seat));
    let was_picking = matches!(before.phase, DraftPhase::Picking | DraftPhase::Final);
    let restarted = match now.phase {
        DraftPhase::Planning => was_picking,
        // Tournament drafts ban again after the first picks, which stay locked.
        DraftPhase::Banning => was_picking && locked_before.is_empty(),
        DraftPhase::Picking | DraftPhase::Final => false,
    };
    known && before.draft_id != now.draft_id || ban_lost || pick_lost || restarted
}

/// Whether two polls show the same draft, whatever the time left.
fn same_draft(a: &LcuState, b: &LcuState) -> bool {
    a.connected == b.connected
        && a.in_champ_select == b.in_champ_select
        && a.draft_id == b.draft_id
        && a.phase == b.phase
        && a.has_roles == b.has_roles
        && a.local_role == b.local_role
        && a.allies == b.allies
        && a.enemies == b.enemies
        && a.ally_bans == b.ally_bans
        && a.enemy_bans == b.enemy_bans
        && a.pickable == b.pickable
        && a.mastery == b.mastery
        && a.summoner == b.summoner
}

// ---------------------------------------------------------------------------------------------
// Loading and advice
// ---------------------------------------------------------------------------------------------

/// Called when the screen is shown. Loads what is missing.
pub fn open(s: &mut State) {
    load_lanes(s);
    if on_screen(s) {
        update(s);
    }
}

/// Rank, patch or account changed: drop what depended on them. The caller reopens the tab on screen.
pub fn filters_changed(s: &mut State) {
    let d = &mut s.draft;
    d.lanes_worker.cancel();
    d.lanes.clear();
    d.lanes_error = None;
    for fetch in &mut d.fetches {
        fetch.worker.cancel();
        fetch.job = None;
    }
    d.failed.clear();
    d.book.clear();
    d.dated.clear();
    d.advice = Advice::default();
}

fn load_lanes(s: &mut State) {
    if s.draft.lanes.is_empty() {
        ask_for_lanes(s);
    }
}

fn ask_for_lanes(s: &mut State) {
    if s.is_scene || s.draft.lanes_worker.is_pending() {
        return;
    }
    let Some(dd) = s.dd.clone() else { return };
    s.draft.lanes_error = None;
    s.draft.from = ANSWERS.edition();
    let (rank, scope) = (s.rank, s.scope);
    s.draft
        .lanes_worker
        .request((dd, s.account.clone()), move |(dd, auth)| fetch_lanes(&dd, rank, scope, &auth));
}

/// Asks again for the numbers behind the advice when there may be newer ones. The advice stands
/// until they land.
fn renew(s: &mut State) {
    if !on_screen(s) || s.draft.lanes.is_empty() || s.draft.loading() || s.draft.from == ANSWERS.edition() {
        return;
    }
    s.draft.dated = s.draft.book.keys().copied().collect();
    ask_for_lanes(s);
    load_pairings(s);
}

/// Gives every idle request slot the next most useful pairing.
fn load_pairings(s: &mut State) {
    if s.is_scene || !on_screen(s) || s.draft.lanes.is_empty() {
        return;
    }
    let (Some(dd), Some(role)) = (s.dd.clone(), role(s)) else { return };
    if s.draft.fetches.iter().all(|f| f.job.is_some()) {
        return;
    }
    let mut next = wanted(&informed(s), role, &s.draft.lanes, &s.draft.book);
    let d = &mut s.draft;
    next.extend(&d.dated);
    next.retain(|job| !d.failed.contains(job) && d.fetches.iter().all(|f| f.job != Some(*job)));
    let (rank, scope) = (s.rank, s.scope);
    for (fetch, (id, role)) in d.fetches.iter_mut().filter(|f| f.job.is_none()).zip(next) {
        d.dated.retain(|job| *job != (id, role));
        fetch.job = Some((id, role));
        fetch.worker.request((dd.clone(), s.account.clone()), move |(dd, auth)| {
            fetch_pairings(&dd, id, role, rank, scope, &auth)
        });
    }
}

/// Lists keep their order while pairings are still arriving, so rows don't move under the pointer.
fn recompute(s: &mut State, reorder: bool) {
    let mut advice = advise(&informed(s), role(s), &s.draft.lanes, &s.draft.book);
    if !reorder {
        keep_order(&s.draft.advice.picks, &mut advice.picks);
        keep_order(&s.draft.advice.bans, &mut advice.bans);
    }
    s.draft.advice = advice;
}

/// Puts `new` in the order of `old`. Champions that weren't there before follow, best first.
fn keep_order(old: &[Suggestion], new: &mut [Suggestion]) {
    new.sort_by_cached_key(|n| {
        old.iter().position(|o| o.champion_id == n.champion_id).unwrap_or(usize::MAX)
    });
}

/// The draft, the lane statistics or one of the player's choices changed.
fn update(s: &mut State) {
    recompute(s, true);
    load_pairings(s);
    sync_build(s);
}

/// Loads the build for the champion, role and opponent in focus, unless it's already there.
fn sync_build(s: &mut State) {
    if !on_screen(s) {
        return;
    }
    // Until its matchups are in, the top suggestion may still change.
    let settled = s.draft.choices.preview.is_some() || local_champion(&s.lcu).is_some() || !s.draft.loading();
    let (Some(dd), Some(id)) = (s.dd.clone(), focus(s).filter(|_| settled)) else { return };
    let role = build_role(s, Some(id));
    let key = dd.champ_key(id);
    let (vs_name, vs_key) = opponent(s)
        .map(|o| (o.champion_name.clone(), o.champion_key.clone().unwrap_or_default()))
        .unwrap_or_default();
    let known = s.shown_report().is_some() || s.build_load == Load::Loading || s.build_error.is_some();
    if known && s.champ_key == key && s.role == role && s.vs_key == vs_key {
        return;
    }
    // Recommended builds don't depend on the opponent, so the chosen one stays when only that changed.
    if s.champ_key != key || s.role != role {
        show_champion(s, &dd.champ_name(id), &key);
    }
    s.role = role;
    s.vs_name = vs_name;
    s.vs_key = vs_key;
    request_builds(s);
}

/// Takes a fresh look at the League client. True when something on screen changed.
pub fn follow(s: &mut State, lcu: LcuState, now: f64) -> bool {
    // The client can be too busy to answer once in a while. One missed answer doesn't end a draft.
    if !lcu.connected && s.lcu.in_champ_select && !s.draft.missed_poll {
        s.draft.missed_poll = true;
        return false;
    }
    s.draft.missed_poll = false;
    let before = std::mem::replace(&mut s.lcu, lcu);
    let started = is_new_draft(&before, &s.lcu);
    let new_turn = started || s.lcu.phase != before.phase;
    set_deadline(s, now, new_turn);
    if same_draft(&before, &s.lcu) {
        return false;
    }

    if started || !s.lcu.in_champ_select {
        s.draft.choices = Choices::default();
        s.draft.advice = Advice::default();
        // The last draft's champions, which this one has no use for.
        s.draft.book.clear();
        s.draft.dated.clear();
    }
    // The client's news is fresher than a role set by hand, and the opponent was for the old lane.
    if s.lcu.local_role != before.local_role {
        s.draft.choices.role = None;
        s.draft.choices.opponent = None;
    }
    if auto_step(&s.lcu) != auto_step(&before) {
        s.draft.choices.step = None;
    }
    let (lcu, choices) = (&s.lcu, &mut s.draft.choices);
    let gone = |id: i64| {
        lcu.ally_bans.contains(&id)
            || lcu.enemy_bans.contains(&id)
            || lcu.allies.iter().chain(&lcu.enemies).any(|p| p.champion_id == id && p.state == PickState::Locked)
    };
    if local_champion(lcu) != local_champion(&before) || locked(lcu) || choices.preview.is_some_and(gone) {
        choices.preview = None;
    }
    s.draft.failed.clear();
    if started && s.tab != Tab::ChampSelect {
        s.say("Champ select has started. Open Champ select for bans, picks and your build.", true);
    }
    if on_screen(s) {
        update(s);
    }
    true
}

fn set_deadline(s: &mut State, now: f64, new_turn: bool) {
    let left = s.lcu.time_left_ms;
    if !s.lcu.in_champ_select || left <= 0 {
        s.draft.deadline = None;
        return;
    }
    let at = now + left as f64 / 1000.0;
    if new_turn || s.draft.deadline.is_none_or(|old| (old - at).abs() > RESYNC_SECONDS) {
        s.draft.deadline = Some(at);
    }
}

/// Counts down once a second while the draft is on screen.
fn tick_clock(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if !on_screen(s) || !tx.window_visible() {
        return false;
    }
    let seconds = s.draft.deadline.map(|at| (at - now).ceil().max(0.0) as u32);
    if let (Some(at), Some(left @ 1..)) = (s.draft.deadline, seconds) {
        // Just past the boundary, so rounding can't show the same second again.
        tx.wake_at(at - f64::from(left - 1) + 0.01);
    }
    std::mem::replace(&mut s.draft.seconds, seconds) != seconds
}

/// Takes finished background work. True when something changed on screen.
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(result) = s.draft.lanes_worker.take() {
        match result {
            Ok(lanes) => s.draft.lanes = lanes,
            Err(_) if !s.draft.lanes.is_empty() => {}
            Err(e) => s.draft.lanes_error = Some(e),
        }
        if on_screen(s) {
            changed = true;
            update(s);
        }
    }
    if s.draft.collect() && on_screen(s) {
        changed = true;
        load_pairings(s);
        let settled = !s.draft.loading();
        recompute(s, settled);
        sync_build(s);
    }
    renew(s);
    changed | tick_clock(s, now, tx)
}

// ---------------------------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------------------------

/// Sets the player's role for this draft. False when there's no draft on screen to set it for.
pub fn choose_role(s: &mut State, role: Role) -> bool {
    if !on_screen(s) {
        return false;
    }
    if self::role(s) != Some(role) {
        s.draft.choices.opponent = None;
    }
    s.draft.choices.role = Some(role);
    update(s);
    true
}

/// Choosing the same enemy again goes back to the likely one.
fn choose_opponent(s: &mut State, id: i64) {
    let choice = &mut s.draft.choices.opponent;
    *choice = (*choice != Some(id)).then_some(id);
    update(s);
}

/// Shows a champion's reasons and build without touching the League client. False when there's no
/// pick left to make.
pub fn preview(s: &mut State, key: &str) -> bool {
    if !on_screen(s) || locked(&s.lcu) || !advisable(&s.lcu) {
        return false;
    }
    let Some((id, _)) = s.dd.as_ref().and_then(|d| d.resolve_champion(key)) else {
        return false;
    };
    s.draft.choices.preview = Some(id);
    if step(s) == Step::Ban {
        s.draft.choices.step = Some(Step::Pick);
    }
    sync_build(s);
    true
}

fn look_at_threat(s: &mut State, id: i64) {
    s.draft.choices.threat = Some(id);
}

fn toggle_preview(s: &mut State, id: i64) {
    let choice = &mut s.draft.choices.preview;
    *choice = (*choice != Some(id)).then_some(id);
    sync_build(s);
}

fn show_step(s: &mut State, step: Step) {
    s.draft.choices.step = Some(step);
    sync_build(s);
}

fn retry(s: &mut State) {
    s.draft.failed.clear();
    open(s);
}

fn pick_role(s: &mut State, role: Role) {
    choose_role(s, role);
}

// ---------------------------------------------------------------------------------------------
// Page
// ---------------------------------------------------------------------------------------------

const PAGE_GAP: f32 = 16.0;
/// Between a page's name and its controls.
const HEADER_GAP: f32 = 12.0;
const TITLE_H: f32 = 43.0;

/// Height left under the board on the first screen.
fn room_below(c: &Ctx) -> f32 {
    const MARGIN: f32 = 12.0;
    let board = BOARD_HEAD + BOARD_GAP + card_size(c).1 + CAPTION_GAP + CAPTION_H;
    c.h - (PAGE_TOP + TITLE_H + HEADER_GAP + CONTROL_H + PAGE_GAP + board + PAGE_GAP + MARGIN)
}

pub fn view(c: &Ctx) -> El {
    let s = c.s;
    if !s.lcu.in_champ_select {
        return waiting(c);
    }
    let (key, content) = match step(s) {
        Step::Ban => ("step-ban", advice_gap(c).unwrap_or_else(|| ban_step(c))),
        Step::Pick => ("step-pick", advice_gap(c).unwrap_or_else(|| pick_step(c))),
        Step::Build => ("step-build", build_step(c)),
    };
    let body = col()
        .w_full()
        .pt(PAGE_TOP)
        .pb(48.0)
        .gap(PAGE_GAP)
        .child(header(c))
        .child(board(c))
        .child(col().key(key).w_full().transition(Transition::none()).child(content));
    c.page(body)
}

fn champ_name(s: &State, id: i64) -> String {
    s.dd.as_ref().map(|d| d.champ_name(id)).unwrap_or_default()
}

fn portrait(c: &Ctx, id: i64, size: f32) -> El {
    let key = c.s.dd.as_ref().map(|d| d.champ_key(id)).unwrap_or_default();
    c.portrait(&key, &champ_name(c.s, id), size)
}

fn header(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let now = step(s);
    let title = match (now, focus(s), opponent(s)) {
        (Step::Ban, ..) => "Who should you ban?".to_string(),
        (Step::Pick, ..) => "What should you pick?".to_string(),
        (Step::Build, Some(id), Some(enemy)) => {
            format!("How to play {} against {}", champ_name(s, id), enemy.champion_name)
        }
        (Step::Build, Some(id), None) => format!("How to play {}", champ_name(s, id)),
        (Step::Build, None, _) => "Waiting for your champion".to_string(),
    };
    // Blind pick and ARAM hide what an estimate is made of.
    let chances =
        (now == Step::Build && advisable(&s.lcu)).then(|| focus(s).and_then(|id| suggestion(s, id))).flatten();
    let steps = (advisable(&s.lcu) && !locked(&s.lcu)).then(|| {
        segments([(Step::Ban, "Ban"), (Step::Pick, "Pick"), (Step::Build, "Build")].map(|(step, label)| {
            segment("draft-step", &format!("draft-step-{label}"), None, Some(label), step == now, p, move |s: &mut State| {
                show_step(s, step);
            })
        }))
    });
    // With no role yet, nothing is selected.
    let active = role(s).unwrap_or(if advisable(&s.lcu) { Role::All } else { build_role(s, focus(s)) });
    let name = row()
        .w_full()
        .h(TITLE_H)
        .gap(16.0)
        .items_center()
        .child(text(&title).font(ty::TITLE).color(p.text).truncate().help_when_truncated(&title).grow(1.0).shrink())
        .children(chances.map(|pick| estimate(pick.winrate, p)));
    let controls = row()
        .w_full()
        .h(CONTROL_H)
        .gap(8.0)
        .items_center()
        .children(steps)
        .child(c.role_control("draft-role", &Role::ALL_PLAYABLE, active, pick_role))
        .child(el().grow(1.0))
        .child(filters_button(c));
    col().w_full().gap(HEADER_GAP).child(name).child(controls)
}

/// An estimated win rate as the number to look at, with what it is beside it.
fn estimate(winrate: f64, p: &Palette) -> El {
    row()
        .shrink_by(0.0)
        .items_center()
        .gap(12.0)
        .help(ESTIMATE_HINT)
        .child(
            col()
                .gap(5.0)
                .child(text(percent(winrate)).font(ty::FIGURE).color(winrate_color(winrate, p)))
                .child(winrate_signal(winrate, 12.0, p)),
        )
        .child(text("Estimated\nwin rate").font(ty::SMALL.lh(16.0)).color(p.muted))
}

// ---------------------------------------------------------------------------------------------
// Board
// ---------------------------------------------------------------------------------------------

const BOARD_HEAD: f32 = 24.0;
const BOARD_GAP: f32 = 8.0;
const CLOCK_W: f32 = 100.0;
const CAPTION_H: f32 = 16.0;
/// Space between a card and its caption.
const CAPTION_GAP: f32 = 7.0;
/// Riot's loading art is this much taller than it is wide.
const ART_RATIO: f32 = 1.82;
const CARD_RADIUS: f32 = 12.0;
/// The countdown turns magenta below this many seconds.
const HURRY: u32 = 10;

fn card_size(c: &Ctx) -> (f32, f32) {
    let w = ((c.content_w() - CLOCK_W - BOARD_GAP * 8.0) / 10.0).min(124.0);
    // Once the pick is made, the room belongs to the build.
    let share = if step(c.s) == Step::Build { 0.15 } else { 0.19 };
    (w, (w * ART_RATIO).min(c.h * share))
}

fn board(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let (w, h) = card_size(c);
    let team_w = w * 5.0 + BOARD_GAP * 4.0;
    let right = if advisable(&s.lcu) {
        team(c, true, w, h)
    } else {
        // Sits where the enemy cards would.
        col().pt(BOARD_HEAD + BOARD_GAP).child(
            col()
                .h(h)
                .px(20.0)
                .gap(6.0)
                .justify_center()
                .radius(CARD_RADIUS)
                .fill(p.panel)
                .border(1.0, p.line)
                .child(heading("Enemy picks are hidden", p))
                .child(
                    text("ARAM and blind pick don't show them, so there are no suggestions. Your champion's build is below.")
                        .font(ty::BODY)
                        .color(p.muted)
                        .wrap(),
                ),
        )
    };
    row()
        .w_full()
        .items_start()
        .justify_between()
        .child(team(c, false, w, h).w(team_w))
        .child(clock(c).w(CLOCK_W).h(BOARD_HEAD + BOARD_GAP + h))
        .child(right.w(team_w))
}

fn clock(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let (who, what) = turn(&s.lcu);
    let mine = local(&s.lcu).is_some_and(|l| l.acting);
    col()
        .pt(BOARD_HEAD + BOARD_GAP)
        .items_center()
        .justify_center()
        .gap(3.0)
        .child(match s.draft.seconds {
            Some(left) => {
                text(left.to_string()).font(ty::FIGURE_LARGE).color(if left < HURRY { p.bad } else { p.text })
            }
            None => text("vs").font(ty::SECTION).color(p.faint),
        })
        .child(text(who).font(ty::LABEL_STRONG).color(if mine { p.good } else { p.muted }))
        .child(text(what).font(ty::SMALL).color(p.faint))
}

/// Whose turn it is, and to do what.
fn turn(lcu: &LcuState) -> (&'static str, &'static str) {
    let (to_do, doing) = match lcu.phase {
        DraftPhase::Planning => return ("Planning", "before bans"),
        DraftPhase::Final => return ("All set", "starting soon"),
        DraftPhase::Banning => ("to ban", "banning"),
        DraftPhase::Picking => ("to pick", "picking"),
    };
    let acting = |team: &[DraftSlot]| team.iter().any(|p| p.acting);
    match (acting(&lcu.allies), acting(&lcu.enemies)) {
        _ if local(lcu).is_some_and(|l| l.acting) => ("Your turn", to_do),
        (true, true) => ("Both teams", doing),
        (true, false) => ("Your team", doing),
        (false, true) => ("Enemy team", doing),
        (false, false) => ("Waiting", "for the next turn"),
    }
}

fn team(c: &Ctx, enemy: bool, w: f32, h: f32) -> El {
    const BAN: f32 = 22.0;
    let (s, p) = (c.s, &c.p);
    let (slots, bans) = if enemy { (&s.lcu.enemies, &s.lcu.enemy_bans) } else { (&s.lcu.allies, &s.lcu.ally_bans) };
    let label = text(if enemy { "Enemy team" } else { "Your team" }).font(ty::LABEL_STRONG).color(p.muted);
    let mut banned = row().gap(4.0).items_center();
    if s.lcu.phase == DraftPhase::Banning || !bans.is_empty() {
        banned = banned
            .child(el().pr(4.0).child(text("Bans").font(ty::SMALL).color(p.faint)))
            .children((0..BANS_PER_TEAM).map(|i| match bans.get(i) {
                Some(&id) if id > 0 => portrait(&c.greyed(100), id, BAN)
                    .opacity(0.65)
                    .help(format!("{} is banned", champ_name(s, id))),
                _ => el().size(BAN, BAN).radius(6.0).fill(p.panel).border(1.0, p.line),
            }));
    }
    let head = row().w_full().h(BOARD_HEAD).items_center().justify_between();
    col()
        .gap(BOARD_GAP)
        .child(if enemy { head.child(banned).child(label) } else { head.child(label).child(banned) })
        .child(
            row()
                .gap(BOARD_GAP)
                .items_start()
                .children(slots.iter().enumerate().map(|(i, slot)| card(c, slot, i, enemy, w, h))),
        )
}

/// Champion art with its name on a shade at the bottom, like the cards on Coachless's front page.
fn champion_art(c: &Ctx, key: &str, w: f32, h: f32, name: El) -> El {
    let shade = Color::srgb(0x080809);
    el().size(w, h)
        .radius(CARD_RADIUS)
        .clip_rounded(CARD_RADIUS)
        .child(c.loading_art(key, "", w, h, CARD_RADIUS))
        .child(
            col()
                .pin(Some(0.0), None, Some(0.0), Some(0.0))
                .pt(h * 0.16)
                .linear_gradient(PI, [(0.0, shade.alpha(0.0)), (0.45, shade.alpha(0.78)), (1.0, shade.alpha(0.95))])
                .child(name),
        )
}

/// A word in the corner of a champion's art.
fn art_label(label: &str, p: &Palette) -> El {
    el().pin(Some(7.0), Some(7.0), None, None)
        .h(20.0)
        .px(7.0)
        .radius(8.0)
        .center()
        .fill(p.bg.alpha(0.72))
        .child(text(label).font(ty::SMALL).color(p.text))
}

/// The edge of a champion's card, drawn over its art.
fn art_edge(width: f32, color: Color) -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).radius(CARD_RADIUS).border(width, color).inert()
}

fn card(c: &Ctx, slot: &DraftSlot, i: usize, enemy: bool, w: f32, h: f32) -> El {
    let (s, p) = (c.s, &c.p);
    let picked = slot.champion_id > 0;
    let facing = enemy && picked && opponent(s).is_some_and(|o| o.champion_id == slot.champion_id);
    let banning = s.lcu.phase == DraftPhase::Banning;
    let label = match (slot.acting, slot.is_local) {
        (true, true) => Some(if banning { "Your ban" } else { "Your pick" }),
        (true, false) => Some(if banning { "Banning" } else { "Picking" }),
        (false, true) => Some("You"),
        (false, false) => facing.then_some("Your lane"),
    };
    let side = if slot.is_local { Some(p.good) } else { facing.then_some(p.bad) };

    let mut tile = el()
        .key(format!("{}-{i}", if enemy { "enemy" } else { "ally" }))
        .size(w, h)
        .radius(CARD_RADIUS)
        .fill(p.panel);
    if picked {
        let key = slot.champion_key.as_deref().unwrap_or_default();
        let name = text(&slot.champion_name).font(if w < 88.0 { ty::SMALL } else { ty::LABEL_STRONG }).color(p.text);
        // Only names of two words can take a second line.
        let name = if slot.champion_name.contains(' ') { name.wrap().max_lines(2) } else { name.truncate() };
        let name = el().w_full().px(8.0).pb(8.0).child(name.shrink().help_when_truncated(&slot.champion_name));
        tile = if slot.state == PickState::Hovering {
            let unsure = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(Color::BLACK.alpha(0.42)).inert();
            tile.child(champion_art(&c.greyed(30), key, w, h, name).child(unsure))
                .help(format!("{} isn't locked in yet", slot.champion_name))
        } else {
            tile.child(champion_art(c, key, w, h, name))
        };
    } else if let Some(role) = slot.role {
        let color = if slot.is_local { p.good } else { p.outline };
        tile = tile.center().child(role_icon_el(role, 24.0, color));
    }
    tile = tile.children(label.map(|label| art_label(label, p)));
    tile = match side {
        Some(color) => tile.shadow(0.0, 28.0, color.alpha(0.24)).child(art_edge(1.5, color)),
        None if slot.acting => tile.child(art_edge(1.0, p.faint)),
        None => tile.child(art_edge(1.0, if picked { p.outline } else { p.line })),
    };

    let guesses = s.draft.advice.enemy_roles.get(i).filter(|_| enemy && picked).map_or(&[][..], Vec::as_slice);
    if enemy && picked {
        let id = slot.champion_id;
        let likely = role_summary(slot, guesses);
        tile = pressable(tile, p, move |s: &mut State| choose_opponent(s, id))
            .checked(facing)
            .hover_brightness(1.1)
            .label(if likely.is_empty() {
                format!("{}. Set as your lane opponent", slot.champion_name)
            } else {
                format!("{}, likely {likely}. Set as your lane opponent", slot.champion_name)
            })
            .help(if facing { "Your lane opponent" } else { "Set as your lane opponent" });
    }
    let caption = row().w_full().h(CAPTION_H).gap(4.0).items_center().justify_center();
    let sure = slot.role.or_else(|| guesses.first().filter(|best| best.chance >= SURE_ROLE).map(|best| best.role));
    let caption = match sure {
        Some(role) => {
            let color = side.unwrap_or(p.muted);
            caption
                .child(role_icon_el(role, 13.0, color))
                .child(text(role.label()).font(ty::SMALL).color(color))
        }
        None => caption.help(role_summary(slot, guesses)).children(guesses.iter().take(2).enumerate().map(|(n, guess)| {
            // Two of them only just fit under the narrowest cards.
            let color = if n == 0 { side.unwrap_or(p.muted) } else { p.faint };
            row()
                .shrink_by(0.0)
                .gap(2.0)
                .items_center()
                .child(role_icon_el(guess.role, 11.0, color))
                .child(text(format!("{:.0}%", guess.chance * 100.0)).font(ty::NUM_TINY).color(color))
        })),
    };
    // Without roles there is nothing to say under any card.
    col().w(w).gap(CAPTION_GAP).child(tile).children(advisable(&s.lcu).then_some(caption))
}

/// `"Mid 70%, Top 30%"`, or just the role when it's known.
fn role_summary(slot: &DraftSlot, guesses: &[RoleGuess]) -> String {
    let chance = |guess: &RoleGuess| format!("{} {:.0}%", guess.role.label(), guess.chance * 100.0);
    match slot.role {
        Some(role) => role.label().into(),
        None => guesses.iter().map(chance).collect::<Vec<_>>().join(", "),
    }
}

// ---------------------------------------------------------------------------------------------
// Ban and pick
// ---------------------------------------------------------------------------------------------

/// Why there's no advice to show yet, if there isn't.
fn advice_gap(c: &Ctx) -> Option<El> {
    let (s, p) = (c.s, &c.p);
    if role(s).is_none() {
        let roles = c.role_control("ask-role", &Role::ALL_PLAYABLE, Role::All, pick_role);
        let body = "League hasn't given you a role. Choose one to see bans and picks for it.";
        return Some(empty_state("Which role are you playing?", body, Some(roles), p));
    }
    if let Some(error) = &s.draft.lanes_error {
        let again = button("retry-draft", Some(&icons::REFRESH), "Try again", p, retry);
        return Some(empty_state("Couldn't load win rates", error, Some(again), p));
    }
    let (title, body) = lanes_gap(&s.draft)?;
    Some(if s.draft.loading() { c.loading(title, body) } else { empty_state(title, body, None, p) })
}

/// What to say while there are no lane win rates.
fn lanes_gap(d: &Draft) -> Option<(&'static str, &'static str)> {
    if !d.lanes.is_empty() {
        None
    } else if d.lanes_worker.is_busy() {
        Some(("Loading win rates", "Suggestions appear here in a moment."))
    } else {
        Some(("Not enough games yet", "Try an older patch or more ranks."))
    }
}

/// Says when numbers are still improving, or can't.
fn progress(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    if s.draft.loading() {
        return if s.slow { text("Checking matchups").font(ty::SMALL).color(p.faint) } else { el() };
    }
    if s.draft.failed.is_empty() {
        return el();
    }
    quiet_button("retry-matchups", None, "Retry matchups", p, retry)
        .help("Suggestions use lane win rates where matchups are missing")
}

fn lane_word(role: Role) -> String {
    role.label().to_lowercase()
}

/// Explains an estimate wherever one is shown.
const ESTIMATE_HINT: &str = "Starts at 50% and adds each reason's points. A guide, not a promise.";

fn percent(value: f64) -> String {
    format!("{value:.1}%")
}

/// The list to choose from beside the champion in focus. Bans and picks share it, so the page holds
/// still while the draft moves on.
fn beside(c: &Ctx, list: El, focus: El) -> El {
    let side = if c.compact() { 328.0 } else { 372.0 };
    el().w_full()
        .grid_columns(&[GridTrack::minmax(GridTrack::fixed(0.0), GridTrack::fr(1.0)), GridTrack::fixed(side)])
        .gap(if c.compact() { 16.0 } else { 20.0 })
        .items_start()
        .child(list.w_full().min_w(0.0))
        .child(focus.sticky_top(TITLEBAR_H + 12.0).instant_changes())
}

/// A table card: what its rows are, the names of their columns, and the rows.
fn group(c: &Ctx, key: &str, title: &str, note: El, columns: impl IntoIterator<Item = El>, rows: Vec<El>) -> El {
    let p = &c.p;
    let labels = row()
        .w_full()
        .h(GROUP_H)
        .px(ROW_PAD)
        .items_center()
        .child(text(title).font(ty::BODY_STRONG).color(p.text).shrink_by(0.0))
        .child(row().grow(1.0).shrink().min_w(0.0).pl(12.0).child(note))
        .children(columns);
    let last = rows.len().saturating_sub(1);
    let rows = rows.into_iter().enumerate().map(|(i, row)| {
        // The last row follows the card's corners.
        if i == last { row.corners([0.0, 0.0, 17.0, 17.0]) } else { row.border_sides([0.0, 0.0, 1.0, 0.0], p.rule) }
    });
    col().key(key).w_full().child(sticky_labels(labels, p)).child(table_body(p).children(rows))
}

fn column(w: f32, content: El) -> El {
    row().w(w).shrink_by(0.0).justify_end().child(content)
}

fn column_label(c: &Ctx, w: f32, label: &str, help: &str) -> El {
    column(w, text(label).font(ty::SMALL).color(c.p.muted).help(help))
}

/// The label of the column the rows are ordered by.
fn sorted_label(c: &Ctx, w: f32, label: &str, help: &str) -> El {
    let label = text(label).font(ty::SMALL).color(c.p.text);
    column(w, row().gap(5.0).items_center().help(help).child(sort_mark(&c.p)).child(label))
}

/// A champion to choose, with why in a few words. Numbers go in columns after it. The one to go for
/// has a `lead`: a word for it, in the colour that outlines the row.
fn champion_row(c: &Ctx, key: String, id: i64, why: &str, on: bool, lead: Option<(&str, Color)>) -> El {
    let p = &c.p;
    let name = champ_name(c.s, id);
    row()
        .key(key)
        .w_full()
        .h(ROW_H)
        .px(ROW_PAD)
        .items_center()
        .fill(if on { p.raised } else { Color::TRANSPARENT })
        .children(lead.map(|(_, color)| {
            el().pin(Some(4.0), Some(3.0), Some(4.0), Some(4.0))
                .radius(12.0)
                .fill(color.alpha(if on { 0.12 } else { 0.06 }))
                .border(1.0, color.alpha(if on { 1.0 } else { 0.5 }))
                .inert()
        }))
        .child(portrait(c, id, 34.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .px(12.0)
                .gap(1.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(
                            text(&name).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(&name).shrink(),
                        )
                        .children(lead.map(|(word, color)| tag(word, color).shrink_by(0.0))),
                )
                .child(text(why).font(ty::SMALL).color(p.faint).truncate().help_when_truncated(why)),
        )
}

/// Rows the arrow keys move through, choosing as they go.
fn rows_of(groups: impl IntoIterator<Item = El>) -> El {
    col().role("list").w_full().gap(GROUPS_GAP).focus_group().focus_follows().instant_changes().children(groups)
}

const BAN_RATE_W: f32 = 78.0;
const BAN_PICKED_W: f32 = 78.0;
const BAN_THREAT_W: f32 = 86.0;

fn ban_step(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let Some(role) = role(s) else { return el() };
    let bans = &s.draft.advice.bans;
    let Some(shown) = top_threat(s) else {
        return empty_state("No bans stand out", "Nothing in your lane is worth a ban over the rest.", None, p);
    };
    let threat_of = |ban: &Suggestion| lane_stat(s, ban.champion_id, ban.role).map_or(0.0, |l| threat(ban, l));
    let worst = bans.iter().map(threat_of).fold(f64::EPSILON, f64::max);
    let columns = [
        if local_champion(&s.lcu).is_some() {
            column_label(c, BAN_RATE_W, "Beats you", "How often it should win against the champion you're showing")
        } else {
            column_label(c, BAN_RATE_W, "Win rate", "Against everyone")
        },
        column_label(c, BAN_PICKED_W, "Picked", "Games it shows up in"),
        sorted_label(c, BAN_THREAT_W, "Threat", "How often it shows up, times how much it wins"),
    ];
    let rows = bans.iter().take(BAN_ROWS).enumerate().map(|(i, ban)| {
        let id = ban.champion_id;
        let lane = lane_stat(s, id, ban.role);
        let on = shown.champion_id == id;
        let why = ban_reason(s, ban, lane).0;
        let (picked, picked_color) =
            lane.map_or_else(|| ("\u{2013}".into(), p.faint), |l| (percent(l.pick_rate), rate_color(l.pick_rate, p)));
        let line = champion_row(c, format!("ban-{id}"), id, &why, on, (i == 0).then_some(("Ban this", p.bad)));
        list_row(line, p, move |s: &mut State| look_at_threat(s, id))
            .checked(on)
            .label(format!("{}, {why}", champ_name(s, id)))
            .child(column(BAN_RATE_W, text(percent(ban.winrate)).font(ty::NUM).color(their_winrate(ban.winrate, p))))
            .child(column(BAN_PICKED_W, text(picked).font(ty::NUM).color(picked_color)))
            .child(column(BAN_THREAT_W, threat_steps(threat_of(ban) / worst, p)))
    });
    let title = format!("Threats in {}", lane_word(role));
    let list = rows_of([group(c, "threats", &title, progress(c), columns, rows.collect())]);
    beside(c, list, threat_card(c, shown))
}

/// What an enemy wins is what the player loses.
fn their_winrate(rate: f64, p: &Palette) -> Color {
    wpa_color(Some(50.0 - rate), p)
}

/// How a threat compares with the worst one on the list, in the five steps of a signal.
fn threat_steps(share: f64, p: &Palette) -> El {
    signal(((share * STEPS as f64).round() as usize).clamp(1, STEPS), p.bad, 12.0)
}

/// The one thing that best explains a ban. A matchup comes with what it costs the player, so its
/// points are negative.
fn ban_reason(s: &State, ban: &Suggestion, lane: Option<&LaneStat>) -> (String, Option<f64>) {
    let beaten = ban.reasons.iter().find_map(|r| match r {
        Reason::Against { champion_id, points, .. } if *points >= NOTABLE_POINTS => Some((*champion_id, *points)),
        _ => None,
    });
    if let Some((id, points)) = beaten {
        return (format!("Beats your {}", champ_name(s, id)), Some(-points));
    }
    let lane_name = lane_word(ban.role);
    let strong = lane.is_some_and(|l| l.winrate >= STRONG_WINRATE);
    let popular = lane.is_some_and(|l| l.pick_rate >= POPULAR_PICK_RATE);
    let why = match (strong, popular) {
        (true, true) => format!("Strong and popular in {lane_name}"),
        (true, false) => format!("Wins more than it loses in {lane_name}"),
        (false, true) => format!("Very common in {lane_name}"),
        (false, false) => format!("You could face it in {lane_name}"),
    };
    (why, None)
}

fn signed(points: f64) -> String {
    let sign = if points < -0.05 { "\u{2212}" } else { "+" };
    format!("{sign}{:.1}", points.abs())
}

/// The colour of [`signed`] points, which must agree with their rounded sign.
fn points_color(points: Option<f64>, p: &Palette) -> Color {
    wpa_color(points.map(|v| (v * 10.0).round() / 10.0), p)
}

/// A reason in a few words, and a second line with what it's based on.
fn explain(s: &State, reason: &Reason, role: Role) -> (String, String) {
    let name = |id: i64| champ_name(s, id);
    match reason {
        // The engine fills up small samples, so this isn't the champion's recorded win rate.
        Reason::Strong { winrate, games: n } if *n < FEW_GAMES => (
            format!("Rare in {}", lane_word(role)),
            format!("Only {} games, so counted as about {winrate:.1}%", games(*n)),
        ),
        Reason::Strong { winrate, games: n } => {
            (format!("Wins {winrate:.1}% in {}", lane_word(role)), format!("{} games", games(*n)))
        }
        Reason::Against { champion_id, chance, points, games: n } => {
            let verb = if *points >= 0.0 { "Beats" } else { "Loses to" };
            let sample = format!("{} games", games(*n));
            let detail = if *chance < SURE_ROLE {
                format!("{:.0}% likely, {sample}", chance * 100.0)
            } else {
                sample
            };
            (format!("{verb} {}", name(*champion_id)), detail)
        }
        Reason::With { champion_id, points, games: n, .. } => {
            let fit = if *points >= 0.0 { "Good with" } else { "Weak with" };
            (format!("{fit} {}", name(*champion_id)), format!("{} games", games(*n)))
        }
        Reason::Comfort { points, .. } => ("Your mastery".into(), format!("{} points", games(*points))),
        Reason::Exposed { champion_ids, .. } => (
            "Can still be countered".into(),
            champion_ids.iter().map(|&id| name(id)).collect::<Vec<_>>().join(", "),
        ),
    }
}

/// The strongest reasons specific to this draft, as one phrase. The lane win rate stands in when
/// there are none.
fn in_short(s: &State, pick: &Suggestion) -> String {
    const SHOWN: usize = 2;
    let words = |r: &Reason| explain(s, r, pick.role).0;
    let notable = |r: &&Reason| {
        !matches!(r, Reason::Strong { .. } | Reason::Comfort { .. }) && r.points().abs() >= NOTABLE_POINTS
    };
    let mut phrase = String::new();
    for reason in pick.reasons.iter().filter(notable).take(SHOWN) {
        let next = words(reason);
        if phrase.is_empty() {
            phrase = next;
        } else {
            let mut letters = next.chars();
            let first = letters.next().map(|l| l.to_ascii_lowercase());
            phrase.push_str(", ");
            phrase.extend(first);
            phrase.push_str(letters.as_str());
        }
    }
    if phrase.is_empty() {
        phrase = pick.reasons.iter().find(|r| matches!(r, Reason::Strong { .. })).map(words).unwrap_or_default();
    }
    phrase
}

/// An estimate's points by where they come from: the champion in the player's hands, the lane and
/// the team. Together with 50% they make its win rate.
fn sources(pick: &Suggestion) -> [Option<f64>; 3] {
    let mut out = [None; 3];
    for reason in &pick.reasons {
        let source = match reason {
            Reason::Strong { .. } | Reason::Comfort { .. } => 0,
            Reason::Against { .. } | Reason::Exposed { .. } => 1,
            Reason::With { .. } => 2,
        };
        *out[source].get_or_insert(0.0) += reason.points();
    }
    out
}

/// Column widths of the picks, shared by the labels and every row.
struct PickColumns {
    points: f32,
    rate: f32,
}

impl PickColumns {
    fn new(c: &Ctx) -> Self {
        if c.compact() { Self { points: 62.0, rate: 80.0 } } else { Self { points: 82.0, rate: 92.0 } }
    }
}

/// How many champions the player knows to list first, so that a few others are on screen too.
fn leading_own(c: &Ctx, own: usize, others: usize) -> usize {
    const OTHERS_ON_SCREEN: usize = 3;
    let others = others.min(OTHERS_ON_SCREEN) as f32;
    let room = room_below(c) - (GROUP_H * 2.0 + GROUPS_GAP + ROW_H * others);
    own.min(((room / ROW_H) as usize).clamp(3, OWN_ROWS))
}

fn pick_step(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let Some(role) = role(s) else { return el() };
    let shown = focus(s);
    let (own, others): (Vec<_>, Vec<_>) = s.draft.advice.picks.iter().partition(|pick| pick.in_pool);
    if own.is_empty() && others.is_empty() {
        let none = empty_state("No suggestions", "There aren't enough games in this role yet.", None, p);
        return beside(c, none, pick_card(c, shown));
    }
    let widths = PickColumns::new(c);
    let lane = opponent(s).map_or_else(
        || "Enemies who can still answer it".to_string(),
        |enemy| format!("Against {}, your likely opponent", enemy.champion_name),
    );
    let strength = format!("How it does in {} against everyone, and your mastery of it", lane_word(role));
    let best = top_pick(s).map(|pick| pick.champion_id);
    let list = |key: &str, title: &str, note: El, picks: &[&Suggestion]| {
        let columns = [
            column_label(c, widths.points, "Strength", &strength),
            column_label(c, widths.points, "Lane", &lane),
            column_label(c, widths.points, "Team", "With the champions on your team"),
            sorted_label(c, widths.rate, "Win rate", ESTIMATE_HINT),
        ];
        let rows = picks.iter().map(|pick| {
            let id = pick.champion_id;
            pick_row(c, pick, &widths, shown == Some(id), best == Some(id))
        });
        (!picks.is_empty()).then(|| group(c, key, title, note, columns, rows.collect()))
    };
    let others = &others[..others.len().min(OTHER_ROWS)];
    let (first, rest) = own[..own.len().min(OWN_ROWS)].split_at(leading_own(c, own.len(), others.len()));
    let strongest = format!("Best picks in {}", lane_word(role));
    let (title, note) = if own.is_empty() { (strongest.as_str(), progress(c)) } else { ("Other strong picks", el()) };
    let groups = [
        list("own", "Champions you play", progress(c), first),
        list("others", title, note, others),
        list("more-own", "More champions you play", el(), rest),
    ];
    beside(c, rows_of(groups.into_iter().flatten()), pick_card(c, shown))
}

fn pick_row(c: &Ctx, pick: &Suggestion, widths: &PickColumns, on: bool, best: bool) -> El {
    let (s, p) = (c.s, &c.p);
    let id = pick.champion_id;
    let line = champion_row(c, format!("pick-{id}"), id, &in_short(s, pick), on, best.then_some(("Best pick", p.good)));
    let rate = text(percent(pick.winrate)).font(ty::NUM).color(winrate_color(pick.winrate, p));
    list_row(line, p, move |s: &mut State| toggle_preview(s, id))
        .checked(on)
        .label(format!("Preview {}, estimated {:.1}% win rate", champ_name(s, id), pick.winrate))
        .children(sources(pick).map(|points| {
            let label = points.map_or_else(|| "\u{2013}".into(), signed);
            column(widths.points, text(label).font(ty::NUM).color(points_color(points, p)))
        }))
        .child(column(widths.rate, stacked(rate, winrate_signal(pick.winrate, STEP, p))))
}

// ---------------------------------------------------------------------------------------------
// The champion in focus
// ---------------------------------------------------------------------------------------------

const FACT_H: f32 = 28.0;
const HERO_H: f32 = 128.0;
/// Everything in a pick's card except its hero and its reasons.
const PICK_CARD_REST: f32 = 120.0;
/// [`ty::NAME_SMALL`] for names too long for it.
const NAME_LONG: TextStyle = TextStyle::new(25.0, 900.0).tracking(-0.9).lh(34.0);

/// The champion in focus: its splash coming in from the right, the number that matters, and what is
/// behind it.
fn spotlight(c: &Ctx, id: i64, source: El, figure: El, body: El) -> El {
    let (s, p) = (c.s, &c.p);
    let name = champ_name(s, id);
    let key = s.dd.as_ref().map(|d| d.champ_key(id)).unwrap_or_default();
    let mut art = el()
        .key(format!("spotlight-{key}"))
        .pin(None, Some(0.0), Some(0.0), Some(0.0))
        .w_frac(0.64)
        .clip_rounded(0.0)
        .inert();
    if let Some(px) = ready_pixels(&s.assets.champion_centered_splash(&key)) {
        art = art.child(
            // Riot centres faces about a third of the way down.
            el().pin(Some(0.0), Some(-HERO_H * 0.12), Some(0.0), Some(0.0))
                .pixels_fit(px, SurfaceFit::Fill)
                .surface_anchor(Align::Center, Align::Start),
        );
    }
    // Painted over with the card's own colour, which looks the same as fading the art out.
    let over = || el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    let art = art
        .child(over().linear_gradient(FRAC_PI_2, [(0.0, p.panel), (0.55, p.panel.alpha(0.0))]))
        .child(over().linear_gradient(PI, [(0.5, p.panel.alpha(0.0)), (1.0, p.panel.alpha(0.85))]));
    let font = if name.chars().count() > 9 { NAME_LONG } else { ty::NAME_SMALL };
    let title = text(name.to_uppercase()).font(font).color(p.text).label(&name).truncate().help_when_truncated(&name);
    let words = col().w_full().h_full().px(16.0).pt(14.0).pb(12.0).child(source).child(title.pt(3.0)).child(el().grow(1.0)).child(figure);
    panel(p)
        .key("spotlight")
        .padding(0.0)
        .clip_rounded(18.0)
        .child(el().w_full().h(HERO_H).child(art).child(words))
        .child(body.w_full().px(16.0).pb(14.0))
        .child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).radius(18.0).border(1.0, p.line).inert())
}

/// One line behind the number: what it is, what it's based on, and what it's worth.
fn fact(c: &Ctx, art: El, title: &str, basis: &str, value: &str, color: Color) -> El {
    let p = &c.p;
    row()
        .w_full()
        .h(FACT_H)
        .items_center()
        .child(el().size(22.0, 22.0).shrink_by(0.0).center().child(art))
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .px(10.0)
                .gap(8.0)
                .items_baseline()
                .child(text(title).font(ty::LABEL_STRONG).color(p.text).shrink_by(0.0))
                .child(text(basis).font(ty::SMALL).color(p.faint).truncate().help_when_truncated(basis).shrink()),
        )
        .child(text(value).font(ty::NUM).color(color).shrink_by(0.0))
}

fn reason_fact(c: &Ctx, reason: &Reason, role: Role) -> El {
    let (s, p) = (c.s, &c.p);
    let (title, basis) = explain(s, reason, role);
    let art = match reason {
        Reason::Strong { .. } => role_icon_el(role, 16.0, p.muted),
        Reason::Comfort { .. } => ui_icon_el(&icons::PERSON, 16.0, p.muted),
        Reason::Against { champion_id, .. } | Reason::With { champion_id, .. } => portrait(c, *champion_id, 22.0),
        Reason::Exposed { champion_ids, .. } => {
            champion_ids.first().map_or_else(el, |&id| portrait(c, id, 22.0))
        }
    };
    let points = reason.points();
    fact(c, art, &title, &basis, &signed(points), points_color(Some(points), p))
}

/// Everything behind one suggestion, and the start of its build.
fn pick_card(c: &Ctx, champion: Option<i64>) -> El {
    let (s, p) = (c.s, &c.p);
    let Some(id) = champion else {
        return panel(p).child(text("Choose a champion to see why it fits.").font(ty::BODY).color(p.muted).wrap());
    };
    let pick = suggestion(s, id);
    let best = top_pick(s).is_some_and(|best| best.champion_id == id);
    let source = if best {
        text(if pick.is_some_and(|pick| pick.in_pool) { "Your best pick" } else { "Top suggestion" }).color(p.good)
    } else if s.draft.choices.preview == Some(id) {
        text("Preview").color(p.muted)
    } else {
        text("Your current choice").color(p.muted)
    };
    let figure = match pick {
        Some(pick) => estimate(pick.winrate, p),
        None => text("Too few games for an estimate").font(ty::LABEL).color(p.muted),
    };
    // As many as leave the card on screen. They come strongest first, so only the smallest go.
    let shown = ((room_below(c) - HERO_H - PICK_CARD_REST) / FACT_H).max(4.0) as usize;
    let reasons = pick.map(|pick| {
        let reasons = pick.reasons.iter().take(shown).map(|r| reason_fact(c, r, pick.role));
        col().w_full().pt(8.0).border_sides([1.0, 0.0, 0.0, 0.0], p.line).children(reasons)
    });
    // The build comes first, so its buttons stay in one place however many reasons there are.
    let body = col().gap(12.0).child(build_preview(c, id)).children(reasons);
    spotlight(c, id, source.font(ty::LABEL_STRONG), figure, body)
}

/// Why a champion is worth banning.
fn threat_card(c: &Ctx, ban: &Suggestion) -> El {
    let (s, p) = (c.s, &c.p);
    let lane_name = lane_word(ban.role);
    let worst = s.draft.advice.bans.first().is_some_and(|b| b.champion_id == ban.champion_id);
    let source = if worst { format!("Biggest threat in {lane_name}") } else { format!("Threat in {lane_name}") };
    let pairing = ban.reasons.iter().find_map(|r| match r {
        Reason::Against { champion_id, points, games: n, .. } => Some((*champion_id, *points, *n)),
        _ => None,
    });
    let color = their_winrate(ban.winrate, p);
    let figure = row()
        .items_center()
        .gap(12.0)
        .child(text(percent(ban.winrate)).font(ty::FIGURE_LARGE).color(color))
        .child(
            text(if pairing.is_some() { "Win rate\nagainst you" } else { "Win rate\nagainst everyone" })
                .font(ty::SMALL.lh(16.0))
                .color(p.muted),
        );
    let own = pairing.map(|(id, points, n)| {
        let verb = if points >= 0.0 { "Beats" } else { "Loses to" };
        let title = format!("{verb} your {}", champ_name(s, id));
        // Its gain is the player's loss.
        let cost = points_color(Some(-points), p);
        fact(c, portrait(c, id, 22.0), &title, &format!("{} games", games(n)), &signed(-points), cost)
    });
    let known = lane_stat(s, ban.champion_id, ban.role).map(|l| {
        let muted = |icon| ui_icon_el(icon, 16.0, p.muted);
        let rate = |icon, title, value| fact(c, muted(icon), title, "Share of games", &percent(value), rate_color(value, p));
        col()
            .w_full()
            .child(fact(
                c,
                role_icon_el(ban.role, 16.0, p.muted),
                &format!("Wins in {lane_name}"),
                "Against everyone",
                &percent(l.winrate),
                p.text,
            ))
            .child(rate(&icons::SWORDS, "Picked", l.pick_rate))
            .child(rate(&icons::BAN, "Already banned", l.ban_rate))
    });
    let body = col()
        .child(col().w_full().pt(8.0).border_sides([1.0, 0.0, 0.0, 0.0], p.line).children(own).children(known))
        .child(el().pt(10.0).child(text("You ban in the League client.").font(ty::SMALL).color(p.faint)));
    let source = text(source).font(ty::LABEL_STRONG).color(if worst { p.bad } else { p.muted });
    spotlight(c, ban.champion_id, source, figure, body)
}

/// The loaded build, only when it's for this champion in the role on screen.
fn report_for(s: &State, id: i64) -> Option<&BuildReport> {
    let key = s.dd.as_ref()?.champ_key(id);
    s.shown_report().filter(|r| r.champion_key == key && r.role == build_role(s, Some(id)))
}

fn build_failed(s: &State, id: i64) -> bool {
    s.build_error.is_some() && s.dd.as_ref().is_some_and(|d| d.champ_key(id) == s.champ_key)
}

fn build_preview(c: &Ctx, id: i64) -> El {
    let (s, p) = (c.s, &c.p);
    let message = |m: &str| row().h(34.0).items_center().child(text(m).font(ty::LABEL).color(p.muted).truncate());
    let build = report_for(s, id).map(|_| s.build());
    let ready = matches!(build, Some(Some(_)));
    let content = match build {
        _ if build_failed(s, id) => message("Couldn't load this build."),
        None => message(if s.slow { "Loading its build" } else { "" }),
        Some(None) => message("Too few games for a build in this role."),
        Some(Some(b)) => {
            let items = b.path.iter().filter_map(|slot| slot.items.first()).take(6);
            row()
                .w_full()
                .h(34.0)
                .gap(8.0)
                .items_center()
                .child(c.rune(&b.keystone_icon, &b.keystone, 34.0).help(&b.keystone))
                .children(items.map(|stat| c.item_stat(stat, 32.0)))
        }
    };
    let actions = row()
        .w_full()
        .gap(8.0)
        .child(import_button(c, ready).grow(1.0))
        .child(button("full-build", None, "Full build", p, |s: &mut State| show_step(s, Step::Build)));
    col().w_full().gap(12.0).child(content).child(actions)
}

// ---------------------------------------------------------------------------------------------
// Build
// ---------------------------------------------------------------------------------------------

fn build_step(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let Some(id) = focus(s) else {
        return empty_state("Waiting for your champion", "Show or lock a champion in League and its build appears here.", None, p);
    };
    let mut out = col().w_full().gap(PAGE_GAP);
    if advisable(&s.lcu) {
        out = out.children(opponent_note(c));
    }
    if build_failed(s, id) {
        let again = button("retry-build", Some(&icons::REFRESH), "Try again", p, request_builds);
        let error = s.build_error.as_deref().unwrap_or_default();
        return out.child(empty_state("Couldn't load your build", error, Some(again), p));
    }
    out.child(match report_for(s, id) {
        Some(report) => draft_body(c, report),
        None => c.loading("Loading the build", "This takes a second or two."),
    })
}

/// Asks for the lane opponent while it's missing or only a guess. The title names a sure one.
fn opponent_note(c: &Ctx) -> Option<El> {
    let s = c.s;
    let note = match (opponent(s), s.draft.advice.opponent) {
        (None, _) => "No lane opponent yet. Choose an enemy above to set your matchup.".to_string(),
        (Some(enemy), Some((_, chance)))
            if s.draft.choices.opponent != Some(enemy.champion_id) && chance < SURE_ROLE =>
        {
            format!(
                "{} is {:.0}% likely to be in your lane. Choose another enemy above if not.",
                enemy.champion_name,
                chance * 100.0
            )
        }
        _ => return None,
    };
    Some(notice(&note, None, &c.p))
}

// ---------------------------------------------------------------------------------------------
// Between drafts
// ---------------------------------------------------------------------------------------------

/// A team to show while there is no draft, the front card last.
const LINEUP: [(&str, &str, Role, f32); 5] = [
    ("Aatrox", "Aatrox", Role::Top, -2.0),
    ("Thresh", "Thresh", Role::Support, 2.0),
    ("LeeSin", "Lee Sin", Role::Jungle, -1.0),
    ("Jinx", "Jinx", Role::Bot, 1.0),
    ("Yone", "Yone", Role::Mid, 0.0),
];

fn waiting(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let open = s.lcu.connected;
    let (title, body) = if open {
        ("Ready for champ select", "Bans, picks and your build show up here as soon as champ select starts.")
    } else {
        ("League isn't open", "Start the League client and this page follows your draft.")
    };
    let words = col()
        .items_center()
        .gap(10.0)
        .child(text(title).font(ty::TITLE).color(p.text))
        .child(text(body).font(ty::BODY).color(p.muted).wrap().align(Align::Center))
        .child(
            el().pt(10.0)
                .child(button("to-builds", None, "Browse builds", p, |s: &mut State| open_tab(s, Tab::Builds))),
        );
    let body = col().h(c.h).items_center().justify_center().gap(34.0).child(lineup(c, open)).child(words);
    let glow = c.glow(LINEUP[4].0, c.h).opacity(0.75);
    el().w_full().h(c.h).children(open.then_some(glow)).child(c.page(body))
}

/// Five champions standing like the cards on Coachless's front page, in colour once League is open.
fn lineup(c: &Ctx, open: bool) -> El {
    let p = &c.p;
    let h = (c.h * 0.44).clamp(260.0, 364.0);
    let w = h * 0.55;
    let gap = w * 0.59;
    let stage = w + gap * 4.0;
    el().size(stage, h).a11y_hidden().children(LINEUP.map(|(key, name, role, offset)| {
        let depth = offset.abs();
        let front = depth == 0.0;
        let label = row()
            .gap(6.0)
            .items_center()
            .child(role_icon_el(role, 15.0, p.muted))
            .child(text(role.label()).font(ty::LABEL_STRONG).color(p.muted));
        let info = col()
            .w_full()
            .px(14.0)
            .pb(14.0)
            .gap(6.0)
            .child(text(name).font(ty::FIGURE).color(p.text))
            .child(label);
        let grey = if open { (22.0 * depth) as u8 } else { 100 };
        let edge = if front && open { p.good.alpha(0.55) } else { p.outline };
        let mut card = el()
            .absolute((stage - w) / 2.0, 0.0)
            .size(w, h)
            .radius(CARD_RADIUS)
            .fill(p.panel)
            .child(champion_art(&c.greyed(grey), key, w, h, info).child(shade(offset, motion::GLIDE.into())))
            .child(art_edge(1.0, edge));
        if front && open {
            card = card.shadow(0.0, 60.0, p.good.alpha(0.14));
        }
        standing(card, offset, gap, motion::GLIDE.into())
    }))
}

// ---------------------------------------------------------------------------------------------
// Scenes. Win rates are recorded; the drafts, mastery and pairings are made up.
// ---------------------------------------------------------------------------------------------

const PLAYER_CELL: usize = 3;

/// A scene's clock starts at zero, so this is also when the time runs out.
fn scene_clock(s: &mut State, seconds: u32) {
    s.draft.seconds = Some(seconds);
    s.draft.deadline = Some(f64::from(seconds));
}

fn scene_slots(s: &State, names: [&str; 5], state: PickState, enemy: bool) -> Vec<DraftSlot> {
    names
        .iter()
        .zip(Role::ALL_PLAYABLE)
        .enumerate()
        .map(|(i, (name, role))| {
            let dd = s.dd.as_ref();
            let picked = dd.and_then(|d| d.resolve_champion(name));
            DraftSlot {
                cell_id: i as i64 + if enemy { 5 } else { 0 },
                state: if picked.is_some() { state } else { PickState::Waiting },
                acting: false,
                champion_id: picked.as_ref().map_or(0, |c| c.0),
                champion_key: picked.as_ref().and_then(|c| dd.and_then(|d| d.champ_key_opt(c.0))),
                champion_name: picked.map_or_else(|| "Picking".into(), |c| c.1),
                role: (!enemy).then_some(role),
                is_local: !enemy && i == PLAYER_CELL,
            }
        })
        .collect()
}

fn scene_ids(s: &State, names: &[&str]) -> Vec<i64> {
    names
        .iter()
        .filter_map(|n| s.dd.as_ref()?.resolve_champion(n).map(|(id, _)| id))
        .collect()
}

/// Invented pairings: what both win rates predict, plus a swing that depends only on the two IDs.
fn synthetic_pairings(lanes: &[LaneStat], id: i64, role: Role) -> Pairings {
    let own = lanes.iter().find(|l| l.champion_id == id && l.role == role).map_or(50.0, |l| l.winrate);
    // From -1 to 1, in steps fine enough that champions rarely share a value.
    let swing = |other: i64| ((id * 7_919 + other * 104_729) % 97 - 48) as f64 / 48.0;
    let others = || lanes.iter().filter(|l| l.champion_id != id);
    let pairing = |l: &LaneStat, winrate: f64| Pairing { champion_id: l.champion_id, role: l.role, winrate, games: 4_000 };
    Pairings {
        matchups: others()
            .filter(|l| l.role == role)
            .map(|l| pairing(l, 50.0 + own - l.winrate + swing(l.champion_id) * 3.2))
            .collect(),
        synergies: others()
            .filter(|l| l.role != role)
            .map(|l| pairing(l, own + l.winrate - 50.0 + swing(l.champion_id) * 1.6))
            .collect(),
    }
}

/// A draft for a bot laner. `allies` and `enemies` are locked in; change slots afterwards, then
/// call [`scene_advice`].
fn scene_draft(s: &mut State, phase: DraftPhase, allies: [&str; 5], enemies: [&str; 5], bans: [&[&str]; 2]) {
    scenes::base(s, Tab::ChampSelect);
    s.role = Role::Bot;
    s.draft.choices = Choices::default();
    s.draft.lanes = parse_lanes(array(&scenes::fixture("tierlist")));
    let mastery = [("Kog'Maw", 37, 412_400), ("Jinx", 8, 52_300), ("Ashe", 8, 71_300), ("Sivir", 6, 38_200)];
    s.lcu = LcuState {
        connected: true,
        in_champ_select: true,
        local_role: Some(Role::Bot),
        allies: scene_slots(s, allies, PickState::Locked, false),
        enemies: scene_slots(s, enemies, PickState::Locked, true),
        ally_bans: scene_ids(s, bans[0]),
        enemy_bans: scene_ids(s, bans[1]),
        phase,
        has_roles: true,
        mastery: mastery
            .iter()
            .flat_map(|&(name, level, points)| {
                scene_ids(s, &[name]).into_iter().map(move |champion_id| Mastery { champion_id, level, points })
            })
            .collect(),
        ..Default::default()
    };
    s.lcu.local_champion = local(&s.lcu).filter(|l| l.champion_id > 0).map(|l| l.champion_name.clone());
}

fn scene_advice(s: &mut State) {
    // The first pairings decide which candidates are worth a closer look, as in a live draft.
    for _ in 0..3 {
        for (id, role) in wanted(&informed(s), Role::Bot, &s.draft.lanes, &s.draft.book) {
            let pairings = synthetic_pairings(&s.draft.lanes, id, role);
            s.draft.book.insert((id, role), pairings);
        }
    }
    recompute(s, true);
}

fn scene_build(s: &mut State) {
    let mut report = scenes::report("kogmaw_bot", "Kog'Maw", Role::Bot);
    if let Some(enemy) = opponent(s) {
        let (name, key) = (enemy.champion_name.clone(), enemy.champion_key.clone().unwrap_or_default());
        report.vs = Some(name.clone());
        report.matchup = Some(Pro::Locked);
        (s.vs_name, s.vs_key) = (name, key);
    }
    scenes::show(s, report);
}

/// The planning phase: a few teammates have shown what they'd like to play.
pub fn scene_empty_draft(s: &mut State) {
    scene_draft(s, DraftPhase::Planning, ["", "Viego", "", "", "Thresh"], [""; 5], [&[], &[]]);
    for ally in s.lcu.allies.iter_mut().filter(|a| a.champion_id > 0) {
        ally.state = PickState::Hovering;
    }
    scene_clock(s, 18);
    scene_advice(s);
}

pub fn scene_pick(s: &mut State) {
    scene_draft(
        s,
        DraftPhase::Picking,
        ["Aatrox", "Viego", "Ahri", "", "Thresh"],
        ["Draven", "Pantheon", "Lee Sin", "", ""],
        [&["Yone", "Zed", "Mel", "Nilah", "Blitzcrank"], &["Darius", "Vayne", "Katarina", "Shaco", "Yuumi"]],
    );
    s.lcu.allies[PLAYER_CELL].acting = true;
    scene_clock(s, 24);
    s.draft.choices.preview = scene_ids(s, &["Kog'Maw"]).first().copied();
    scene_advice(s);
    scene_build(s);
}

pub fn scene_ban(s: &mut State) {
    scene_draft(
        s,
        DraftPhase::Banning,
        ["Aatrox", "Viego", "", "Kog'Maw", "Thresh"],
        [""; 5],
        [&["Yone"], &["Darius", "Shaco"]],
    );
    for ally in s.lcu.allies.iter_mut().filter(|a| a.champion_id > 0) {
        ally.state = PickState::Hovering;
    }
    for i in [2, PLAYER_CELL] {
        s.lcu.allies[i].acting = true;
    }
    for i in [0, 3, 4] {
        s.lcu.enemies[i].acting = true;
    }
    scene_clock(s, 16);
    scene_advice(s);
    scene_build(s);
}

pub fn scene_locked(s: &mut State) {
    scene_draft(
        s,
        DraftPhase::Final,
        ["Aatrox", "Viego", "Ahri", "Kog'Maw", "Thresh"],
        ["Draven", "Pantheon", "Lee Sin", "Orianna", "Nautilus"],
        [&["Yone", "Zed", "Mel", "Nilah", "Blitzcrank"], &["Darius", "Vayne", "Katarina", "Shaco", "Yuumi"]],
    );
    scene_clock(s, 31);
    scene_advice(s);
    scene_build(s);
}

/// League is open, between games.
pub fn scene_waiting(s: &mut State) {
    scenes::base(s, Tab::ChampSelect);
    s.lcu.connected = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pick scene, without the preview it starts with.
    fn picking() -> State {
        let mut s = State::default();
        scene_pick(&mut s);
        s.draft.choices = Choices::default();
        s
    }

    fn id(s: &State, name: &str) -> i64 {
        scene_ids(s, &[name])[0]
    }

    fn hover(s: &State, name: &str) -> LcuState {
        let mut lcu = s.lcu.clone();
        let (id, champion) = s.dd.as_ref().unwrap().resolve_champion(name).unwrap();
        let slot = &mut lcu.allies[PLAYER_CELL];
        slot.champion_key = s.dd.as_ref().unwrap().champ_key_opt(id);
        slot.champion_id = id;
        slot.state = PickState::Hovering;
        slot.champion_name = champion.clone();
        lcu.local_champion = Some(champion);
        lcu
    }

    #[test]
    fn a_chosen_opponent_lasts_until_the_draft_ends() {
        let mut s = picking();
        let lcu = hover(&s, "Jinx");
        assert!(follow(&mut s, lcu.clone(), 0.0));
        assert_eq!((s.champ_key.as_str(), s.vs_key.as_str(), s.role), ("Jinx", "Draven", Role::Bot));
        let pantheon = id(&s, "Pantheon");
        choose_opponent(&mut s, pantheon);
        assert_eq!(s.vs_key, "Pantheon");
        // An identical poll changes nothing, and neither does a teammate's turn.
        assert!(!follow(&mut s, lcu.clone(), 1.0));
        let mut next = lcu.clone();
        next.allies[0].acting = true;
        assert!(follow(&mut s, next, 2.0));
        assert_eq!(s.vs_key, "Pantheon");

        follow(&mut s, LcuState { connected: true, ..Default::default() }, 3.0);
        follow(&mut s, lcu, 60.0);
        assert_eq!(s.vs_key, "Draven");
    }

    #[test]
    fn a_draft_never_takes_over_another_tab() {
        let mut s = picking();
        let lcu = hover(&s, "Jinx");
        s.lcu = LcuState::default();
        s.tab = Tab::Builds;
        assert!(follow(&mut s, lcu, 0.0));
        assert_eq!((s.tab, s.champ_key.as_str()), (Tab::Builds, "KogMaw"));
        assert!(s.toast.is_some());
        open_tab(&mut s, Tab::ChampSelect);
        assert_eq!(s.champ_key, "Jinx");
    }

    #[test]
    fn a_chosen_role_resets_with_the_next_draft() {
        let mut s = picking();
        let lcu = s.lcu.clone();
        assert!(choose_role(&mut s, Role::Mid));
        assert_eq!(s.draft.advice.role, Some(Role::Mid));
        // The mid laner took the player's role in the swap.
        assert_eq!(informed(&s).allies[2].role, Some(Role::Bot));
        follow(&mut s, LcuState { connected: true, ..Default::default() }, 1.0);
        follow(&mut s, lcu, 60.0);
        assert_eq!(s.draft.advice.role, Some(Role::Bot));
    }

    #[test]
    fn a_new_draft_is_noticed_without_seeing_the_old_one_end() {
        let unlock = |lcu: &mut LcuState| {
            for slot in lcu.allies.iter_mut().chain(&mut lcu.enemies) {
                slot.state = PickState::Waiting;
            }
        };
        // Whether the role chosen by hand survives the change.
        let keeps_choices = |id: i64, change: &dyn Fn(&mut LcuState)| {
            let mut s = picking();
            s.lcu.draft_id = id;
            choose_role(&mut s, Role::Mid);
            let mut next = s.lcu.clone();
            change(&mut next);
            follow(&mut s, next, 1.0);
            s.draft.choices.role == Some(Role::Mid)
        };
        assert!(!keeps_choices(7, &|l| l.draft_id = 8));
        // The rest must work when the client doesn't say which game it is.
        assert!(!keeps_choices(0, &|l| l.phase = DraftPhase::Planning));
        assert!(!keeps_choices(0, &|l| l.ally_bans.clear()));
        assert!(!keeps_choices(0, &unlock));
        assert!(!keeps_choices(0, &|l| {
            unlock(l);
            l.phase = DraftPhase::Banning;
        }));

        assert!(keeps_choices(7, &|l| l.draft_id = 0));
        assert!(keeps_choices(0, &|l| l.enemies[3].acting = true));
        // The second round of bans in a tournament draft.
        assert!(keeps_choices(7, &|l| l.phase = DraftPhase::Banning));

        // Nobody had locked in when the first draft was last seen.
        let mut before = picking().lcu;
        unlock(&mut before);
        let banning = LcuState { phase: DraftPhase::Banning, ..before.clone() };
        assert!(is_new_draft(&before, &banning));
        assert!(!is_new_draft(&banning, &before));
    }

    #[test]
    fn a_role_change_drops_choices_made_for_the_old_role() {
        let mut s = picking();
        let pantheon = id(&s, "Pantheon");
        choose_opponent(&mut s, pantheon);
        choose_role(&mut s, Role::Bot);
        assert_eq!(s.draft.choices.opponent, Some(pantheon));
        choose_role(&mut s, Role::Mid);
        assert_eq!(s.draft.choices.opponent, None);

        choose_opponent(&mut s, pantheon);
        let mut lcu = s.lcu.clone();
        lcu.local_role = Some(Role::Support);
        lcu.allies[PLAYER_CELL].role = Some(Role::Support);
        follow(&mut s, lcu, 1.0);
        assert_eq!((role(&s), s.draft.choices.opponent), (Some(Role::Support), None));
    }

    #[test]
    fn a_new_opponent_keeps_the_chosen_build() {
        let mut s = picking();
        let lcu = hover(&s, "Kog'Maw");
        follow(&mut s, lcu, 0.0);
        s.build_index = 1;
        let pantheon = id(&s, "Pantheon");
        choose_opponent(&mut s, pantheon);
        assert_eq!((s.vs_key.as_str(), s.build_index), ("Pantheon", 1));
        choose_role(&mut s, Role::Mid);
        assert_eq!(s.build_index, 0);
    }

    #[test]
    fn an_empty_win_rate_list_does_not_look_like_loading() {
        let mut s = picking();
        assert_eq!(lanes_gap(&s.draft), None);
        s.draft.lanes.clear();
        assert_eq!(lanes_gap(&s.draft).unwrap().0, "Not enough games yet");
    }

    #[test]
    fn one_missed_poll_does_not_end_the_draft() {
        let mut s = picking();
        assert!(!follow(&mut s, LcuState::default(), 1.0));
        assert!(s.lcu.in_champ_select);
        assert!(follow(&mut s, LcuState::default(), 2.0));
        assert!(!s.lcu.in_champ_select);
    }

    #[test]
    fn a_preview_ends_when_its_champion_is_gone() {
        let mut s = picking();
        let jinx = id(&s, "Jinx");
        toggle_preview(&mut s, jinx);
        assert_eq!((focus(&s), s.champ_key.as_str()), (Some(jinx), "Jinx"));
        let mut lcu = s.lcu.clone();
        let enemy = &mut lcu.enemies[3];
        (enemy.champion_id, enemy.state) = (jinx, PickState::Locked);
        follow(&mut s, lcu, 1.0);
        assert_ne!(focus(&s), Some(jinx));
    }

    #[test]
    fn the_page_follows_the_draft_until_the_player_looks_elsewhere() {
        let mut s = picking();
        let mut lcu = s.lcu.clone();
        lcu.phase = DraftPhase::Banning;
        follow(&mut s, lcu.clone(), 0.0);
        assert_eq!(step(&s), Step::Ban);
        show_step(&mut s, Step::Build);
        lcu.phase = DraftPhase::Picking;
        follow(&mut s, lcu.clone(), 1.0);
        assert_eq!(step(&s), Step::Pick);
        lcu = hover(&s, "Jinx");
        lcu.allies[PLAYER_CELL].state = PickState::Locked;
        follow(&mut s, lcu, 2.0);
        assert_eq!(step(&s), Step::Build);
    }

    #[test]
    fn a_champion_the_player_knows_leads_over_a_stronger_one() {
        let mut s = picking();
        let best = &s.draft.advice.picks[0];
        assert!(!best.in_pool, "the scene needs a stronger pick the player doesn't know");
        let lead = top_pick(&s).unwrap();
        assert!(lead.in_pool && lead.winrate < best.winrate);
        assert_eq!(focus(&s), Some(lead.champion_id));

        s.lcu.mastery.clear();
        recompute(&mut s, true);
        assert_eq!(focus(&s), Some(s.draft.advice.picks[0].champion_id));
    }

    #[test]
    fn the_columns_of_a_pick_add_up_to_its_win_rate() {
        for scene in [scene_pick, scene_empty_draft, scene_locked] {
            let mut s = State::default();
            scene(&mut s);
            assert!(!s.draft.advice.picks.is_empty());
            for pick in &s.draft.advice.picks {
                let points: f64 = sources(pick).into_iter().flatten().sum();
                assert!((50.0 + points - pick.winrate).abs() < 1e-6, "{pick:?}");
            }
        }
    }

    #[test]
    fn the_ban_in_focus_falls_back_when_someone_bans_it() {
        let mut s = State::default();
        scene_ban(&mut s);
        let [worst, second] = [0, 1].map(|i| s.draft.advice.bans[i].champion_id);
        look_at_threat(&mut s, second);
        assert_eq!(top_threat(&s).unwrap().champion_id, second);
        let mut lcu = s.lcu.clone();
        lcu.enemy_bans.push(second);
        follow(&mut s, lcu, 1.0);
        assert_eq!(top_threat(&s).unwrap().champion_id, worst);
    }

    #[test]
    fn a_threat_to_the_player_counts_as_a_loss() {
        let mut s = State::default();
        scene_ban(&mut s);
        let costs: Vec<f64> =
            s.draft.advice.bans.iter().filter_map(|ban| ban_reason(&s, ban, None).1).collect();
        assert!(!costs.is_empty() && costs.iter().all(|c| *c <= -NOTABLE_POINTS));
    }

    #[test]
    fn rows_hold_still_while_pairings_arrive() {
        let pick = |champion_id, winrate| Suggestion {
            champion_id,
            role: Role::Bot,
            winrate,
            reasons: Vec::new(),
            in_pool: false,
        };
        let old = [pick(1, 53.0), pick(2, 52.0), pick(3, 51.0)];
        let mut new = vec![pick(3, 54.0), pick(4, 53.5), pick(1, 53.0), pick(2, 50.0), pick(5, 49.0)];
        keep_order(&old, &mut new);
        assert_eq!(new.iter().map(|p| p.champion_id).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn small_disagreements_do_not_move_the_countdown() {
        let mut s = picking();
        s.lcu.time_left_ms = 20_000;
        set_deadline(&mut s, 100.0, true);
        s.lcu.time_left_ms = 19_400;
        set_deadline(&mut s, 101.0, false);
        assert_eq!(s.draft.deadline, Some(120.0));
        s.lcu.time_left_ms = 30_000;
        set_deadline(&mut s, 102.0, false);
        assert_eq!(s.draft.deadline, Some(132.0));
    }
}
