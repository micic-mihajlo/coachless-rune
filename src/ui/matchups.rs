//! Champion page section: lane matchups and teammate synergies.
//!
//! Pairings are kept per champion, role, rank and patch, and looked up by exactly those on every
//! frame, so rows can never appear under a champion or filter they don't belong to.

use std::f32::consts::PI;
use std::rc::Rc;
use std::sync::Arc;

use rune::{Align, Color, El, Latest, SurfaceFit, TextEdit, Tx, Waker, col, el, row, text, text_input};

use super::chrome::{TITLEBAR_H, unlock_button};
use super::explore::{cell, figure, first_label, label, labels, named, search_box, table_row};
use super::parts::Ctx;
use super::theme::{
    CONTROL_H, Palette, STEP, button, empty_state, games, games_stat, notice, palette, pressable, sort_mark, stacked,
    sticky_labels, table_body, ty, winrate_color, winrate_signal,
};
use super::{Section, State, Tab, open_build_for, request_meta, set_matchup, set_section};
use crate::assets::{icons, ready_pixels, role_icon_el, ui_icon_el};
use crate::cache::{ANSWERS, Edition};
use crate::coachless::{DDragonData, PatchScope, RankBracket, Role, normalize_name};
use crate::pairings::{Pairing, Pairings, fetch_pairings, parse_pairings};
use crate::scenes;

/// A pairing is ranked once it makes up 1 in this many of the champion's games...
const RANKED_ONE_IN: i64 = 100;
/// ...and never on fewer games than this, however rarely the champion is played.
const MIN_GAMES: i64 = 200;
/// Win rates this close to the average are noise, so they get no colour.
const NOISE: f64 = 0.5;
/// Champion, role, rank and patch combinations kept in memory.
const MAX_BOARDS: usize = 32;

const TOP_ROWS: usize = 5;
const CARD_GAP: f32 = 12.0;
const ROW_H: f32 = 52.0;
/// The first row of a card, which has art behind it.
const FIRST_H: f32 = 72.0;
const PAD: f32 = 16.0;

// Columns of the two matchup cards...
const RANK_W: f32 = 26.0;
const RATE_W: f32 = 70.0;
const DIFF_W: f32 = 80.0;
const GAMES_W: f32 = 62.0;
// ...of the four teammate cards...
const MATE_RANK_W: f32 = 20.0;
const MATE_RATE_W: f32 = 56.0;
// ...and of the full table.
const ROLE_W: f32 = 120.0;
const TABLE_NUMBER_W: f32 = 116.0;

/// Everything the numbers depend on.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Key {
    champion: i64,
    role: Role,
    rank: RankBracket,
    scope: PatchScope,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum List {
    Lanes,
    Teammates,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum SortBy {
    Champion,
    #[default]
    Winrate,
    Games,
}

#[derive(Clone, Debug, PartialEq)]
struct Row {
    name: String,
    key: String,
    role: Role,
    winrate: f64,
    /// Points above or below the champion's average.
    diff: f64,
    games: i64,
}

/// One champion's pairings, ready to draw.
#[derive(Debug, PartialEq)]
struct Board {
    /// The champion's win rate across all of its lane matchups.
    average: f64,
    /// Games a pairing needs to be ranked.
    minimum: i64,
    lanes: Vec<Row>,
    teammates: Vec<Row>,
}

/// A line of the full table.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Line {
    Row(usize),
    /// Everything below this line has too few games to rank.
    TooFewGames,
}

#[derive(Default)]
pub struct Matchups {
    worker: Latest<(Key, Edition, Result<Arc<Board>, String>)>,
    pending: Option<Key>,
    /// Oldest first, with the edition each was asked for in.
    boards: Vec<(Key, Arc<Board>, Edition)>,
    error: Option<(Key, String)>,
    /// The champion and role the table below was opened for.
    shown: Option<(i64, Role)>,
    /// The full table, when open.
    table: Option<List>,
    sort: SortBy,
    descending: bool,
    search: TextEdit,
    teammate_role: Option<Role>,
}

impl Matchups {
    pub fn attach_waker(&mut self, waker: &Waker) {
        self.worker.set_waker(waker.clone());
    }

