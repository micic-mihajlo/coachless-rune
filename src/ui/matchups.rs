//! Champion page section: lane matchups and teammate synergies.
//!
//! Pairings are kept per champion, role, rank and patch, and looked up by exactly those on every
//! frame, so rows can never appear under a champion or filter they don't belong to.

use std::rc::Rc;
use std::sync::Arc;

use rune::tok::TextStyle;
use rune::{Color, El, Latest, TextEdit, Tx, Waker, col, el, row, text, text_input};

use super::chrome::{TITLEBAR_H, unlock_button};
use super::parts::Ctx;
use super::theme::{Palette, button, empty_state, games, heading, notice, palette, panel, pressable, ty};
use super::{Section, State, Tab, open_build_for, request_meta, set_matchup, set_section};
use crate::assets::{icons, role_icon_el, ui_icon_el};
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

const TOP_CARDS: usize = 3;
const TOP_ROWS: usize = 5;
const CARD_GAP: f32 = 10.0;
const SIDE_GAP: f32 = 28.0;

const ROW_H: f32 = 50.0;
const ROLE_W: f32 = 110.0;
const RATE_W: f32 = 84.0;
const DIFF_W: f32 = 96.0;
const BAR_W: f32 = 136.0;
const GAMES_W: f32 = 88.0;
/// Differences this large fill the bar.
const BAR_RANGE: f64 = 6.0;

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
    worker: Latest<(Key, Result<Arc<Board>, String>)>,
    pending: Option<Key>,
    /// Oldest first.
    boards: Vec<(Key, Arc<Board>)>,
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

    fn board(&self, key: Key) -> Option<&Arc<Board>> {
        self.boards.iter().find(|(k, _)| *k == key).map(|(_, b)| b)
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
    // Combining patches needs Pro. Asking for one patch keeps the numbers and their label honest.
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
    if m.board(key).is_some() || (m.pending == Some(key) && m.worker.is_busy()) {
        return;
    }
    m.error = None;
    m.pending = Some(key);
    m.worker.request((dd, key, auth), |(dd, key, auth)| {
        let board = fetch_pairings(&dd, key.champion, key.role, key.rank, key.scope, &auth)
            .map(|p| Arc::new(Board::new(&dd, &p)));
        (key, board)
    });
}

/// Rank, patch or account changed. Boards are kept by rank and patch, so they stay right.
pub fn filters_changed(s: &mut State) {
    s.matchups.error = None;
}

/// Takes finished background work. True when something changed on screen.
pub fn poll(s: &mut State, _now: f64, _tx: &mut Tx) -> bool {
    let m = &mut s.matchups;
    let Some((key, result)) = m.worker.take() else {
        return false;
    };
    m.pending = None;
    match result {
        Ok(board) => {
            if m.boards.len() >= MAX_BOARDS {
                m.boards.remove(0);
            }
            m.boards.push((key, board));
        }
        Err(e) => m.error = Some((key, e)),
    }
    true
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
        return body.child(empty_state("Loading matchups", "Fetching win rates against and alongside every champion.", None, p));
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
        let message = "Combining patches needs Coachless Pro. These numbers cover one patch.";
        notice(message, Some(unlock_button(c, "matchups-unlock")), p)
    }));
    match m.table {
        Some(list) => body.child(table(c, board, list)),
        None => body.child(lanes(c, board)).child(teammates(c, board)),
    }
}

/// The threshold in plain words.
fn rule(c: &Ctx, board: &Board, who: &str) -> String {
    let need = format!("{who} needs {} games to be ranked", games(board.minimum));
    if board.minimum > MIN_GAMES {
        format!("{need}, 1 in every {RANKED_ONE_IN} {} plays here.", c.s.champ_name)
    } else {
        format!("{need}, so a few lucky wins don't count.")
    }
}

fn section_head(title: &str, detail: &str, actions: El, p: &Palette) -> El {
    row()
        .w_full()
        .items_end()
        .justify_between()
        .gap(24.0)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(4.0)
                .child(heading(title, p))
                .child(text(detail).font(ty::BODY).color(p.muted).wrap()),
        )
        .child(actions.shrink_by(0.0))
}

