//! Champ select: the draft, pick and ban advice, enemy roles, and the build for your champion.
//!
//! The page answers one question at a time, following the draft: who to ban, what to pick, how to
//! play it. Everything here only reads the League client.

use std::borrow::Cow;

use rune::{Color, El, GridTrack, Latest, Transition, Tx, Waker, col, el, row, text};

use super::builds::report_body;
use super::chrome::TITLEBAR_H;
use super::parts::Ctx;
use super::theme::{
    button, empty_state, games, heading, notice, panel, pressable, segment, segments, ty, wpa_color,
};
use super::{Load, State, Tab, open_tab, request_builds, show_champion};
use crate::api::array;
use crate::assets::{icons, role_icon_el, ui_icon_el};
use crate::coachless::{BuildReport, Pro, Role};
use crate::draft::{Advice, Reason, RoleGuess, Suggestion, advise, wanted};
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
const PICK_ROWS: usize = 15;
const BAN_ROWS: usize = 8;
const ROW_H: f32 = 52.0;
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
    book: PairingBook,
    fetches: [Fetch; FETCHES],
    /// Pairings that didn't load. Tried again when the draft moves on.
    failed: Vec<(i64, Role)>,
    advice: Advice,
    choices: Choices,
    pool_only: bool,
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

    fn loading(&self) -> bool {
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

fn visible_picks(s: &State) -> impl Iterator<Item = &Suggestion> {
    let pool_only = s.draft.pool_only;
    s.draft.advice.picks.iter().filter(move |p| !pool_only || p.in_pool)
}

/// The champion in focus: the one being previewed, else the player's own, else the top suggestion.
fn focus(s: &State) -> Option<i64> {
    s.draft.choices.preview.or_else(|| local_champion(&s.lcu)).or_else(|| {
        (step(s) != Step::Ban && advisable(&s.lcu))
            .then(|| visible_picks(s).next().map(|p| p.champion_id))
            .flatten()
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
    d.advice = Advice::default();
}

fn load_lanes(s: &mut State) {
    if s.is_scene || !s.draft.lanes.is_empty() || s.draft.lanes_worker.is_pending() {
        return;
    }
    let Some(dd) = s.dd.clone() else { return };
    s.draft.lanes_error = None;
    let (rank, scope) = (s.rank, s.scope);
    s.draft
        .lanes_worker
        .request((dd, s.account.clone()), move |(dd, auth)| fetch_lanes(&dd, rank, scope, &auth));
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
    next.retain(|job| !d.failed.contains(job) && d.fetches.iter().all(|f| f.job != Some(*job)));
    let (rank, scope) = (s.rank, s.scope);
    for (fetch, (id, role)) in d.fetches.iter_mut().filter(|f| f.job.is_none()).zip(next) {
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
    if s.is_scene || !on_screen(s) || !tx.window_visible() {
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

pub fn view(c: &Ctx) -> El {
    let s = c.s;
    if !s.lcu.in_champ_select {
        return c.page(col().h(c.h).pt(TITLEBAR_H).pb(TITLEBAR_H * 1.5).justify_center().child(waiting(c)));
    }
    let (key, content) = match step(s) {
        Step::Ban => ("step-ban", advice_gap(c).unwrap_or_else(|| ban_step(c))),
        Step::Pick => ("step-pick", advice_gap(c).unwrap_or_else(|| pick_step(c))),
        Step::Build => ("step-build", build_step(c)),
    };
    let body = col()
        .w_full()
        .pt(TITLEBAR_H + 12.0)
        .pb(48.0)
        .gap(16.0)
        .child(header(c))
        .child(board(c))
        .child(col().key(key).w_full().transition(Transition::none()).child(content));
    col().w_full().child(c.wash([0.3, 0.0], 0.14)).child(c.page(body))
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
    let title = match (now, focus(s)) {
        (Step::Ban, _) => "Who should you ban?".to_string(),
        (Step::Pick, _) => "What should you pick?".to_string(),
        (Step::Build, Some(id)) => format!("How to play {}", champ_name(s, id)),
        (Step::Build, None) => "Waiting for your champion".to_string(),
    };
    let steps = (advisable(&s.lcu) && !locked(&s.lcu)).then(|| {
        segments([(Step::Ban, "Ban"), (Step::Pick, "Pick"), (Step::Build, "Build")].map(|(step, label)| {
            segment("draft-step", &format!("draft-step-{label}"), None, Some(label), step == now, p, move |s: &mut State| {
                show_step(s, step);
            })
        }))
    });
    // With no role yet, nothing is selected.
    let active = role(s).unwrap_or(if advisable(&s.lcu) { Role::All } else { build_role(s, focus(s)) });
    row()
        .w_full()
        .h(36.0)
        .gap(14.0)
        .items_center()
        .child(text(&title).font(ty::TITLE).color(p.text).truncate().help_when_truncated(&title).grow(1.0).shrink())
        .children(steps)
        .child(c.role_control("draft-role", &Role::ALL_PLAYABLE, active, pick_role))
}

// ---------------------------------------------------------------------------------------------
// Board
// ---------------------------------------------------------------------------------------------

const BOARD_HEAD: f32 = 24.0;
const BOARD_GAP: f32 = 8.0;

fn board(c: &Ctx) -> El {
    const CLOCK: f32 = 96.0;
    let (s, p) = (c.s, &c.p);
    let w = ((c.content_w() - CLOCK - BOARD_GAP * 8.0) / 10.0).min(124.0);
    let h = (w * 1.28).min(c.h * 0.15);
    let team_w = w * 5.0 + BOARD_GAP * 4.0;
    let right = if advisable(&s.lcu) {
        team(c, true, w, h)
    } else {
        col()
            .pt(BOARD_HEAD + BOARD_GAP)
            .gap(6.0)
            .child(heading("Enemy picks are hidden", p))
            .child(
                text("League isn't showing enemy picks or roles here, as in ARAM and blind pick, so there are no ban or pick suggestions. Your champion's build is below.")
                    .font(ty::BODY)
                    .color(p.muted)
                    .wrap(),
            )
    };
    row()
        .w_full()
        .items_start()
        .justify_between()
        .child(team(c, false, w, h).w(team_w))
        .child(clock(c).w(CLOCK).h(BOARD_HEAD + BOARD_GAP + h))
        .child(right.w(team_w))
}

fn clock(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let (who, what) = turn(&s.lcu);
    let mine = local(&s.lcu).is_some_and(|l| l.acting);
    col()
        .items_center()
        .justify_center()
        .gap(3.0)
        .child(match s.draft.seconds {
            Some(left) => text(left.to_string()).font(ty::FIGURE).color(p.text),
            None => text("vs").font(ty::HEADING).color(p.muted),
        })
        .child(text(who).font(ty::LABEL_STRONG).color(if mine { p.text } else { p.muted }))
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
    let (s, p) = (c.s, &c.p);
    let (slots, bans) = if enemy { (&s.lcu.enemies, &s.lcu.enemy_bans) } else { (&s.lcu.allies, &s.lcu.ally_bans) };
    let label = text(if enemy { "Enemy team" } else { "Your team" }).font(ty::LABEL_STRONG).color(p.muted);
    let mut banned = row().gap(4.0).items_center();
    if s.lcu.phase == DraftPhase::Banning || !bans.is_empty() {
        banned = banned
            .child(el().pr(4.0).child(text("Bans").font(ty::SMALL).color(p.faint)))
            .children((0..BANS_PER_TEAM).map(|i| match bans.get(i) {
                Some(&id) if id > 0 => portrait(c, id, 22.0)
                    .grayscale(1.0)
                    .opacity(0.75)
                    .help(format!("{} is banned", champ_name(s, id))),
                _ => el().size(22.0, 22.0).radius(6.0).fill(Color::srgba(0xFFFFFF0A)),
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

fn card(c: &Ctx, slot: &DraftSlot, i: usize, enemy: bool, w: f32, h: f32) -> El {
    const RADIUS: f32 = 12.0;
    let (s, p) = (c.s, &c.p);
    let picked = slot.champion_id > 0;
    let hovering = slot.state == PickState::Hovering;
    let facing = enemy && picked && opponent(s).is_some_and(|o| o.champion_id == slot.champion_id);
    let banning = s.lcu.phase == DraftPhase::Banning;
    let badge = match (slot.acting, slot.is_local) {
        (true, true) => Some(if banning { "Your ban" } else { "Your pick" }),
        (true, false) => Some(if banning { "Banning" } else { "Picking" }),
        (false, true) => Some("You"),
        (false, false) => facing.then_some("Your lane"),
    };
    let ring = if slot.is_local {
        Some(p.tint)
    } else if facing {
        Some(p.text.alpha(0.7))
    } else {
        slot.acting.then(|| p.text.alpha(0.35))
    };

    let mut tile = el()
        .key(format!("{}-{i}", if enemy { "enemy" } else { "ally" }))
        .size(w, h)
        .radius(RADIUS)
        .continuous_corners()
        .clip_rounded(RADIUS)
        .fill(Color::srgba(0xFFFFFF08));
    if picked {
        let key = slot.champion_key.as_deref().unwrap_or_default();
        tile = tile
            .child(c.loading_art(key, "", w, h, RADIUS).opacity(if hovering { 0.5 } else { 1.0 }))
            .child(
                col()
                    .pin(Some(0.0), None, Some(0.0), Some(0.0))
                    .px(7.0)
                    .pt(24.0)
                    .pb(6.0)
                    .gradient(p.bg.alpha(0.0), p.bg.alpha(0.92))
                    .child(
                        text(&slot.champion_name)
                            .font(ty::SMALL)
                            .color(p.text)
                            .truncate()
                            .help_when_truncated(&slot.champion_name),
                    ),
            );
    }
    if let Some(badge) = badge {
        tile = tile.child(
            el().pin(Some(6.0), Some(6.0), None, None)
                .h(19.0)
                .px(6.0)
                .radius(6.0)
                .center()
                .fill(p.bg.alpha(0.82))
                .child(text(badge).font(ty::SMALL).color(p.text)),
        );
    }
    if let Some(color) = ring {
        tile = tile.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(RADIUS)
                .continuous_corners()
                .border(2.0, color)
                .inert(),
        );
    }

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
    let line = |label: String, color: Color, role: Option<Role>| {
        row()
            .w_full()
            .h(16.0)
            .gap(5.0)
            .items_center()
            .justify_center()
            .children(role.map(|r| role_icon_el(r, 11.0, color)))
            .child(text(label).font(ty::SMALL).color(color).truncate())
    };
    let mut caption = col().w_full().h(32.0);
    match (slot.role, guesses) {
        (Some(role), _) => caption = caption.child(line(role.label().into(), p.muted, Some(role))),
        (None, [best, ..]) if best.chance >= SURE_ROLE => {
            caption = caption.child(line(best.role.label().into(), p.muted, Some(best.role)));
        }
        (None, guesses) => {
            for (n, guess) in guesses.iter().take(2).enumerate() {
                caption = caption.child(line(role_chance(guess), if n == 0 { p.muted } else { p.faint }, None));
            }
        }
    }
    if hovering && !enemy {
        caption = caption.child(line("Not locked".into(), p.faint, None));
    }
    col().w(w).gap(6.0).child(tile).child(caption)
}

fn role_chance(guess: &RoleGuess) -> String {
    format!("{} {:.0}%", guess.role.label(), guess.chance * 100.0)
}

/// `"Mid 70%, Top 30%"`, or just the role when it's known.
fn role_summary(slot: &DraftSlot, guesses: &[RoleGuess]) -> String {
    match slot.role {
        Some(role) => role.label().into(),
        None => guesses.iter().map(role_chance).collect::<Vec<_>>().join(", "),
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
    Some(empty_state(title, body, None, p))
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
        return text("Checking matchups").font(ty::LABEL).color(p.faint);
    }
    if s.draft.failed.is_empty() {
        return el();
    }
    pressable(row().key("retry-matchups").h(28.0).px(8.0).items_center().radius(8.0), p, retry)
        .help("Suggestions use lane win rates where matchups are missing")
        .child(text("Retry missing matchups").font(ty::LABEL).color(p.muted))
}

fn lane_word(role: Role) -> String {
    role.label().to_lowercase()
}

fn ban_step(c: &Ctx) -> El {
    // Shares of the row, so its columns stay evenly spaced at every width.
    const TEXT: f32 = 3.0;
    const NUMBER: f32 = 1.7;
    let (s, p) = (c.s, &c.p);
    let Some(role) = role(s) else { return el() };
    let bans = &s.draft.advice.bans;
    if bans.is_empty() {
        return empty_state("No bans stand out", "Nothing in your lane is worth a ban over the rest.", None, p);
    }
    let label = |label: &str| text(label).font(ty::LABEL).color(p.muted);
    let cell = || row().grow(TEXT).min_w(0.0).gap(12.0).items_center();
    let number = |e: El| row().grow(NUMBER).min_w(0.0).justify_end().child(e);
    let head = row()
        .w_full()
        .h(34.0)
        .px(12.0)
        .gap(12.0)
        .items_center()
        .child(el().w(18.0).shrink_by(0.0))
        .child(cell().child(label(&format!("Threats in {}", lane_word(role)))))
        .child(cell().child(label("Why")).child(progress(c)))
        .children(["Win rate", "Picked", "Banned"].map(|l| number(label(l))));
    let rows = bans.iter().take(BAN_ROWS).enumerate().map(|(i, ban)| {
        let lane = lane_stat(s, ban.champion_id, ban.role);
        let (why, points) = ban_reason(s, ban, lane);
        let rate = |value: fn(&LaneStat) -> f64, color: Color| {
            let value = lane.map_or_else(|| "\u{2013}".into(), |l| format!("{:.1}%", value(l)));
            number(text(value).font(ty::NUM).color(color))
        };
        row()
            .key(format!("ban-{}", ban.champion_id))
            .w_full()
            .h(ROW_H)
            .px(12.0)
            .gap(12.0)
            .items_center()
            .child(rank(c, i))
            .child(cell().child(portrait(c, ban.champion_id, 36.0)).child(champion_label(c, ban.champion_id)))
            .child(cell().child(reason_line(c, &why, points)))
            .child(rate(|l| l.winrate, p.text))
            .child(rate(|l| l.pick_rate, p.muted))
            .child(rate(|l| l.ban_rate, p.muted))
    });
    col().w_full().child(head).child(col().w_full().instant_changes().children(rows))
}

fn rank(c: &Ctx, index: usize) -> El {
    el().w(18.0).shrink_by(0.0).child(text((index + 1).to_string()).font(ty::NUM_SMALL).color(c.p.faint))
}

fn champion_label(c: &Ctx, id: i64) -> El {
    let name = champ_name(c.s, id);
    text(&name).font(ty::BODY_STRONG).color(c.p.text).truncate().help_when_truncated(name)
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

fn reason_line(c: &Ctx, label: &str, points: Option<f64>) -> El {
    let p = &c.p;
    row()
        .shrink()
        .gap(5.0)
        .items_center()
        .child(text(label).font(ty::LABEL).color(p.muted).truncate().help_when_truncated(label))
        .children(points.map(|v| text(signed(v)).font(ty::NUM_SMALL).color(wpa_color(Some(v), p)).shrink_by(0.0)))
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
        Reason::Strong { winrate, games: n } => (
            format!("Wins {winrate:.1}% in {}", lane_word(role)),
            format!("Against everyone, {} games", games(*n)),
        ),
        Reason::Against { champion_id, chance, points, games: n } => {
            let verb = if *points >= 0.0 { "Beats" } else { "Loses to" };
            let sample = format!("{} games", games(*n));
            let detail = if *chance < SURE_ROLE {
                format!("{:.0}% likely to be in your lane, {sample}", chance * 100.0)
            } else {
                sample
            };
            (format!("{verb} {}", name(*champion_id)), detail)
        }
        Reason::With { champion_id, role, points, games: n } => {
            let fit = if *points >= 0.0 { "Good with" } else { "Weak with" };
            (format!("{fit} {}", name(*champion_id)), format!("{}, {} games", role.label(), games(*n)))
        }
        Reason::Comfort { level, points } => (
            "You know this champion".into(),
            format!("Mastery {level}, {} points", games(*points)),
        ),
        Reason::Exposed { champion_ids, .. } => (
            "Can still be countered".into(),
            champion_ids.iter().map(|&id| name(id)).collect::<Vec<_>>().join(", "),
        ),
    }
}

/// The strongest reasons specific to this draft. The lane win rate stands in when there are none.
fn short_reasons(c: &Ctx, pick: &Suggestion, count: usize) -> Vec<El> {
    let notable = |r: &&Reason| match r {
        Reason::Strong { .. } => false,
        Reason::Comfort { .. } => true,
        _ => r.points().abs() >= NOTABLE_POINTS,
    };
    let mut lines: Vec<El> = pick
        .reasons
        .iter()
        .filter(notable)
        .take(count)
        .map(|r| {
            let points = (!matches!(r, Reason::Comfort { .. })).then(|| r.points());
            reason_line(c, &explain(c.s, r, pick.role).0, points)
        })
        .collect();
    if lines.is_empty() {
        lines.extend(
            pick.reasons
                .iter()
                .find(|r| matches!(r, Reason::Strong { .. }))
                .map(|r| reason_line(c, &explain(c.s, r, pick.role).0, None)),
        );
    }
    lines
}

fn pick_step(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let pool = segments([(false, "All champions"), (true, "Your champions")].map(|(only, label)| {
        segment("draft-pool", &format!("draft-pool-{only}"), None, Some(label), s.draft.pool_only == only, p, move |s: &mut State| {
            s.draft.pool_only = only;
            sync_build(s);
        })
    }));
    let head = row()
        .w_full()
        .h(36.0)
        .pr(12.0)
        .gap(12.0)
        .items_center()
        .child(pool)
        .child(row().grow(1.0).shrink().child(progress(c)))
        .child(text("Estimated win rate").font(ty::LABEL).color(p.muted).shrink_by(0.0));
    let shown = focus(s);
    let rows: Vec<El> = visible_picks(s)
        .take(PICK_ROWS)
        .enumerate()
        .map(|(i, pick)| pick_row(c, i, pick, shown == Some(pick.champion_id)))
        .collect();
    let list = if !rows.is_empty() {
        col().w_full().instant_changes().children(rows)
    } else if s.draft.pool_only {
        let body = if s.lcu.mastery.is_empty() {
            "League hasn't shared your champion mastery yet."
        } else {
            "None of the champions you know well fit this role and draft."
        };
        empty_state("None of your champions", body, None, p)
    } else {
        empty_state("No suggestions", "There aren't enough games in this role yet.", None, p)
    };
    let side = if c.compact() { 316.0 } else { 372.0 };
    el().w_full()
        .grid_columns(&[GridTrack::minmax(GridTrack::fixed(0.0), GridTrack::fr(1.0)), GridTrack::fixed(side)])
        .gap(20.0)
        .items_start()
        .child(col().w_full().min_w(0.0).gap(4.0).child(head).child(list))
        .child(detail(c, shown).sticky_top(TITLEBAR_H + 12.0).instant_changes())
}

fn pick_row(c: &Ctx, index: usize, pick: &Suggestion, on: bool) -> El {
    let p = &c.p;
    let id = pick.champion_id;
    let line = row()
        .key(format!("pick-{id}"))
        .w_full()
        .h(ROW_H)
        .px(12.0)
        .gap(12.0)
        .items_center()
        .radius(12.0)
        .fill(if on { Color::srgba(0xFFFFFF10) } else { Color::TRANSPARENT });
    pressable(line, p, move |s: &mut State| toggle_preview(s, id))
        .press_scale(1.0)
        .checked(on)
        .label(format!("Preview {}, estimated {:.1}% win rate", champ_name(c.s, id), pick.winrate))
        .child(rank(c, index))
        .child(portrait(c, id, 36.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(2.0)
                .child(champion_label(c, id))
                .child(
                    row()
                        .w_full()
                        .gap(14.0)
                        .items_center()
                        .children(short_reasons(c, pick, if c.compact() { 2 } else { 3 })),
                ),
        )
        .child(text(format!("{:.1}%", pick.winrate)).font(ty::NUM).color(p.text).shrink_by(0.0))
}

/// Everything behind one suggestion, and the start of its build.
fn detail(c: &Ctx, champion: Option<i64>) -> El {
    let (s, p) = (c.s, &c.p);
    let Some(id) = champion else {
        return panel(p).child(text("Choose a champion to see why it fits.").font(ty::BODY).color(p.muted).wrap());
    };
    let pick = suggestion(s, id);
    let source = if s.draft.choices.preview == Some(id) {
        "Preview"
    } else if local_champion(&s.lcu) == Some(id) {
        "Your current choice"
    } else {
        "Top suggestion"
    };
    let head = row()
        .w_full()
        .gap(12.0)
        .items_center()
        .child(portrait(c, id, 44.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(2.0)
                .child(
                    text(champ_name(s, id))
                        .font(ty::HEADING)
                        .color(p.text)
                        .truncate()
                        .help_when_truncated(champ_name(s, id)),
                )
                .child(text(source).font(ty::LABEL).color(p.muted)),
        )
        .children(pick.map(|pick| estimate(c, pick)));
    let reasons = match pick {
        Some(pick) => col().w_full().gap(10.0).children(pick.reasons.iter().map(|r| {
            let (title, basis) = explain(s, r, pick.role);
            let points = r.points();
            row()
                .w_full()
                .gap(12.0)
                .items_start()
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .gap(1.0)
                        .child(text(title).font(ty::BODY).color(p.text).wrap())
                        .child(text(basis).font(ty::SMALL).color(p.faint).wrap()),
                )
                .child(
                    el().h(20.0)
                        .items_center()
                        .shrink_by(0.0)
                        .child(text(signed(points)).font(ty::NUM).color(wpa_color(Some(points), p))),
                )
        })),
        None => col().w_full().child(
            text("There aren't enough games in this role to estimate a win rate.")
                .font(ty::BODY)
                .color(p.muted)
                .wrap(),
        ),
    };
    panel(p)
        .gap(16.0)
        .child(head)
        .child(reasons)
        .child(build_preview(c, id))
        .child(text("Just a look. You pick in the League client.").font(ty::SMALL).color(p.faint).wrap())
}

fn estimate(c: &Ctx, pick: &Suggestion) -> El {
    let p = &c.p;
    col()
        .items_end()
        .shrink_by(0.0)
        .help("Starts at 50% and adds each reason's points. A guide, not a promise.")
        .child(text(format!("{:.1}%", pick.winrate)).font(ty::HEADING).color(p.text))
        .child(text("estimated").font(ty::SMALL).color(p.faint))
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
    let message = |m: &str| text(m).font(ty::LABEL).color(p.muted).wrap();
    let content = match report_for(s, id).map(|_| s.build()) {
        _ if build_failed(s, id) => message("Couldn't load this build."),
        None => message("Loading its build"),
        Some(None) => message("Too few games for a build in this role."),
        Some(Some(b)) => {
            let items = b.path.iter().filter_map(|slot| slot.items.first()).take(5);
            row()
                .w_full()
                .gap(6.0)
                .items_center()
                .child(c.rune(&b.keystone_icon, &b.keystone, 34.0).help(&b.keystone))
                .children(items.map(|stat| c.item_stat(stat, 30.0)))
        }
    };
    col()
        .w_full()
        .pt(16.0)
        .gap(14.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
        .child(content)
        .child(button("full-build", None, "See full build", p, |s: &mut State| show_step(s, Step::Build)).w_full())
}

// ---------------------------------------------------------------------------------------------
// Build
// ---------------------------------------------------------------------------------------------

fn build_step(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let Some(id) = focus(s) else {
        return empty_state("Waiting for your champion", "Show or lock a champion in League and its build appears here.", None, p);
    };
    let mut out = col().w_full().gap(16.0);
    if advisable(&s.lcu) {
        out = out.child(matchup(c, id));
    }
    if build_failed(s, id) {
        let again = button("retry-build", Some(&icons::REFRESH), "Try again", p, request_builds);
        let error = s.build_error.as_deref().unwrap_or_default();
        return out.child(empty_state("Couldn't load your build", error, Some(again), p));
    }
    out.child(match report_for(s, id) {
        Some(report) => report_body(c, report),
        None => empty_state("Loading the build", "This takes a second or two.", None, p),
    })
}

/// Who the player is up against, and how the pick looks in this draft.
fn matchup(c: &Ctx, id: i64) -> El {
    let (s, p) = (c.s, &c.p);
    let Some(enemy) = opponent(s) else {
        return notice("No lane opponent yet. Choose an enemy above to set your matchup.", None, p);
    };
    let chosen = s.draft.choices.opponent == Some(enemy.champion_id);
    let basis = match s.draft.advice.opponent {
        _ if chosen => "Your choice for this draft".to_string(),
        Some((_, chance)) if chance < SURE_ROLE => {
            format!("{:.0}% likely. Choose another enemy above if not", chance * 100.0)
        }
        _ => "Your likely lane opponent".to_string(),
    };
    let pick = suggestion(s, id);
    let count = if c.compact() { 2 } else { 3 };
    row()
        .w_full()
        .h(60.0)
        .px(14.0)
        .gap(12.0)
        .items_center()
        .radius(14.0)
        .fill(p.panel)
        .child(c.portrait(enemy.champion_key.as_deref().unwrap_or_default(), &enemy.champion_name, 36.0))
        .child(
            col()
                .shrink()
                .gap(2.0)
                .child(text(format!("Against {}", enemy.champion_name)).font(ty::BODY_STRONG).color(p.text).truncate())
                .child(text(&basis).font(ty::SMALL).color(p.muted).truncate().help_when_truncated(&basis)),
        )
        .child(
            row()
                .grow(1.0)
                .shrink()
                .justify_end()
                .gap(16.0)
                .items_center()
                .children(pick.map(|pick| short_reasons(c, pick, count)).unwrap_or_default()),
        )
        .children(pick.map(|pick| estimate(c, pick).pl(8.0)))
}

fn waiting(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let (title, body, color) = if s.lcu.connected {
        (
            "Ready for champ select",
            "Bans, picks and your build show up here as soon as champ select starts.",
            p.good,
        )
    } else {
        ("League isn't open", "Start the League client and this page follows your draft.", p.muted)
    };
    let browse = button("to-builds", None, "Browse builds", p, |s: &mut State| open_tab(s, Tab::Builds));
    col()
        .w_full()
        .items_center()
        .child(
            el().size(72.0, 72.0)
                .radius(22.0)
                .continuous_corners()
                .fill(p.panel)
                .center()
                .child(ui_icon_el(&icons::SWORDS, 30.0, color)),
        )
        .child(empty_state(title, body, Some(browse), p).py(22.0))
}

// ---------------------------------------------------------------------------------------------
// Scenes. Win rates are recorded; the drafts, mastery and pairings are made up.
// ---------------------------------------------------------------------------------------------

const PLAYER_CELL: usize = 3;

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
    let mastery = [("Kog'Maw", 14, 162_400), ("Jinx", 11, 118_900), ("Ashe", 8, 71_300), ("Sivir", 6, 38_200)];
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
    s.draft.seconds = Some(18);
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
    s.draft.seconds = Some(24);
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
    s.draft.seconds = Some(16);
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
    s.draft.seconds = Some(31);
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