    pub fn loading(&self) -> bool {
        self.worker.is_pending()
    }

    fn board(&self, key: Key) -> Option<&Arc<Board>> {
        self.boards.iter().find(|b| b.0 == key).map(|b| &b.1)
    }

    fn set_table(&mut self, table: Option<List>) {
        self.table = table;
        self.sort = SortBy::Winrate;
        // Opponents to fear first, partners to look for first.
        self.descending = table == Some(List::Teammates);
        self.search = TextEdit::new("");
        self.teammate_role = None;
    }

    fn sort_by(&mut self, by: SortBy) {
        self.descending = if self.sort == by { !self.descending } else { by != SortBy::Champion };
        self.sort = by;
    }
}

impl Board {
    fn new(dd: &DDragonData, pairings: &Pairings) -> Self {
        // Every game has one lane opponent, so matchups add up to all of the champion's games.
        let total: i64 = pairings.matchups.iter().map(|r| r.games).sum();
        let average = pairings.matchups.iter().map(|r| r.winrate * r.games as f64).sum::<f64>()
            / total.max(1) as f64;
        let rows = |pairings: &[Pairing]| -> Vec<Row> {
            let mut rows: Vec<Row> = pairings
                .iter()
                .filter_map(|r| {
                    Some(Row {
                        name: dd.champ_name(r.champion_id),
                        key: dd.champ_key_opt(r.champion_id)?,
                        role: r.role,
                        winrate: r.winrate,
                        // From the figures as shown, so the subtraction adds up on screen.
                        diff: tenth(r.winrate) - tenth(average),
                        games: r.games,
                    })
                })
                .collect();
            rows.sort_by(|a, b| b.winrate.total_cmp(&a.winrate));
            rows
        };
        Self {
            average,
            minimum: minimum_games(total),
            lanes: rows(&pairings.matchups),
            teammates: rows(&pairings.synergies),
        }
    }

    fn rows(&self, list: List) -> &[Row] {
        match list {
            List::Lanes => &self.lanes,
            List::Teammates => &self.teammates,
        }
    }

    fn ranked(&self, r: &Row) -> bool {
        r.games >= self.minimum
    }

    fn easiest(&self) -> Vec<&Row> {
        self.lanes.iter().filter(|r| self.ranked(r) && r.diff > 0.0).take(TOP_ROWS).collect()
    }

    fn hardest(&self) -> Vec<&Row> {
        self.lanes.iter().rev().filter(|r| self.ranked(r) && r.diff < 0.0).take(TOP_ROWS).collect()
    }

    fn best_teammates(&self, role: Role) -> Vec<&Row> {
        self.teammates.iter().filter(|r| r.role == role && self.ranked(r)).take(TOP_ROWS).collect()
    }
}