fn show_all(list: List, count: usize, p: &Palette) -> El {
    let key = match list {
        List::Lanes => "all-lanes",
        List::Teammates => "all-teammates",
    };
    button(key, None, &format!("Show all {count}"), p, move |s: &mut State, tx: &mut Tx| {
        show_table(s, tx, Some(list));
    })
}

fn lanes(c: &Ctx, board: &Board) -> El {
    let p = &c.p;
    let detail = format!(
        "Against other {} champions, compared with {}'s {:.1}% average. {}",
        c.s.role.label().to_lowercase(),
        c.s.champ_name,
        board.average,
        rule(c, board, "An opponent"),
    );
    col()
        .key("lanes")
        .w_full()
        .gap(18.0)
        .child(section_head("Lane matchups", &detail, show_all(List::Lanes, board.lanes.len(), p), p))
        .child(
            el().w_full()
                .equal_columns(2)
                .gap(SIDE_GAP)
                .items_start()
                .child(side(c, "Hardest", &board.hardest()))
                .child(side(c, "Easiest", &board.easiest())),
        )
}

/// The three that matter most as artwork, then the runners-up as rows.
fn side(c: &Ctx, title: &str, rows: &[&Row]) -> El {
    let p = &c.p;
    let out = col()
        .key(title)
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .child(text(title).font(ty::LABEL_STRONG).color(p.muted));
    if rows.is_empty() {
        return out.child(text("Not enough games to say.").font(ty::BODY).color(p.faint));
    }
    let side_w = (c.content_w() - SIDE_GAP) / 2.0;
    let w = (side_w - CARD_GAP * (TOP_CARDS - 1) as f32) / TOP_CARDS as f32;
    let h = (w * 1.3).min(if c.h < 760.0 { 190.0 } else { 250.0 });
    let (cards, rest) = rows.split_at(rows.len().min(TOP_CARDS));
    out.child(row().gap(CARD_GAP).children(cards.iter().map(|r| card(c, r, w, h))))
        .children((!rest.is_empty()).then(|| {
            col().w_full().children(rest.iter().map(|r| entry(c, List::Lanes, r)))
        }))
}

fn card(c: &Ctx, r: &Row, w: f32, h: f32) -> El {
    let p = &c.p;
    let label = col()
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .px(12.0)
        .pt(48.0)
        .pb(12.0)
        .gap(3.0)
        .gradient(p.bg.alpha(0.0), p.bg.alpha(0.93))
        .child(text(&r.name).font(ty::HEADING).color(p.text).truncate().help_when_truncated(&r.name))
        .child(
            row()
                .w_full()
                .items_baseline()
                .justify_between()
                .child(text(format!("{:.1}%", r.winrate)).font(ty::NUM).color(p.text))
                .child(text(points(r.diff)).font(ty::NUM).color(diff_color(r.diff, p))),
        )
        .child(text(format!("{} games", games(r.games))).font(ty::NUM_SMALL).color(p.muted));
    let art = c
        .loading_art(&r.key, "", w, h, 18.0)
        .key(format!("card-{}", r.key))
        .child(label);
    pressable(art, p, choose(List::Lanes, r))
        .press_scale(0.985)
        .hover_brightness(1.1)
        .label(describe(List::Lanes, r))
}

fn teammates(c: &Ctx, board: &Board) -> El {
    let p = &c.p;
    let detail = format!(
        "{}'s win rate with each teammate. {}",
        c.s.champ_name,
        rule(c, board, "A teammate"),
    );
    let roles = Role::ALL_PLAYABLE.into_iter().filter(|&r| r != c.s.role);
    col()
        .key("teammates")
        .w_full()
        .gap(18.0)
        .child(section_head(
            "Best teammates",
            &detail,
            show_all(List::Teammates, board.teammates.len(), p),
            p,
        ))
        .child(
            el().w_full()
                .equal_columns(4)
                .gap(14.0)
                .children(roles.map(|role| role_panel(c, role, &board.best_teammates(role)))),
        )
}