fn tenth(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn minimum_games(total: i64) -> i64 {
    (total as f64 / RANKED_ONE_IN as f64).ceil().max(MIN_GAMES as f64) as i64
}

/// What the page is asking for right now.
fn wanted(s: &State) -> Option<Key> {
    let (champion, _) = s.dd.as_ref()?.resolve_champion(&s.champ_name)?;
    // Combining patches needs Premium. Asking for one patch keeps the numbers and their label honest.
    let extra = if s.account.has_pro() { s.scope.extra } else { 0 };
    Some(Key { champion, role: s.role, rank: s.rank, scope: PatchScope { extra, ..s.scope } })
}

/// Called when the screen is shown. Loads what is missing.
pub fn open(s: &mut State) {
    if s.is_scene {
        return;
    }
    let (Some(key), Some(dd)) = (wanted(s), s.dd.clone()) else {
        return;
    };
    let auth = s.account.clone();
    let m = &mut s.matchups;
    let champion = Some((key.champion, key.role));
    if m.shown != champion {
        m.shown = champion;
        m.set_table(None);
    }
    let edition = ANSWERS.edition();
    let current = m.boards.iter().any(|b| b.0 == key && b.2 == edition);
    if current || (m.pending == Some(key) && m.worker.is_busy()) {
        return;
    }
    m.error = None;
    m.pending = Some(key);
    m.worker.request((dd, key, auth), move |(dd, key, auth)| {
        let board = fetch_pairings(&dd, key.champion, key.role, key.rank, key.scope, &auth)
            .map(|p| Arc::new(Board::new(&dd, &p)));
        (key, edition, board)
    });
}

/// The list of patches changed, and boards are kept by their patch's place in it.
pub fn forget(s: &mut State) {
    s.matchups.worker.cancel();
    s.matchups.pending = None;
    s.matchups.boards.clear();
}

/// Rank, patch or account changed. Boards are kept by rank and patch, so they stay right.
pub fn filters_changed(s: &mut State) {
    s.matchups.error = None;
}

/// Takes finished background work. True when something changed on screen.
pub fn poll(s: &mut State, _now: f64, _tx: &mut Tx) -> bool {
    let m = &mut s.matchups;
    let landed = m.worker.take();
    let changed = landed.is_some();
    if let Some((key, edition, result)) = landed {
        m.pending = None;
        let shown = m.boards.iter().position(|b| b.0 == key);
        match (result, shown) {
            (Ok(board), shown) => {
                if let Some(old) = shown.or((m.boards.len() >= MAX_BOARDS).then_some(0)) {
                    m.boards.remove(old);
                }
                m.boards.push((key, board, edition));
            }
            // Without newer numbers, the ones on screen are still the best there are.
            (Err(_), Some(old)) => m.boards[old].2 = edition,
            (Err(e), None) => m.error = Some((key, e)),
        }
    }
    let on_screen = s.tab == Tab::Builds && s.section == Section::Matchups;
    if on_screen && wanted(s).is_some_and(|key| s.matchups.board(key).is_some()) {
        open(s);
    }
    changed
}

/// Swaps between the best and worst, and one full table.
fn show_table(s: &mut State, tx: &mut Tx, table: Option<List>) {
    s.matchups.set_table(table);
    tx.instant();
    tx.scroll_key_to("matchups", TITLEBAR_H + 16.0);
}

/// An opponent becomes the matchup on the build page; a teammate opens in their own role.
fn choose(list: List, r: &Row) -> impl Fn(&mut State, &mut Tx) + 'static {
    let (name, key, role) = (r.name.clone(), r.key.clone(), r.role);
    move |s, tx| {
        match list {
            List::Lanes => {
                set_section(s, Section::Build);
                set_matchup(s, &name, &key);
            }
            List::Teammates => open_build_for(s, &name, &key, role),
        }
        tx.scroll_to_instant(format!("stage-{}", Tab::Builds.label()), 0.0, 0.0);
    }
}

fn describe(list: List, r: &Row) -> String {
    let stats = format!("{:.1}% win rate, {} from average, {} games", r.winrate, points(r.diff), games(r.games));
    match list {
        List::Lanes => format!("{}, {stats}. Set as your matchup", r.name),
        List::Teammates => format!("{} {}, {stats}. Open champion", r.name, r.role.label()),
    }
}

/// `+3.0`, `−2.5` or `0.0`.
fn points(diff: f64) -> String {
    if diff.abs() < 0.05 {
        "0.0".into()
    } else if diff < 0.0 {
        format!("\u{2212}{:.1}", diff.abs())
    } else {
        format!("+{diff:.1}")
    }
}

fn diff_color(diff: f64, p: &Palette) -> Color {
    if diff >= NOISE {
        p.good
    } else if diff <= -NOISE {
        p.bad
    } else {
        p.muted
    }
}

// ---------------------------------------------------------------------------------------------
// Best and worst
// ---------------------------------------------------------------------------------------------

/// Expects the full width of [`Ctx::page`].
pub fn view(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let m = &s.matchups;
    let key = wanted(s);
    let body = col().key("matchups").w_full().gap(36.0);

    let failed = m.error.as_ref().filter(|(k, _)| Some(*k) == key).map(|(_, e)| e);
    let error = failed.or(s.build_error.as_ref().filter(|_| s.dd.is_none()));
    if let Some(error) = error {
        let retry = button("matchups-retry", Some(&icons::REFRESH), "Try again", p, |s: &mut State| {
            if s.dd.is_some() { open(s) } else { request_meta(s) }
        });
        return body.child(empty_state("Couldn't load matchups", error, Some(retry), p));
    }
    let Some(board) = key.and_then(|k| m.board(k)) else {
        return body.child(c.loading("Loading matchups", "Fetching win rates against and alongside every champion."));
    };
    if board.lanes.is_empty() {
        let message = format!(
            "Coachless has no {} {} games for this patch and rank. Try another role or a wider rank.",
            s.champ_name,
            s.role.label().to_lowercase(),
        );
        return body.child(empty_state("No games here yet", &message, None, p));
    }

    let body = body.children((s.scope.extra > 0 && !s.account.has_pro()).then(|| {
        let message = "Combining patches needs Coachless Premium. These numbers cover one patch.";
        notice(message, Some(unlock_button(c, "matchups-unlock")), p)
    }));
    match m.table {
        Some(list) => body.child(table(c, board, list)),
        None => body.child(lanes(c, board)).child(teammates(c, board)),
    }
}

fn section_head(title: &str, detail: &str, p: &Palette) -> El {
    col()
        .min_w(0.0)
        .shrink()
        .gap(6.0)
        .child(text(title).font(ty::SECTION).color(p.text))
        .child(text(detail).font(ty::BODY).color(p.muted).wrap())
}

fn lane_name(role: Role) -> &'static str {
    match role {
        Role::Top => "Top lane",
        Role::Mid => "Mid lane",
        Role::Bot => "Bot lane",
        _ => role.label(),
    }
}

/// Opens every pairing in one table.
fn show_all(list: List, count: usize, p: &Palette) -> El {
    let (key, what) = match list {
        List::Lanes => ("all-lanes", "matchups"),
        List::Teammates => ("all-teammates", "synergies"),
    };
    button(key, None, &format!("All {count} {what}"), p, move |s: &mut State, tx: &mut Tx| {
        show_table(s, tx, Some(list));
    })
    .w_full()
    .fill(p.panel)
    .border(1.0, p.line)
}

fn lanes(c: &Ctx, board: &Board) -> El {
    let p = &c.p;
    let detail = format!(
        "{}'s win rate against other {} champions, compared with a {:.1}% average.",
        c.s.champ_name,
        lane_name(c.s.role).to_lowercase(),
        board.average,
    );
    col()
        .key("lanes")
        .w_full()
        .gap(18.0)
        .child(section_head("Matchups", &detail, p))
        .child(
            col()
                .w_full()
                .gap(CARD_GAP)
                .child(
                    el().w_full()
                        .equal_columns(2)
                        .gap(CARD_GAP)
                        .items_start()
                        .child(lane_card(c, true, &board.easiest(), board.minimum))
                        .child(lane_card(c, false, &board.hardest(), board.minimum)),
                )
                .child(show_all(List::Lanes, board.lanes.len(), p)),
        )
}

/// The opponents a champion does best or worst against.
fn lane_card(c: &Ctx, wins: bool, rows: &[&Row], minimum: i64) -> El {
    let p = &c.p;
    let mark = ui_icon_el(&icons::CARET_DOWN, 10.0, if wins { p.good } else { p.bad });
    let (title, mark) = if wins { ("Wins most against", mark.rotate(PI)) } else { ("Loses most against", mark) };
    let head = labels()
        .child(row().w(RANK_W).shrink_by(0.0).child(mark))
        .child(first_label(c, title))
        .child(label(c, RATE_W, "Win rate"))
        .child(label(c, DIFF_W, "vs average"))
        .child(label(c, GAMES_W, "Games"));
    let entries = rows.iter().enumerate().map(|(i, r)| {
        let first = i == 0;
        entry(c, List::Lanes, i, r, rows.len())
            .child(
                row().grow(1.0).shrink().min_w(0.0).pr(8.0).child(
                    text(&r.name)
                        .font(if first { ty::HEADING } else { ty::BODY_STRONG })
                        .color(p.text)
                        .truncate()
                        .help_when_truncated(&r.name)
                        .shrink(),
                ),
            )
            .child(cell(RATE_W, rate(r, first, p)))
            .child(cell(DIFF_W, figure(points(r.diff), diff_color(r.diff, p))))
            .child(cell(GAMES_W, figure(games(r.games), p.muted)))
    });
    card(title, head, p).children(entries).children(rows.is_empty().then(|| too_few(c, "matchups", minimum)))
}