fn role_panel(c: &Ctx, role: Role, rows: &[&Row]) -> El {
    let p = &c.p;
    let out = panel(p)
        .key(format!("with-{}", role.label()))
        .min_w(0.0)
        .px(8.0)
        .py(14.0)
        .gap(8.0)
        .child(
            row()
                .px(8.0)
                .gap(7.0)
                .items_center()
                .child(role_icon_el(role, 14.0, p.faint))
                .child(text(role.label()).font(ty::LABEL_STRONG).color(p.muted)),
        );
    if rows.is_empty() {
        return out.child(
            el().w_full()
                .px(8.0)
                .child(text("Not enough games to say.").font(ty::BODY).color(p.faint).wrap()),
        );
    }
    out.child(col().w_full().children(rows.iter().map(|r| entry(c, List::Teammates, r))))
}

/// A compact row whose figures stack on the right, so it fits a quarter of the page.
fn entry(c: &Ctx, list: List, r: &Row) -> El {
    let p = &c.p;
    pressable(
        row()
            .key(format!("entry-{}", r.key))
            .w_full()
            .h(ROW_H)
            .px(8.0)
            .gap(10.0)
            .items_center()
            .radius(11.0),
        p,
        choose(list, r),
    )
    .press_scale(1.0)
    .label(describe(list, r))
    .child(c.portrait(&r.key, &r.name, 34.0))
    .child(
        col()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(1.0)
            .child(text(&r.name).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(&r.name))
            .child(text(format!("{} games", games(r.games))).font(ty::NUM_SMALL).color(p.faint).truncate()),
    )
    .child(
        col()
            .items_end()
            .shrink_by(0.0)
            .gap(1.0)
            .child(text(format!("{:.1}%", r.winrate)).font(ty::NUM).color(p.text))
            .child(text(points(r.diff)).font(ty::NUM_SMALL).color(diff_color(r.diff, p))),
    )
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
        List::Lanes => "All lane matchups",
        List::Teammates => "All teammates",
    };
    let detail = format!("Compared with {}'s {:.1}% average.", s.champ_name, board.average);
    let roles: Vec<Role> = Role::ALL_WITH_ANY.into_iter().filter(|&r| r != s.role).collect();
    let role_control = (list == List::Teammates).then(|| {
        c.role_control("teammate-role", &roles, m.teammate_role.unwrap_or(Role::All), |s, r| {
            s.matchups.teammate_role = Some(r);
        })
    });
    let search = row()
        .h(36.0)
        .w(180.0)
        .px(11.0)
        .gap(8.0)
        .items_center()
        .radius(11.0)
        .fill(Color::srgba(0xFFFFFF0D))
        .child(ui_icon_el(&icons::SEARCH, 14.0, p.faint))
        .child(
            text_input(&m.search, ty::LABEL)
                .key("matchups-search")
                .label("Find a champion in this table")
                .placeholder("Find a champion", p.faint)
                .color(p.text)
                .grow(1.0)
                .shrink()
                .on_edit(|s: &mut State| &mut s.matchups.search),
        );
    let less = button("matchups-less", None, "Show less", p, |s: &mut State, tx: &mut Tx| {
        show_table(s, tx, None);
    });
    let actions = row().items_center().gap(10.0).children(role_control).child(search).child(less);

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
                    table_row(s, list, r, board.ranked(r))
                }
                Line::TooFewGames => too_few_games(board.minimum),
            },
        )
    };
    col()
        .key("matchups-table")
        .w_full()
        .gap(14.0)
        .child(section_head(title, &detail, actions, p))
        .child(col().w_full().child(table_head(m, list, p)).child(body))
}