/// A short table, with quieter lines than the long ones have.
fn card(key: &str, head: El, p: &Palette) -> El {
    col()
        .key(key)
        .w_full()
        .min_w(0.0)
        .radius(18.0)
        .clip_rounded(18.0)
        .fill(p.panel)
        .border(1.0, p.line)
        .child(head.border_sides([0.0, 0.0, 1.0, 0.0], p.line))
}

fn teammates(c: &Ctx, board: &Board) -> El {
    let p = &c.p;
    let detail = format!("{}'s win rate with each teammate, by role.", c.s.champ_name);
    let roles = Role::ALL_PLAYABLE.into_iter().filter(|&r| r != c.s.role);
    col().key("teammates").w_full().gap(18.0).child(section_head("Synergies", &detail, p)).child(
        col()
            .w_full()
            .gap(CARD_GAP)
            .child(
                el().w_full()
                    .equal_columns(4)
                    .gap(CARD_GAP)
                    .items_start()
                    .children(roles.map(|role| role_card(c, role, &board.best_teammates(role), board.minimum))),
            )
            .child(show_all(List::Teammates, board.teammates.len(), p)),
    )
}

fn role_card(c: &Ctx, role: Role, rows: &[&Row], minimum: i64) -> El {
    let p = &c.p;
    let head = labels()
        .px(PAD)
        .gap(8.0)
        .child(role_icon_el(role, 16.0, p.muted))
        .child(first_label(c, lane_name(role)))
        .child(label(c, MATE_RATE_W, "Win rate"));
    let entries = rows.iter().enumerate().map(|(i, r)| {
        entry(c, List::Teammates, i, r, rows.len())
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .pr(6.0)
                    .gap(1.0)
                    .child(text(&r.name).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(&r.name))
                    .child(text(format!("{} games", games(r.games))).font(ty::NUM_TINY).color(p.faint).truncate()),
            )
            .child(rate(r, false, p))
    });
    card(&format!("with-{}", role.label()), head, p)
        .children(entries)
        .children(rows.is_empty().then(|| too_few(c, "teammates", minimum)))
}

/// What a card says when nothing in it can be ranked.
fn too_few(c: &Ctx, what: &str, minimum: i64) -> El {
    let message = format!("No {what} with {} games or more.", games(minimum));
    row().w_full().padding(PAD).child(text(message).font(ty::BODY).color(c.p.faint).wrap().shrink())
}

/// A win rate over its signal.
fn rate(r: &Row, large: bool, p: &Palette) -> El {
    stacked(
        text(format!("{:.1}%", r.winrate))
            .font(if large { ty::FIGURE } else { ty::NUM })
            .color(winrate_color(r.winrate, p)),
        winrate_signal(r.winrate, STEP, p),
    )
}

/// The start of a card's row: its place and the champion's face. The first of `count` is taller,
/// with the champion's splash behind it.
fn entry(c: &Ctx, list: List, i: usize, r: &Row, count: usize) -> El {
    let p = &c.p;
    let first = i == 0;
    let teammate = list == List::Teammates;
    let (h, art) = match (first, teammate) {
        (true, false) => (FIRST_H, 44.0),
        (true, true) => (FIRST_H, 34.0),
        (false, false) => (ROW_H, 34.0),
        (false, true) => (ROW_H, 30.0),
    };
    let place = text((i + 1).to_string()).font(ty::NUM_SMALL).color(if first { p.text } else { p.faint });
    let line = if i + 1 == count { 0.0 } else { 1.0 };
    let body = row()
        .key(format!("entry-{}", r.key))
        .w_full()
        .h(h)
        .px(PAD)
        .items_center()
        .border_sides([0.0, 0.0, line, 0.0], p.line);
    pressable(body, p, choose(list, r))
        .press_scale(1.0)
        .focus_ring(1.0, -1.0, p.good)
        .label(describe(list, r))
        .children(first.then(|| backdrop(c, &r.key, teammate)))
        .child(row().w(if teammate { MATE_RANK_W } else { RANK_W }).shrink_by(0.0).child(place))
        .child(el().shrink_by(0.0).pr(if teammate { 8.0 } else { 12.0 }).child(c.portrait(&r.key, &r.name, art)))
}

/// Splash art behind the first row of a card, fading in from where the name ends. A row with more
/// numbers has it fade out again before them.
fn backdrop(c: &Ctx, key: &str, to_edge: bool) -> El {
    // The row's own width, less what the borders take.
    let columns = if to_edge { 4.0 } else { 2.0 };
    let w = (c.content_w() - CARD_GAP * (columns - 1.0)) / columns - 2.0;
    let numbers = RATE_W + DIFF_W + GAMES_W + PAD - 20.0;
    let art = if to_edge {
        el().pin(Some(w * 0.3), Some(0.0), Some(0.0), Some(0.0)).mask_fade_x(0.7, 0.0).opacity(0.55)
    } else {
        el().pin(Some(w * 0.24), Some(0.0), Some(numbers), Some(0.0)).mask_fade_x(0.5, 0.3).opacity(0.75)
    };
    let art = match ready_pixels(&c.s.assets.champion_centered_splash(key)) {
        Some(px) => art.pixels_fit(px, SurfaceFit::Fill).surface_anchor(Align::Center, Align::Start),
        None => art,
    };
    art.inert()
}

// ---------------------------------------------------------------------------------------------
// Every pairing
// ---------------------------------------------------------------------------------------------

/// Filtered and sorted. Pairings with too few games always follow the ranked ones: otherwise a
/// single lucky game tops the table at 100%.
fn lines(board: &Board, list: List, m: &Matchups) -> Vec<Line> {
    let rows = board.rows(list);
    let query = normalize_name(&m.search.text);
    let mut found: Vec<usize> = (0..rows.len())
        .filter(|&i| m.teammate_role.is_none_or(|role| role == Role::All || rows[i].role == role))
        .filter(|&i| query.is_empty() || normalize_name(&rows[i].name).contains(&query))
        .collect();
    found.sort_by(|&a, &b| {
        let (a, b) = (&rows[a], &rows[b]);
        let order = match m.sort {
            SortBy::Champion => a.name.cmp(&b.name),
            SortBy::Winrate => a.winrate.total_cmp(&b.winrate),
            SortBy::Games => a.games.cmp(&b.games),
        };
        let order = if m.descending { order.reverse() } else { order };
        board.ranked(b).cmp(&board.ranked(a)).then(order)
    });
    let split = found.iter().position(|&i| !board.ranked(&rows[i]));
    let mut out: Vec<Line> = found.into_iter().map(Line::Row).collect();
    if let Some(at) = split {
        out.insert(at, Line::TooFewGames);
    }
    out
}

fn table(c: &Ctx, board: &Arc<Board>, list: List) -> El {
    let (s, p) = (c.s, &c.p);
    let m = &s.matchups;
    let title = match list {
        List::Lanes => "All matchups",
        List::Teammates => "All synergies",
    };
    let detail = format!("Compared with {}'s {:.1}% average.", s.champ_name, board.average);
    let roles: Vec<Role> = Role::ALL_WITH_ANY.into_iter().filter(|&r| r != s.role).collect();
    let role_control = (list == List::Teammates).then(|| {
        c.role_control("teammate-role", &roles, m.teammate_role.unwrap_or(Role::All), |s, r| {
            s.matchups.teammate_role = Some(r);
        })
    });
    let search = search_box(
        190.0,
        text_input(&m.search, ty::LABEL)
            .key("matchups-search")
            .label("Find a champion in this table")
            .placeholder("Find a champion", p.faint)
            .on_edit(|s: &mut State| &mut s.matchups.search),
        p,
    );
    let less = button("matchups-less", None, "Show less", p, |s: &mut State, tx: &mut Tx| {
        show_table(s, tx, None);
    })
    .h(CONTROL_H);
    let head = row()
        .w_full()
        .items_end()
        .gap(8.0)
        .child(section_head(title, &detail, p).grow(1.0))
        .children(role_control)
        .child(search.shrink_by(0.0))
        .child(less);

    let lines: Rc<[Line]> = lines(board, list, m).into();
    let body = if lines.is_empty() {
        el().w_full()
            .py(56.0)
            .center()
            .child(text("No champion matches.").font(ty::BODY).color(p.muted))
    } else {
        let (keys, keyed) = (lines.clone(), board.clone());
        let (count, board) = (lines.len(), board.clone());
        col().key("matchups-rows").w_full().virtual_rows(
            count,
            ROW_H,
            move |_: &State, i| match keys[i] {
                Line::Row(at) => {
                    let r = &keyed.rows(list)[at];
                    format!("{}-{}", r.key, r.role.label()).into()
                }
                Line::TooFewGames => "too-few-games".into(),
            },
            move |s: &State, i| match lines[i] {
                Line::Row(at) => {
                    let r = &board.rows(list)[at];
                    pairing_row(s, list, r, board.ranked(r), i + 1 == count)
                }
                Line::TooFewGames => too_few_games(board.minimum),
            },
        )
    };
    col()
        .key("matchups-table")
        .w_full()
        .gap(16.0)
        .child(head)
        .child(col().w_full().child(sticky_labels(headings(c, list), p)).child(table_body(p).child(body)))
}