fn table_head(m: &Matchups, list: List, p: &Palette) -> El {
    let sort = |by: SortBy, label: &str| {
        let on = m.sort == by;
        let title = text(label)
            .font(if on { ty::LABEL_STRONG } else { ty::LABEL })
            .color(if on { p.text } else { p.muted });
        let arrow = on.then(|| {
            let turn = if m.descending { 0.0 } else { std::f32::consts::PI };
            ui_icon_el(&icons::CHEVRON_DOWN, 11.0, p.text).rotate(turn)
        });
        let head = pressable(
            row().key(format!("sort-{label}")).h(28.0).px(6.0).gap(4.0).items_center().radius(7.0),
            p,
            move |s: &mut State| s.matchups.sort_by(by),
        )
        .label(format!("Sort by {}", label.to_lowercase()));
        // The arrow goes on the side away from the edge the column is aligned to.
        if by == SortBy::Champion {
            head.child(title).children(arrow)
        } else {
            head.children(arrow).child(title)
        }
    };
    row()
        .w_full()
        .h(36.0)
        .px(14.0)
        .items_center()
        // Pulled left by the button's own padding, so its label sits over the portraits.
        .child(row().grow(1.0).child(sort(SortBy::Champion, "Champion").offset(-6.0, 0.0)))
        .children((list == List::Teammates).then(|| {
            el().w(ROLE_W).child(text("Role").font(ty::LABEL).color(p.muted))
        }))
        .child(row().w(RATE_W).justify_end().child(sort(SortBy::Winrate, "Win rate")))
        .child(
            row()
                .w(DIFF_W)
                .pr(6.0)
                .justify_end()
                .child(text("vs average").font(ty::LABEL).color(p.muted)),
        )
        .child(el().w(BAR_W))
        .child(row().w(GAMES_W).justify_end().child(sort(SortBy::Games, "Games")))
}

fn table_row(s: &State, list: List, r: &Row, ranked: bool) -> El {
    let p = palette(None);
    let c = Ctx { s, p, w: 0.0, h: 0.0 };
    let figure = |w: f32, value: String, font: TextStyle, color: Color| {
        row().w(w).pr(6.0).justify_end().child(text(value).font(font).color(color))
    };
    // A handful of games says nothing, so it isn't coloured as if it did.
    let (strong, diff) = if ranked { (p.text, diff_color(r.diff, &p)) } else { (p.faint, p.faint) };
    pressable(
        row().w_full().h(ROW_H).px(14.0).items_center().radius(12.0),
        &p,
        choose(list, r),
    )
    .press_scale(1.0)
    .label(describe(list, r))
    .child(
        row()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(12.0)
            .items_center()
            .child(c.portrait(&r.key, &r.name, 34.0).opacity(if ranked { 1.0 } else { 0.6 }))
            .child(
                text(&r.name)
                    .font(ty::BODY_STRONG)
                    .color(if ranked { p.text } else { p.muted })
                    .truncate()
                    .shrink()
                    .help_when_truncated(&r.name),
            ),
    )
    .children((list == List::Teammates).then(|| {
        row()
            .w(ROLE_W)
            .gap(7.0)
            .items_center()
            .child(role_icon_el(r.role, 14.0, p.faint))
            .child(text(r.role.label()).font(ty::LABEL).color(p.muted))
    }))
    .child(figure(RATE_W, format!("{:.1}%", r.winrate), ty::NUM, strong))
    .child(figure(DIFF_W, points(r.diff), ty::NUM, diff))
    .child(row().w(BAR_W).justify_end().children(ranked.then(|| bar(r.diff, &p))))
    .child(figure(GAMES_W, games(r.games), ty::NUM_SMALL, p.muted))
}

fn too_few_games(minimum: i64) -> El {
    let p = palette(None);
    row().w_full().h(ROW_H).px(14.0).pb(8.0).items_end().child(
        text(format!("Fewer than {} games, too few to trust", games(minimum)))
            .font(ty::LABEL_STRONG)
            .color(p.muted),
    )
}

/// Grows right from the champion's average when winning more, left when winning less.
fn bar(diff: f64, p: &Palette) -> El {
    const HALF: f32 = 52.0;
    let share = (diff / BAR_RANGE).clamp(-1.0, 1.0) as f32;
    let len = (HALF * share.abs()).max(2.0);
    let x = if share >= 0.0 { HALF } else { HALF - len };
    el().size(HALF * 2.0, 6.0)
        .radius(3.0)
        .fill(Color::srgba(0xFFFFFF0B))
        .child(el().absolute(x, 0.0).size(len, 6.0).radius(3.0).fill(diff_color(diff, p)))
        .child(el().absolute(HALF - 0.5, -3.0).size(1.0, 12.0).fill(Color::srgba(0xFFFFFF40)))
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
        s.matchups.boards.push((key, Arc::new(recorded(dd))));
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