fn headings(c: &Ctx, list: List) -> El {
    let (m, p) = (&c.s.matchups, &c.p);
    let sort = |by: SortBy, label: &str| {
        let on = m.sort == by;
        let title = text(label).font(ty::SMALL).color(if on { p.text } else { p.muted });
        let mark = on.then(|| sort_mark(p).rotate(if m.descending { 0.0 } else { PI }));
        let head = pressable(
            row().key(format!("sort-{label}")).h(28.0).px(6.0).gap(4.0).items_center().radius(8.0),
            p,
            move |s: &mut State| s.matchups.sort_by(by),
        )
        .checked(on)
        .label(format!("Sort by {}", label.to_lowercase()));
        // The mark goes on the side away from the edge the column is aligned to. The button's
        // padding hangs outside, so the label lines up with what is under it.
        if by == SortBy::Champion {
            head.child(title).children(mark).ml(-6.0)
        } else {
            head.children(mark).child(title).mr(-6.0)
        }
    };
    labels()
        .child(row().grow(1.0).child(sort(SortBy::Champion, "Champion")))
        .children((list == List::Teammates).then(|| {
            el().w(ROLE_W).shrink_by(0.0).child(text("Role").font(ty::SMALL).color(p.muted))
        }))
        .child(cell(TABLE_NUMBER_W, sort(SortBy::Winrate, "Win rate")))
        .child(label(c, TABLE_NUMBER_W, "vs average"))
        .child(cell(TABLE_NUMBER_W, sort(SortBy::Games, "Games")))
}

fn pairing_row(s: &State, list: List, r: &Row, ranked: bool, last: bool) -> El {
    let p = palette();
    let c = Ctx::new(s, 0.0, 0.0);
    // A handful of games says nothing, so it isn't coloured as if it did.
    let (won, diff) = if ranked {
        (rate(r, false, &p), diff_color(r.diff, &p))
    } else {
        (figure(format!("{:.1}%", r.winrate), p.faint), p.faint)
    };
    pressable(table_row(ROW_H, last, &p), &p, choose(list, r))
        .press_scale(1.0)
        .focus_ring(1.0, -1.0, p.good)
        .label(describe(list, r))
        .child(
            named(&c, c.portrait(&r.key, &r.name, 36.0), &r.name).opacity(if ranked { 1.0 } else { 0.6 }),
        )
        .children((list == List::Teammates).then(|| {
            row()
                .w(ROLE_W)
                .shrink_by(0.0)
                .gap(8.0)
                .items_center()
                .child(role_icon_el(r.role, 15.0, p.faint))
                .child(text(r.role.label()).font(ty::LABEL).color(p.muted))
        }))
        .child(cell(TABLE_NUMBER_W, won))
        .child(cell(TABLE_NUMBER_W, figure(points(r.diff), diff)))
        .child(cell(TABLE_NUMBER_W, games_stat(r.games, &p)))
}

fn too_few_games(minimum: i64) -> El {
    let p = palette();
    table_row(ROW_H, false, &p).child(
        text(format!("Fewer than {} games, too few to trust", games(minimum)))
            .font(ty::LABEL_STRONG)
            .color(p.muted),
    )
}

// ---------------------------------------------------------------------------------------------
// Scene
// ---------------------------------------------------------------------------------------------

/// Kog'Maw bot, Emerald+ on patch 16.24, as recorded. Every matchup is kept; teammates are
/// trimmed to the most common in each role plus a few with a handful of games.
fn recorded(dd: &DDragonData) -> Board {
    let raw = include_str!("../fixtures/matchups_kogmaw_bot.json");
    Board::new(dd, &parse_pairings(&serde_json::from_str(raw).expect("fixture is valid JSON")))
}

pub fn scene(s: &mut State) {
    scenes::builds(s);
    s.section = Section::Matchups;
    if let (Some(key), Some(dd)) = (wanted(s), &s.dd) {
        s.matchups.boards.push((key, Arc::new(recorded(dd)), Edition::default()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Board {
        recorded(&scenes::demo_metadata())
    }

    fn names<'a>(rows: &[&'a Row]) -> Vec<&'a str> {
        rows.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn hardest_and_easiest_ignore_lucky_streaks() {
        let b = board();
        assert_eq!(b.minimum, 990);
        assert!(b.lanes[0].winrate > 99.0 && b.lanes[0].games < 10);
        assert_eq!(names(&b.hardest())[..3], ["Twitch", "Yasuo", "Smolder"]);
        assert_eq!(names(&b.easiest())[0], "Kai'Sa");
        for role in [Role::Top, Role::Jungle, Role::Mid, Role::Support] {
            let best = b.best_teammates(role);
            assert_eq!(best.len(), TOP_ROWS);
            assert!(best.iter().all(|r| r.role == role && r.games >= b.minimum));
        }
    }

    #[test]
    fn differences_match_the_rounded_figures_beside_them() {
        let b = board();
        let twitch = b.hardest()[0];
        assert_eq!(format!("{:.1} {:.1}", b.average, twitch.winrate), "52.7 50.2");
        assert_eq!(points(twitch.diff), "\u{2212}2.5");
        assert_eq!(points(-0.0), "0.0");
    }

    #[test]
    fn rarely_played_champions_still_need_a_real_sample() {
        assert_eq!(minimum_games(1_951), MIN_GAMES);
        assert_eq!(minimum_games(98_942), 990);
    }

    #[test]
    fn small_samples_stay_last_in_every_order() {
        let b = board();
        let mut m = Matchups::default();
        for list in [List::Lanes, List::Teammates] {
            m.set_table(Some(list));
            for by in [SortBy::Winrate, SortBy::Winrate, SortBy::Games, SortBy::Games, SortBy::Champion] {
                m.sort_by(by);
                let lines = lines(&b, list, &m);
                let split = lines.iter().position(|l| *l == Line::TooFewGames).unwrap();
                assert_eq!(lines.len(), b.rows(list).len() + 1);
                for (i, line) in lines.iter().enumerate() {
                    if let Line::Row(at) = line {
                        assert_eq!(b.ranked(&b.rows(list)[*at]), i < split);
                    }
                }
            }
        }
    }

    #[test]
    fn search_and_role_narrow_the_table_together() {
        let b = board();
        let mut m = Matchups::default();
        m.set_table(Some(List::Teammates));
        m.teammate_role = Some(Role::Support);
        m.search = TextEdit::new("lulu");
        let found: Vec<&Row> = lines(&b, List::Teammates, &m)
            .iter()
            .filter_map(|l| match l {
                Line::Row(at) => Some(&b.teammates[*at]),
                Line::TooFewGames => None,
            })
            .collect();
        assert_eq!(names(&found), ["Lulu"]);
        assert_eq!(found[0].role, Role::Support);
    }

    #[test]
    fn rows_belong_to_the_open_champion_role_and_filters() {
        let shown = |s: &State| wanted(s).and_then(|k| s.matchups.board(k)).is_some();
        let mut s = State::default();
        scene(&mut s);
        assert!(shown(&s));
        s.role = Role::Mid;
        assert!(!shown(&s));
        s.role = Role::Bot;
        s.rank = RankBracket::All;
        assert!(!shown(&s));
        s.rank = RankBracket::EmeraldPlus;
        s.champ_name = "Jax".into();
        assert!(!shown(&s));
    }
}
