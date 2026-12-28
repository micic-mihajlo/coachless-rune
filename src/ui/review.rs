//! Match history and game review: the player's recent games, then one game in detail with what went
//! right and wrong, the graph that shows when, their items, and both teams lane by lane.

use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rune::{
    Align, Color, Cursor, El, GridTrack, Key, Latest, LineCap, ScrollSpec, Shape, Tx, Waker, canvas, col, el, row, text,
};

use super::chrome::{TITLEBAR_H, unlock_button};
use super::parts::{Ctx, describe as describe_stat, ringed};
use super::theme::{
    Palette, button, empty_state, heading, icon_button, notice, palette, panel, pressable, quiet_button, segment,
    segments, ty, wpa, wpa_color,
};
use super::{State, Tab, request_meta};
use crate::account::Account;
use crate::api::{Query, fetch_builds};
use crate::assets::{icons, role_icon_el, ui_icon_el};
use crate::coachless::{BuildReport, Role, Stat};
use crate::review::{
    Analysis, EventKind, Game, GameRow, ItemBook, Line, Linked, Note, Outcome, Player, QueueFilter, SlotCheck, Summary,
    Verdict, ago, check_items, clock, describe, load_analysis, load_client_game, load_client_history,
    load_coachless_history, load_linked, percent_of, queue_name, same_riot_id, sample, short, standing, summarize,
    takeaways, usual_cs,
};

const LINK_URL: &str = "https://coachless.gg/review";
const NOTES_SHOWN: usize = 3;
/// Champions listed in the summary.
const MAINS_SHOWN: usize = 3;
const ITEM_SLOTS: usize = 7;
const PLOT_H: f32 = 240.0;

type ClientAnswer = Result<Option<(Player, Vec<GameRow>)>, String>;

enum Fetch<T> {
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> Fetch<T> {
    fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(v) => Some(v),
            _ => None,
        }
    }
}

impl<T> From<Result<T, String>> for Fetch<T> {
    fn from(result: Result<T, String>) -> Self {
        result.map_or_else(Self::Failed, Self::Ready)
    }
}

/// Where the list of games comes from.
#[derive(Default)]
enum Source {
    #[default]
    Unknown,
    League(Player),
    /// League isn't open, so games can only come from Coachless.
    Closed,
}

/// Riot accounts linked to the signed-in Coachless account.
#[derive(Default)]
enum Links {
    #[default]
    Unknown,
    Loading,
    Ready(Vec<Linked>),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Graph {
    Odds,
    Mine,
    Gold,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Plays {
    Key,
    Mine,
    All,
}

struct Open {
    row: GameRow,
    /// Riot ID of whoever played it. Another account can sign in while it is open.
    owner: String,
    /// `None` when the game comes from Coachless, whose analysis includes it.
    game: Option<Fetch<Game>>,
    /// `None` until there is a linked account to ask with.
    analysis: Option<Fetch<Analysis>>,
    build: Option<(Role, Fetch<BuildReport>)>,
    graph: Option<Graph>,
    plays: Option<Plays>,
    /// Moments on the graph, in game milliseconds: under the pointer, and chosen.
    hover: Option<i64>,
    pinned: Option<i64>,
}

impl Open {
    fn new(row: GameRow, owner: String) -> Self {
        Self {
            game: row.client_id.map(|_| Fetch::Loading),
            row,
            owner,
            analysis: None,
            build: None,
            graph: None,
            plays: None,
            hover: None,
            pinned: None,
        }
    }

    fn analysis(&self) -> Option<&Analysis> {
        self.analysis.as_ref()?.ready()
    }

    /// League's record names the players, so it wins over the analysis.
    fn game(&self) -> Option<&Game> {
        self.game.as_ref().and_then(Fetch::ready).or(self.analysis().map(|a| &a.game))
    }

    /// The record with the gold and event timeline, which League drops for old games.
    fn timeline(&self) -> Option<&Game> {
        self.analysis().map(|a| &a.game).or(self.game())
    }

    fn role(&self) -> Option<Role> {
        self.game().and_then(|g| g.me().role).or(self.row.me.role)
    }

    fn graph(&self) -> Graph {
        match (self.analysis(), self.graph) {
            (Some(_), chosen) => chosen.unwrap_or(Graph::Odds),
            (None, _) => Graph::Gold,
        }
    }

    fn plays(&self) -> Plays {
        let has_key = self.analysis().is_some_and(|a| !a.key.is_empty());
        match self.plays {
            Some(Plays::Key) | None => if has_key { Plays::Key } else { Plays::Mine },
            Some(chosen) => chosen,
        }
    }
}

#[derive(Default)]
pub struct Review {
    source: Source,
    links: Links,
    /// The sign-in `links` belongs to.
    links_for: Option<String>,
    /// Index into the linked accounts, used while League isn't open.
    chosen: usize,
    games: Option<Result<Vec<GameRow>, String>>,
    queue: QueueFilter,
    open: Option<Open>,
    items: Option<Arc<ItemBook>>,
    /// Ask Coachless to collect new games before the next list.
    update: bool,
    client_worker: Latest<ClientAnswer>,
    link_worker: Latest<Result<Vec<Linked>, String>>,
    coachless_worker: Latest<Result<Vec<GameRow>, String>>,
    game_worker: Latest<Result<Game, String>>,
    analysis_worker: Latest<Result<Analysis, String>>,
    build_worker: Latest<Result<(BuildReport, Arc<ItemBook>), String>>,
}

impl Review {
    pub fn attach_waker(&mut self, waker: &Waker) {
        self.client_worker.set_waker(waker.clone());
        self.link_worker.set_waker(waker.clone());
        self.coachless_worker.set_waker(waker.clone());
        self.game_worker.set_waker(waker.clone());
        self.analysis_worker.set_waker(waker.clone());
        self.build_worker.set_waker(waker.clone());
    }

    /// The linked account whose games are on screen.
    fn linked(&self) -> Option<&Linked> {
        let Links::Ready(linked) = &self.links else {
            return None;
        };
        match &self.source {
            Source::League(player) => linked.iter().find(|l| l.is(player)),
            Source::Closed => linked.get(self.chosen),
            Source::Unknown => None,
        }
    }

    /// Riot ID of the player whose games are listed.
    fn listed(&self) -> Option<&str> {
        match &self.source {
            Source::League(player) => Some(&player.riot_id),
            _ => self.linked().map(|l| l.riot_id.as_str()),
        }
    }

    /// The linked account that played the open game, which is the only one that can ask about it.
    fn owner_link(&self) -> Option<&Linked> {
        let (Some(open), Links::Ready(linked)) = (&self.open, &self.links) else {
            return None;
        };
        linked.iter().find(|l| same_riot_id(&l.riot_id, &open.owner))
    }

    fn rows(&self) -> &[GameRow] {
        match &self.games {
            Some(Ok(rows)) => rows,
            _ => &[],
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------------------------

/// Called when the screen is shown. Loads what is missing.
pub fn open(s: &mut State) {
    if s.is_scene || s.dd.is_none() {
        return;
    }
    sync_account(s);
    // Reading the client is quick and local, so every visit picks up games finished since.
    if !s.review.client_worker.is_pending() {
        s.review.client_worker.request((), |()| load_client_history());
    }
    request_build(s);
}

/// Rank, patch or account changed: drop what depended on them. Reload only if on screen.
pub fn filters_changed(s: &mut State) {
    s.review.build_worker.cancel();
    if let Some(open) = &mut s.review.open {
        open.build = None;
    }
    // `refresh` calls `open` next when this screen is showing, which loads the rest.
}

/// Drops everything that belonged to another Coachless sign-in and looks up the linked accounts.
fn sync_account(s: &mut State) {
    let r = &mut s.review;
    if s.account.email() == r.links_for.as_deref() && !matches!(r.links, Links::Unknown) {
        return;
    }
    r.coachless_worker.cancel();
    if matches!(r.source, Source::Closed) {
        r.games = None;
    }
    if s.account.email() != r.links_for.as_deref() {
        r.links_for = s.account.email().map(str::to_string);
        r.chosen = 0;
        r.analysis_worker.cancel();
        if r.open.as_ref().is_some_and(|o| o.row.client_id.is_none()) {
            r.open = None;
        }
        if let Some(open) = &mut r.open {
            open.analysis = None;
        }
    }
    if r.links_for.is_some() {
        r.links = Links::Loading;
        r.link_worker.request(s.account.clone(), |auth| load_linked(&auth));
    } else {
        r.link_worker.cancel();
        r.links = Links::Ready(Vec::new());
    }
}

fn reload(s: &mut State) {
    if s.is_scene {
        return;
    }
    s.review.links = Links::Unknown;
    s.review.update = true;
    open(s);
}

/// Starts whatever was waiting to know the linked account.
fn advance(s: &mut State) {
    let r = &mut s.review;
    if matches!(r.source, Source::Closed)
        && r.games.is_none()
        && !r.coachless_worker.is_busy()
        && let Some(linked) = r.linked().cloned()
    {
        let input = (linked, s.account.clone(), std::mem::take(&mut r.update));
        r.coachless_worker.request(input, |(linked, auth, update)| load_coachless_history(&linked, &auth, update));
    }
    if r.open.as_ref().is_some_and(|o| o.analysis.is_none()) {
        request_analysis(s, false);
    }
}

fn choose_account(s: &mut State, index: usize) {
    if s.is_scene || s.review.chosen == index {
        return;
    }
    s.review.chosen = index;
    s.review.games = None;
    s.review.coachless_worker.cancel();
    advance(s);
}

fn open_game(s: &mut State, id: &str) {
    let Some(row) = s.review.rows().iter().find(|r| r.id == id).cloned() else {
        return;
    };
    if s.is_scene {
        return;
    }
    let owner = s.review.listed().unwrap_or_default().to_string();
    s.review.open = Some(Open::new(row, owner));
    s.review.analysis_worker.cancel();
    request_game(s);
    advance(s);
    request_build(s);
}

/// Lists the games of whoever is signed in to League, closing a game that isn't theirs.
fn show_client_games(s: &mut State, player: Player, rows: Vec<GameRow>) {
    if s.review.open.as_ref().is_some_and(|o| !same_riot_id(&o.owner, &player.riot_id)) {
        close_game(s);
    }
    let r = &mut s.review;
    r.coachless_worker.cancel();
    r.update = false;
    r.source = Source::League(player);
    r.games = Some(Ok(rows));
}

fn close_game(s: &mut State) {
    let r = &mut s.review;
    r.open = None;
    r.game_worker.cancel();
    r.analysis_worker.cancel();
    r.build_worker.cancel();
}

fn request_game(s: &mut State) {
    let r = &mut s.review;
    let (Some(open), Source::League(player)) = (&mut r.open, &r.source) else {
        return;
    };
    let Some(client_id) = open.row.client_id.filter(|_| !s.is_scene) else {
        return;
    };
    open.game = Some(Fetch::Loading);
    r.game_worker.request((player.clone(), open.row.clone()), move |(player, row)| {
        load_client_game(&player, &row, client_id)
    });
}

fn request_analysis(s: &mut State, update: bool) {
    let r = &mut s.review;
    let Some(linked) = r.owner_link().cloned().filter(|_| !s.is_scene) else {
        return;
    };
    if let Some(open) = &mut r.open {
        open.analysis = Some(Fetch::Loading);
        let input = (linked, open.row.id.clone(), s.account.clone());
        r.analysis_worker.request(input, move |(linked, id, auth)| load_analysis(&linked, &id, &auth, update));
    }
}

/// Loads the recommended build for the open game's champion and role, unless it already has.
fn request_build(s: &mut State) {
    let r = &mut s.review;
    let (Some(dd), Some(open)) = (s.dd.clone().filter(|_| !s.is_scene), &mut r.open) else {
        return;
    };
    let Some(role) = open.role() else { return };
    if open.build.as_ref().is_some_and(|(loaded, _)| *loaded == role) {
        return;
    }
    open.build = Some((role, Fetch::Loading));
    let query = Query {
        champion: dd.champ_name(open.row.me.champion),
        role,
        rank: s.rank,
        scope: s.scope,
        vs: String::new(),
    };
    r.build_worker.request((dd, query, s.account.clone(), r.items.clone()), |(dd, query, auth, items)| {
        let items = match items {
            Some(items) => items,
            None => Arc::new(ItemBook::load(&dd.ddragon_version)?),
        };
        Ok((fetch_builds(&dd, &query, &auth)?, items))
    });
}

/// Takes finished background work. True when something changed on screen.
pub fn poll(s: &mut State, _now: f64, _tx: &mut Tx) -> bool {
    let mut changed = false;
    let account_changed = s.account.email() != s.review.links_for.as_deref();
    if s.tab == Tab::Review && !s.is_scene && s.dd.is_some() && account_changed {
        sync_account(s);
        changed = true;
    }
    if let Some(answer) = s.review.client_worker.take() {
        changed = true;
        match answer {
            Ok(Some((player, rows))) => show_client_games(s, player, rows),
            Ok(None) => {
                if !matches!(s.review.source, Source::Closed) {
                    s.review.source = Source::Closed;
                    s.review.games = None;
                }
            }
            Err(e) => s.review.games = Some(Err(e)),
        }
        advance(s);
    }
    if let Some(answer) = s.review.link_worker.take() {
        changed = true;
        s.review.links = match answer {
            Ok(linked) => Links::Ready(linked),
            Err(e) => Links::Failed(e),
        };
        advance(s);
    }
    if let Some(answer) = s.review.coachless_worker.take() {
        changed = true;
        s.review.games = Some(answer);
    }
    if let Some(answer) = s.review.game_worker.take() {
        changed = true;
        if let Some(open) = &mut s.review.open {
            open.game = Some(answer.into());
        }
        // The full game settles the role, which the list can only guess.
        request_build(s);
    }
    if let Some(answer) = s.review.analysis_worker.take() {
        changed = true;
        if let Some(open) = &mut s.review.open {
            open.analysis = Some(answer.into());
        }
        request_build(s);
    }
    if let Some(answer) = s.review.build_worker.take() {
        changed = true;
        let answer = answer.map(|(report, items)| {
            s.review.items = Some(items);
            report
        });
        if let Some((_, build)) = s.review.open.as_mut().and_then(|o| o.build.as_mut()) {
            *build = answer.into();
        }
    }
    changed
}

// ---------------------------------------------------------------------------------------------
// History
// ---------------------------------------------------------------------------------------------

pub fn view(c: &Ctx) -> El {
    match &c.s.review.open {
        Some(open) => match_view(c, open),
        None => history(c),
    }
}

/// A champion's name and artwork key.
fn champion(s: &State, id: i64) -> (String, String) {
    s.dd.as_ref().map(|d| (d.champ_name(id), d.champ_key(id))).unwrap_or_default()
}

fn now_ms(s: &State) -> i64 {
    if s.is_scene {
        return sample::NOW;
    }
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn retry(p: &Palette) -> El {
    button("retry", Some(&icons::REFRESH), "Try again", p, |s: &mut State| {
        if s.dd.is_some() { reload(s) } else { request_meta(s) }
    })
}

fn history(c: &Ctx) -> El {
    let (s, p, r) = (c.s, &c.p, &c.s.review);
    let who = r.listed();
    let has_games = !r.rows().is_empty();
    let title = col()
        .gap(4.0)
        .shrink()
        .child(text("Your games").font(ty::TITLE).color(p.text))
        .children(who.map(|w| text(w).font(ty::BODY).color(p.muted).truncate()));
    let filter = segments(QueueFilter::OPTIONS.map(|q| {
        segment("queue", &format!("queue-{}", q.label()), None, Some(q.label()), r.queue == q, p, move |s: &mut State| {
            s.review.queue = q;
        })
    }));
    let controls = row()
        .items_center()
        .gap(8.0)
        .children(has_games.then_some(filter))
        .children(has_games.then(|| icon_button("refresh", &icons::REFRESH, "Check for new games", p, reload)));
    let header = row().w_full().items_end().justify_between().gap(16.0).child(title).child(controls);
    let body = col()
        .w_full()
        .pt(TITLEBAR_H + 26.0)
        .pb(48.0)
        .gap(20.0)
        .child(header)
        .children(account_picker(c));

    let waiting = matches!(r.source, Source::Unknown) || matches!(r.links, Links::Loading) || r.linked().is_some();
    let content = match &r.games {
        _ if s.dd.is_none() && s.build_error.is_some() => {
            let why = s.build_error.as_deref().unwrap_or_default();
            empty_state("Couldn't load your games", why, Some(retry(p)), p)
        }
        Some(Err(e)) => empty_state("Couldn't load your games", e, Some(retry(p)), p),
        Some(Ok(rows)) if rows.is_empty() => {
            empty_state("No games yet", "Finish a game and it shows up here.", Some(retry(p)), p)
        }
        Some(Ok(rows)) => {
            let shown: Vec<&GameRow> = rows.iter().filter(|g| r.queue.matches(g.queue)).collect();
            if shown.is_empty() {
                empty_state("No games in this queue", "None of your recent games were played in it.", None, p)
            } else {
                col()
                    .w_full()
                    .gap(20.0)
                    .children(summarize(rows, r.queue).map(|sum| summary(c, &sum)))
                    .children(link_notice(c, r.linked().is_some()))
                    .child(table(c, &shown))
            }
        }
        None if waiting => empty_state("Loading your games", "The first time can take several seconds.", None, p),
        None => offline(c),
    };
    c.page(body.child(content))
}

/// Which linked account to show, when there is a choice and League doesn't decide it.
fn account_picker(c: &Ctx) -> Option<El> {
    let r = &c.s.review;
    let (Source::Closed, Links::Ready(linked)) = (&r.source, &r.links) else {
        return None;
    };
    (linked.len() > 1).then(|| {
        row().w_full().child(segments(linked.iter().enumerate().map(|(i, l)| {
            segment("linked", &format!("linked-{i}"), None, Some(&l.riot_id), r.chosen == i, &c.p, move |s: &mut State| {
                choose_account(s, i);
            })
        })))
    })
}

fn link_button(p: &Palette) -> El {
    button("link-account", None, "Link account", p, |s: &mut State, tx: &mut Tx| {
        if tx.open_url(LINK_URL).is_err() {
            s.say("Couldn't open your browser.", false);
        }
    })
}

fn offline(c: &Ctx) -> El {
    let (p, r) = (&c.p, &c.s.review);
    let again = retry(p);
    let (body, action) = if c.s.account.email().is_none() {
        (
            "Start the League client and your recent games appear here. Signing in to Coachless adds your chance to win through each game, and the plays that moved it.",
            unlock_button(c, "review-sign-in"),
        )
    } else if let Links::Failed(e) = &r.links {
        return empty_state("Couldn't load your games", e, Some(again), p);
    } else if c.s.account.has_pro() {
        (
            "Start the League client, or link your Riot account on coachless.gg to review games without it.",
            link_button(p),
        )
    } else {
        (
            "Start the League client and your recent games appear here. With Coachless Pro you can link your Riot account and review games without it.",
            unlock_button(c, "review-plans"),
        )
    };
    empty_state("League isn't open", body, Some(row().gap(8.0).child(again).child(action)), p)
}

/// Why win probability is missing, and how to get it. `linked` is whether the Riot account in
/// question is linked.
fn link_notice(c: &Ctx, linked: bool) -> Option<El> {
    let (p, r) = (&c.p, &c.s.review);
    if c.s.account.email().is_none() {
        let message = "Sign in to Coachless to see your chance to win through each game, and the plays that moved it.";
        return Some(notice(message, Some(unlock_button(c, "review-sign-in")), p));
    }
    match &r.links {
        Links::Failed(e) => Some(notice(e, Some(retry(p)), p)),
        Links::Ready(_) if !linked => Some(if c.s.account.has_pro() {
            let message = "Link this Riot account on coachless.gg to see your chance to win through each game.";
            notice(message, Some(link_button(p)), p)
        } else {
            let message = "Win probability needs a linked Riot account, which comes with Coachless Pro.";
            notice(message, Some(unlock_button(c, "review-plans")), p)
        }),
        _ => None,
    }
}

fn summary(c: &Ctx, sum: &Summary) -> El {
    let p = &c.p;
    let (n, wins) = (sum.form.len(), sum.wins());
    // Oldest first, so the newest game sits at the right like the end of a line of text.
    let form = row()
        .gap(3.0)
        .label("Results, oldest first")
        .children(sum.form.iter().rev().map(|won| {
            el().size(6.0, 18.0).radius(2.0).fill(if *won { p.good } else { p.bad.alpha(0.55) })
        }));
    let record = col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(
            row()
                .items_baseline()
                .gap(10.0)
                .child(text(format!("{}%", percent_of(wins as i64, n as i64))).font(ty::FIGURE).color(p.text))
                .child(text(format!("{wins} won, {} lost", n - wins)).font(ty::LABEL).color(p.muted)),
        )
        .child(form)
        .child(
            text(if n == 1 { "Your last game".into() } else { format!("Your last {n} games") })
                .font(ty::LABEL)
                .color(p.faint),
        );
    let averages = sum.averages.map(|a| {
        // Every other queue is a single kind of game, so only the mixed list needs to say.
        let scope = (c.s.review.queue == QueueFilter::All).then(|| {
            let scope = format!("Summoner's Rift only, {}", played(a.games));
            text(&scope).font(ty::LABEL).color(p.faint).truncate().help_when_truncated(&scope)
        });
        let rows = [
            ("Kills and assists per death", a.kda),
            ("Deaths per game", a.deaths),
            ("CS per minute", a.cs_per_minute),
        ]
        .map(|(label, value)| {
            row()
                .w_full()
                .h(34.0)
                .gap(12.0)
                .items_center()
                .justify_between()
                .child(text(label).font(ty::LABEL).color(p.muted).truncate().shrink())
                .child(text(format!("{value:.1}")).font(ty::NUM).color(p.text))
        });
        col().w_full().min_w(0.0).gap(2.0).children(rows).children(scope)
    });
    let mains = col().w_full().min_w(0.0).gap(2.0).children(sum.champions.iter().take(MAINS_SHOWN).map(|m| {
        let (name, key) = champion(c.s, m.champion);
        row()
            .w_full()
            .h(34.0)
            .gap(10.0)
            .items_center()
            .child(c.portrait(&key, &name, 26.0))
            .child(text(&name).font(ty::LABEL_STRONG).color(p.text).truncate().grow(1.0).shrink())
            .child(text(played(m.games)).font(ty::NUM_SMALL).color(p.faint))
            .child(
                row()
                    .w(40.0)
                    .justify_end()
                    .child(
                        text(format!("{}%", percent_of(m.wins as i64, m.games as i64))).font(ty::NUM).color(p.text),
                    ),
            )
    }));
    panel(p).child(
        el().w_full()
            .equal_columns(if averages.is_some() { 3 } else { 2 })
            .gap(if c.compact() { 32.0 } else { 56.0 })
            .items_center()
            .child(record)
            .children(averages)
            .child(mains),
    )
}

fn played(n: usize) -> String {
    if n == 1 { "1 game".into() } else { format!("{n} games") }
}

const GAP: f32 = 14.0;
const OUTCOME_W: f32 = 58.0;
const SCORE_W: f32 = 92.0;
const CS_W: f32 = 64.0;
const ITEM: f32 = 24.0;
const ITEMS_W: f32 = ITEM * ITEM_SLOTS as f32 + 3.0 * (ITEM_SLOTS - 1) as f32;
const QUEUE_W: f32 = 98.0;
const AGO_W: f32 = 92.0;

fn table(c: &Ctx, rows: &[&GameRow]) -> El {
    let p = &c.p;
    let now = now_ms(c.s);
    let right = |w: f32, label: &str| {
        row().w(w).justify_end().child(text(label).font(ty::LABEL).color(p.muted))
    };
    let left = |w: f32, label: &str| el().w(w).child(text(label).font(ty::LABEL).color(p.muted));
    let head = row()
        .w_full()
        .h(30.0)
        .px(12.0)
        .gap(GAP)
        .items_center()
        .child(el().grow(1.0).child(text("Champion").font(ty::LABEL).color(p.muted)))
        .child(left(OUTCOME_W, "Result"))
        .child(right(SCORE_W, "K / D / A"))
        .child(right(CS_W, "CS / min"))
        .child(left(ITEMS_W, "Items"))
        .child(left(QUEUE_W, "Queue"))
        .child(right(AGO_W, "Played"));
    col().w_full().child(head).children(rows.iter().map(|g| game_row(c, g, now)))
}

fn game_row(c: &Ctx, g: &GameRow, now: i64) -> El {
    let p = &c.p;
    let (name, key) = champion(c.s, g.me.champion);
    let (outcome, color) = outcome_word(g.outcome, p);
    let played = ago(g.ended, now);
    let id = g.id.clone();
    let mut under = row().gap(5.0).items_center();
    if let Some(role) = g.me.role {
        under = under
            .child(role_icon_el(role, 12.0, p.faint))
            .child(text(role.label()).font(ty::SMALL).color(p.muted));
    }
    if let Some(opponent) = g.opponent {
        let vs = format!("against {}", champion(c.s, opponent).0);
        under = under.child(text(vs).font(ty::SMALL).color(p.faint).truncate().shrink());
    }
    pressable(
        row().key(format!("game-{}", g.id)).w_full().h(56.0).px(12.0).gap(GAP).items_center().radius(12.0),
        p,
        move |s: &mut State, tx: &mut Tx| {
            open_game(s, &id);
            tx.scroll_to_y("stage-Review", 0.0);
        },
    )
    .press_scale(1.0)
    .label(format!(
        "{name}, {outcome}, {} kills, {} deaths, {} assists, {played}",
        g.me.kills, g.me.deaths, g.me.assists
    ))
    .child(
        row()
            .grow(1.0)
            .shrink()
            .gap(12.0)
            .items_center()
            .child(c.portrait(&key, &name, 38.0))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .gap(2.0)
                    .child(text(&name).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(&name))
                    .child(under),
            ),
    )
    .child(el().w(OUTCOME_W).child(text(outcome).font(ty::LABEL_STRONG).color(color)))
    .child(number(SCORE_W, score(&g.me), p.text))
    .child(number(CS_W, format!("{:.1}", g.cs_per_minute()), p.text))
    .child(item_strip(c, &g.me.items, ITEM))
    .child(el().w(QUEUE_W).child(text(queue_name(g.queue)).font(ty::LABEL).color(p.muted).truncate()))
    .child(number(AGO_W, played, p.faint))
}

fn outcome_word(outcome: Outcome, p: &Palette) -> (&'static str, Color) {
    match outcome {
        Outcome::Win => ("Win", p.good),
        Outcome::Loss => ("Loss", p.bad),
        Outcome::Remake => ("Remake", p.faint),
    }
}

fn score(l: &Line) -> String {
    format!("{} / {} / {}", l.kills, l.deaths, l.assists)
}

fn number(w: f32, value: String, color: Color) -> El {
    row().w(w).shrink_by(0.0).justify_end().child(text(value).font(ty::NUM_SMALL).color(color))
}

/// Seven slots, with quiet placeholders so rows line up.
fn item_strip(c: &Ctx, items: &[i64], size: f32) -> El {
    row().gap(3.0).shrink_by(0.0).children((0..ITEM_SLOTS).map(|i| match items.get(i) {
        Some(&id) => {
            let name = c.s.dd.as_ref().map(|d| d.item_name(id)).unwrap_or_default();
            c.item(id, &name, size).help(name)
        }
        None => el().size(size, size).radius(size * 0.24).fill(Color::srgba(0xFFFFFF08)),
    }))
}

// ---------------------------------------------------------------------------------------------
// One game
// ---------------------------------------------------------------------------------------------

fn match_view(c: &Ctx, o: &Open) -> El {
    let (_, key) = champion(c.s, o.row.me.champion);
    let tint = c.s.assets.champion_centered_splash(&key).and_then(|_| c.s.assets.tint(&key));
    let c = &Ctx { s: c.s, p: palette(tint), w: c.w, h: c.h };
    let p = &c.p;
    let mut body = col().w_full().pt(18.0).gap(16.0);
    let Some(game) = o.game() else {
        // Either source can bring the game, so it has only failed once neither is still trying.
        // The League client's reason comes first.
        let trying = o.game.as_ref().is_some_and(is_loading) || o.analysis.as_ref().is_some_and(is_loading);
        let reasons = [o.game.as_ref().and_then(why), o.analysis.as_ref().and_then(why)];
        let failed = reasons.into_iter().flatten().next().filter(|_| !trying);
        let state = match failed {
            Some(e) => empty_state("Couldn't load this game", e, Some(retry_game(p)), p),
            None => empty_state("Loading this game", "Fetching both teams and the timeline.", None, p),
        };
        return col().w_full().pb(48.0).child(hero(c, o, &key)).child(c.page(body.child(state)));
    };
    let bought = [o.game.as_ref().and_then(Fetch::ready), o.analysis().map(|a| &a.game)]
        .into_iter()
        .flatten()
        .find(|g| g.knows_purchases());
    let report = o.build.as_ref().and_then(|(_, b)| b.ready());
    let checks = match (&c.s.dd, &c.s.review.items, bought, report) {
        (Some(dd), Some(items), Some(bought), Some(report)) => check_items(dd, items, bought, report),
        _ => Vec::new(),
    };
    if let Some(dd) = c.s.dd.as_ref().filter(|_| o.row.outcome != Outcome::Remake) {
        // Only the player's own games say what is usual for them.
        let own = c.s.review.listed().is_some_and(|who| same_riot_id(who, &o.owner));
        let usual = o.role().filter(|_| own).and_then(|role| usual_cs(c.s.review.rows(), &o.row, role));
        let key = o.analysis().map_or(&[][..], |a| a.key.as_slice());
        // Key moments and gold both come from the record with a timeline.
        let source = o.timeline().unwrap_or(game);
        body = body.child(verdict(c, &takeaways(dd, &o.row, source, key, usual, &checks)).key("verdict"));
    }
    if let Some(timeline) = o.timeline().filter(|g| g.frames.len() > 1 && g.has_two_sides()) {
        body = body.child(
            el().key("story")
                .w_full()
                .grid_columns(&[flexible(), GridTrack::fixed(if c.compact() { 320.0 } else { 380.0 })])
                .gap(16.0)
                .child(graph_panel(c, o, timeline))
                .child(plays_panel(c, o, timeline)),
        );
    } else if game.has_two_sides() && !o.analysis.as_ref().is_some_and(is_loading) {
        body = body.child(notice("League kept no timeline for this game, so there is no gold graph.", None, p));
    }
    body = body
        .children(analysis_notice(c, o).map(|n| n.key("analysis-notice")))
        .children(items_panel(c, o, bought.is_some(), &checks).map(|e| e.key("items")))
        .children(game.has_two_sides().then(|| teams_panel(c, o, game).key("teams")));
    col().w_full().pb(48.0).child(hero(c, o, &key)).child(c.page(body))
}

fn flexible() -> GridTrack {
    GridTrack::minmax(GridTrack::fixed(0.0), GridTrack::fr(1.0))
}

fn why<T>(f: &Fetch<T>) -> Option<&str> {
    match f {
        Fetch::Failed(e) => Some(e),
        _ => None,
    }
}

fn retry_game(p: &Palette) -> El {
    button("retry-game", Some(&icons::REFRESH), "Try again", p, |s: &mut State| {
        request_game(s);
        request_analysis(s, true);
    })
}

fn hero(c: &Ctx, o: &Open, key: &str) -> El {
    let p = &c.p;
    let h = if c.h < 760.0 { 200.0 } else { 232.0 };
    let (r, me) = (&o.row, o.game().map_or(&o.row.me, Game::me));
    let (word, color) = match r.outcome {
        Outcome::Win => ("Victory", p.good),
        Outcome::Loss => ("Defeat", p.bad),
        Outcome::Remake => ("Remake", p.text),
    };
    let name = champion(c.s, me.champion).0;
    let opponent = o.game().and_then(Game::opponent).map(|l| l.champion).or(r.opponent);
    let mut played = o.role().map_or_else(|| name.clone(), |role| format!("{name} {}", role.label().to_lowercase()));
    if let Some(id) = opponent {
        played = format!("{played} against {}", champion(c.s, id).0);
    }
    let when = format!(
        "{}, {} long, {}",
        queue_name(r.queue),
        clock(r.secs * 1000),
        ago(r.ended, now_ms(c.s)).to_lowercase()
    );
    let back = quiet_button(
        "back",
        Some(ui_icon_el(&icons::CHEVRON_DOWN, 13.0, p.muted).rotate(std::f32::consts::FRAC_PI_2)),
        "All games",
        p,
        |s: &mut State, tx: &mut Tx| {
            close_game(s);
            tx.scroll_to_y("stage-Review", 0.0);
        },
    )
    .offset(-8.0, 0.0);
    let left = col()
        .shrink()
        .gap(6.0)
        .child(row().child(back))
        .child(text(word).font(ty::HERO_SMALL).color(color))
        .child(text(played).font(ty::HEADING).color(p.text).truncate())
        .child(text(when).font(ty::LABEL).color(p.muted).truncate());
    let right = col()
        .shrink_by(0.0)
        .items_end()
        .gap(5.0)
        .child(text(score(me)).font(ty::FIGURE).color(p.text))
        .child(
            text(format!("{:.1} kills and assists per death", me.kda()))
                .font(ty::LABEL)
                .color(p.text.alpha(0.82)),
        )
        .child(
            text(format!("{} CS, {:.1} per minute", r.me.cs, r.cs_per_minute()))
                .font(ty::LABEL)
                .color(p.muted),
        );
    let content = row()
        .w_full()
        .h_full()
        .pt(TITLEBAR_H)
        .pb(8.0)
        .items_end()
        .justify_between()
        .gap(24.0)
        .child(left)
        .child(right);
    el().key("review-hero")
        .w_full()
        .h(h)
        .child(c.splash(key, h + 130.0, 0.85))
        .child(c.page(content).h_full())
}

/// The answer to "what happened", before any graph.
fn verdict(c: &Ctx, notes: &[Note]) -> El {
    let p = &c.p;
    let side = |good: bool, title: &str, color: Color, nothing: &str| {
        let mut list = notes.iter().filter(|n| n.good == good).take(NOTES_SHOWN).peekable();
        let head = row()
            .px(8.0)
            .items_center()
            .gap(9.0)
            .child(el().size(8.0, 8.0).radius(4.0).fill(color))
            .child(heading(title, p));
        let body = if list.peek().is_none() {
            col().px(8.0).child(text(nothing).font(ty::BODY).color(p.muted))
        } else {
            col().w_full().gap(4.0).children(list.enumerate().map(|(i, n)| note_row(n, i, p)))
        };
        panel(p).min_w(0.0).px(12.0).gap(8.0).child(head).child(body)
    };
    el().w_full()
        .equal_columns(2)
        .gap(16.0)
        .items_stretch()
        .child(side(true, "Went right", p.good, "Nothing stood out in your favour."))
        .child(side(false, "Went wrong", p.bad, "No big mistakes stood out."))
}

fn note_row(n: &Note, i: usize, p: &Palette) -> El {
    let body = col()
        .key(format!("note-{}-{i}", n.good))
        .w_full()
        .min_w(0.0)
        .px(8.0)
        .py(6.0)
        .gap(2.0)
        .radius(10.0)
        .child(text(&n.title).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(&n.title))
        .child(text(&n.detail).font(ty::LABEL).color(p.muted).wrap());
    let Some(at) = n.at else { return body };
    pressable(body, p, move |s: &mut State| pin(s, at))
        .press_scale(1.0)
        .help(format!("Show {} on the graph", clock(at)))
}

fn pin(s: &mut State, ms: i64) {
    if let Some(open) = &mut s.review.open {
        open.pinned = (open.pinned != Some(ms)).then_some(ms);
    }
}

fn analysis_notice(c: &Ctx, o: &Open) -> Option<El> {
    let p = &c.p;
    match &o.analysis {
        Some(Fetch::Ready(_)) => None,
        Some(Fetch::Loading) => Some(notice("Coachless is working out your chance to win through this game.", None, p)),
        Some(Fetch::Failed(e)) => {
            let again = button("retry-analysis", Some(&icons::REFRESH), "Check again", p, |s: &mut State| {
                request_analysis(s, true);
            });
            Some(notice(e, Some(again), p))
        }
        None => link_notice(c, c.s.review.owner_link().is_some()),
    }
}

// ---------------------------------------------------------------------------------------------
// Graph
// ---------------------------------------------------------------------------------------------

struct Curve {
    /// Game time, and height from -1 (all the enemy's) to 1 (all the player's).
    points: Vec<(i64, f64)>,
    /// The value `1` stands for.
    top: f64,
}

impl Curve {
    fn new(o: &Open, game: &Game, graph: Graph) -> Self {
        let odds = o.analysis().map_or(&[][..], |a| a.odds.as_slice());
        match graph {
            Graph::Odds => Self { points: odds.iter().map(|p| (p.ms, p.win * 2.0 - 1.0)).collect(), top: 1.0 },
            Graph::Mine => {
                // A quiet game shouldn't look dramatic, so the scale never gets finer than this.
                let top = odds.iter().map(|p| p.mine.abs()).fold(0.2, f64::max);
                Self { points: odds.iter().map(|p| (p.ms, p.mine / top)).collect(), top }
            }
            Graph::Gold => {
                let leads: Vec<(i64, i64)> = game.frames.iter().map(|f| (f.ms, game.gold_lead(f))).collect();
                let most = leads.iter().map(|l| l.1.abs()).max().unwrap_or(0).max(2000);
                let top = ((most + 999) / 1000 * 1000) as f64;
                Self { points: leads.into_iter().map(|(ms, lead)| (ms, lead as f64 / top)).collect(), top }
            }
        }
    }

    fn end(&self) -> i64 {
        self.points.last().map_or(1, |p| p.0.max(1))
    }

    fn nearest(&self, ms: i64) -> Option<usize> {
        (0..self.points.len()).min_by_key(|&i| (self.points[i].0 - ms).abs())
    }

    /// A point's place in the plot, as fractions across and down.
    fn place(&self, i: usize) -> [f32; 2] {
        let (ms, v) = self.points[i];
        // The line stays clear of the plot's edges.
        [ms as f32 / self.end() as f32, 0.5 - v as f32 * 0.48]
    }

    fn describe(&self, i: usize, graph: Graph) -> String {
        let v = self.points[i].1 * self.top;
        match graph {
            Graph::Odds => format!("{:.0}% to win", (v + 1.0) * 50.0),
            Graph::Mine => format!("{} from your plays", percent(v)),
            Graph::Gold => match v.round() as i64 {
                0 => "Even gold".into(),
                lead => format!("{} gold", standing(lead)),
            },
        }
    }

    fn axis(&self, graph: Graph) -> [String; 3] {
        match graph {
            Graph::Odds => ["100%".into(), "50%".into(), "0%".into()],
            Graph::Mine => [percent(self.top), "0%".into(), percent(-self.top)],
            Graph::Gold => [format!("+{}", short(self.top as i64)), "0".into(), short(-self.top as i64)],
        }
    }
}

/// `"+21%"` or `"−9%"` from a fraction.
fn percent(v: f64) -> String {
    let n = (v * 100.0).round();
    match n {
        0.0 => "0%".into(),
        n if n < 0.0 => format!("\u{2212}{:.0}%", -n),
        n => format!("+{n:.0}%"),
    }
}

/// Splits a line at the middle of the plot, so each side gets its own colour. The flag is true
/// above the middle. Neighbouring pieces share the point where the line crosses.
fn halves(points: &[[f32; 2]]) -> Vec<(bool, Vec<[f32; 2]>)> {
    let above = |p: &[f32; 2]| p[1] <= 0.5;
    let mut out: Vec<(bool, Vec<[f32; 2]>)> = Vec::new();
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if out.is_empty() {
            out.push((above(&a), vec![a]));
        }
        if above(&a) != above(&b) {
            let t = (0.5 - a[1]) / (b[1] - a[1]);
            let cross = [a[0] + (b[0] - a[0]) * t, 0.5];
            if let Some(piece) = out.last_mut() {
                piece.1.push(cross);
            }
            out.push((above(&b), vec![cross]));
        }
        if let Some(piece) = out.last_mut() {
            piece.1.push(b);
        }
    }
    out
}

fn plot(curve: &Curve, o: &Open, selected: Option<i64>, step: i64, p: &Palette) -> Shape {
    // Drawn in this box and stretched to the element. Line widths stay in points.
    const VIEW: [f32; 2] = [1000.0, 100.0];
    let at = |[x, y]: [f32; 2]| [x * VIEW[0], y * VIEW[1]];
    let end = curve.end();
    let x = |ms: i64| ms as f32 / end as f32 * VIEW[0];
    let mut shape = Shape::new();
    let key = o.analysis().map_or(&[][..], |a| a.key.as_slice());
    if let Some(k) = key.iter().find(|k| selected.is_some_and(|ms| (k.start..=k.end).contains(&ms))) {
        let left = x(k.start);
        shape = shape.rect([left, 0.0, (x(k.end) - left).max(1.0), VIEW[1]], Color::srgba(0xFFFFFF0C));
    }
    for tick in (1..).map(|n| n * step).take_while(|ms| *ms < end) {
        shape = shape.line([x(tick), 0.0], [x(tick), VIEW[1]], 1.0, LineCap::Butt, p.line);
    }
    let points: Vec<[f32; 2]> = (0..curve.points.len()).map(|i| curve.place(i)).collect();
    for (good, piece) in halves(&points) {
        let color = if good { p.good } else { p.bad };
        let line: Vec<[f32; 2]> = piece.iter().map(|&q| at(q)).collect();
        let mut area = line.clone();
        area.extend([at([piece[piece.len() - 1][0], 0.5]), at([piece[0][0], 0.5])]);
        area.dedup();
        shape = shape.fill(area, color.alpha(0.16)).stroke(line, 2.0, color);
    }
    let middle = VIEW[1] / 2.0;
    shape = shape.line([0.0, middle], [VIEW[0], middle], 1.0, LineCap::Butt, Color::srgba(0xFFFFFF40));
    // A round-capped line of no length is a dot that keeps its shape when the plot is stretched.
    let dot = |shape: Shape, [x, y]: [f32; 2], size: f32, color: Color| {
        shape.line([x, y], [x + 0.001, y], size, LineCap::Round, color)
    };
    for k in key {
        if let Some(i) = curve.nearest(k.ms) {
            let place = at(curve.place(i));
            shape = dot(shape, place, 12.0, p.panel);
            shape = dot(shape, place, 8.0, if k.delta > 0.0 { p.good } else { p.bad });
        }
    }
    if let Some(i) = selected.and_then(|ms| curve.nearest(ms)) {
        let place = at(curve.place(i));
        shape = shape.line([place[0], 0.0], [place[0], VIEW[1]], 1.0, LineCap::Butt, p.muted);
        shape = dot(shape, place, 12.0, p.panel);
        shape = dot(shape, place, 8.0, p.text);
    }
    shape.view_box(VIEW[0], VIEW[1])
}

/// Moves the chosen moment one step along the graph.
fn step_cursor(s: &mut State, forward: bool) {
    let Some(open) = &mut s.review.open else { return };
    let Some(game) = open.timeline() else { return };
    let curve = Curve::new(open, game, open.graph());
    let Some(last) = curve.points.len().checked_sub(1) else { return };
    let next = match open.pinned.and_then(|ms| curve.nearest(ms)) {
        Some(i) if forward => (i + 1).min(last),
        Some(i) => i.saturating_sub(1),
        None => if forward { 0 } else { last },
    };
    let ms = curve.points[next].0;
    open.pinned = Some(ms);
}

fn graph_panel(c: &Ctx, o: &Open, game: &Game) -> El {
    const AXIS_W: f32 = 46.0;
    const MINUTE: i64 = 60_000;
    let p = &c.p;
    let graph = o.graph();
    let curve = Curve::new(o, game, graph);
    let end = curve.end();
    let step = if end > 40 * MINUTE { 10 * MINUTE } else { 5 * MINUTE };
    let selected = o.hover.or(o.pinned);
    let cursor = selected.and_then(|ms| curve.nearest(ms));

    let title = match graph {
        Graph::Odds => "Your team's chance to win",
        Graph::Mine => "What your plays added",
        Graph::Gold => "Your team's gold lead",
    };
    let modes = o.analysis().map(|_| {
        segments([(Graph::Odds, "Win chance"), (Graph::Mine, "Your plays"), (Graph::Gold, "Gold")].map(|(g, label)| {
            segment("graph", &format!("graph-{label}"), None, Some(label), g == graph, p, move |s: &mut State| {
                if let Some(open) = &mut s.review.open {
                    open.graph = Some(g);
                }
            })
        }))
    });
    let mut readout = row().w_full().h(20.0).gap(12.0).items_center();
    readout = if let Some(i) = cursor {
        let (ms, height) = curve.points[i];
        let event = game.events.iter().find(|e| Some(e.ms) == selected || e.ms == ms);
        let said = event.zip(c.s.dd.as_ref()).map(|(e, dd)| describe(dd, game, e));
        readout
            .child(text(clock(ms)).font(ty::NUM).color(p.muted))
            .child(text(curve.describe(i, graph)).font(ty::NUM).color(if height >= 0.0 { p.good } else { p.bad }))
            .children(said.map(|w| text(w).font(ty::LABEL).color(p.text).truncate().grow(1.0).shrink()))
    } else {
        let hint = match graph {
            Graph::Mine => "Adds up how the plays you were part of moved your team's chance to win.",
            _ => "Point at the graph to see any moment.",
        };
        readout.child(text(hint).font(ty::LABEL).color(p.muted).truncate().shrink())
    };

    let last = curve.points.len().saturating_sub(1);
    let spoken = if curve.points.is_empty() { String::new() } else { curve.describe(last, graph) };
    let surface = el()
        .key("plot")
        .grow(1.0)
        .min_w(0.0)
        .h(PLOT_H)
        .radius(6.0)
        .label(format!("{title}. Ends at {spoken}. Left and right arrows move through the game."))
        .cursor(Cursor::Pointer)
        .focusable(true)
        .focus_ring(2.0, 2.0, p.text)
        .on_pointer_move_local(move |s: &mut State, at, _| {
            if let Some(open) = &mut s.review.open {
                open.hover = Some((f64::from(at.x / at.w.max(1.0)).clamp(0.0, 1.0) * end as f64) as i64);
            }
        })
        .on_hover_change(|s: &mut State, inside, _| {
            if let Some(open) = s.review.open.as_mut().filter(|_| !inside) {
                open.hover = None;
            }
        })
        .on_press(|s: &mut State| {
            if let Some(open) = &mut s.review.open {
                open.pinned = open.hover;
            }
        })
        .on_key(|s: &mut State, event, _| {
            let forward = match event.key {
                Key::Right => true,
                Key::Left => false,
                _ => return false,
            };
            step_cursor(s, forward);
            true
        })
        .child(canvas(plot(&curve, o, selected, step, p)).absolute(0.0, 0.0).w_full().h_full().a11y_hidden());
    let scale = col()
        .w(AXIS_W)
        .h(PLOT_H)
        .items_end()
        .justify_between()
        .children(curve.axis(graph).map(|l| text(l).font(ty::NUM_SMALL).color(p.faint)));
    let mut times = el().grow(1.0).min_w(0.0).h(16.0);
    // A label too close to the end would run past the plot.
    for tick in (1..).map(|n| n * step).take_while(|ms| *ms * 100 < end * 98) {
        times = times.child(
            el().absolute_frac(tick as f32 / end as f32, 0.0)
                .w(44.0)
                .offset(-22.0, 0.0)
                .center()
                .child(text(clock(tick)).font(ty::NUM_SMALL).color(p.faint)),
        );
    }
    panel(p)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .h(36.0)
                .items_center()
                .justify_between()
                .gap(12.0)
                .child(text(title).font(ty::HEADING).color(p.text).truncate().shrink())
                .children(modes),
        )
        .child(readout)
        .child(row().w_full().child(surface).child(scale))
        .child(row().w_full().child(times).child(el().w(AXIS_W)))
}

// ---------------------------------------------------------------------------------------------
// Plays
// ---------------------------------------------------------------------------------------------

struct Play {
    ms: i64,
    title: String,
    /// What happened, under a key moment's title.
    detail: Option<String>,
    swing: Option<f64>,
    /// Whether it helped the player's team. Colours the play when there is no `swing`, which can
    /// disagree: the chance to win also drifts between plays.
    good: bool,
    /// Name and artwork key of whoever did it. `None` for minions.
    champion: Option<(String, String)>,
}

fn plays(c: &Ctx, o: &Open, game: &Game, which: Plays) -> Vec<Play> {
    let Some(dd) = &c.s.dd else { return Vec::new() };
    let actor = |id: usize| game.player(id).map(|l| champion(c.s, l.champion));
    if which == Plays::Key {
        let key = o.analysis().map_or(&[][..], |a| a.key.as_slice());
        return key
            .iter()
            .map(|k| {
                let event = game.events.iter().find(|e| e.ms == k.ms);
                Play {
                    ms: k.ms,
                    title: k.label.into(),
                    detail: event.map(|e| describe(dd, game, e)),
                    swing: Some(k.delta),
                    good: k.delta > 0.0,
                    champion: event.and_then(|e| actor(e.actor)),
                }
            })
            .collect();
    }
    let (me, team) = (game.me().id, game.me().team);
    game.events
        .iter()
        .filter(|e| which == Plays::All || e.involves(me))
        .map(|e| Play {
            ms: e.ms,
            title: describe(dd, game, e),
            detail: None,
            swing: e.swing,
            good: e.team == team,
            champion: actor(e.actor),
        })
        .collect()
}

fn plays_panel(c: &Ctx, o: &Open, game: &Game) -> El {
    const ROW_H: f32 = 48.0;
    let p = c.p;
    let which = o.plays();
    let has_key = o.analysis().is_some_and(|a| !a.key.is_empty());
    let options = [(Plays::Key, "Key"), (Plays::Mine, "Yours"), (Plays::All, "All")];
    let modes = segments(options.into_iter().filter(|(w, _)| has_key || *w != Plays::Key).map(|(w, label)| {
        segment("plays", &format!("plays-{label}"), None, Some(label), w == which, &p, move |s: &mut State| {
            if let Some(open) = &mut s.review.open {
                open.plays = Some(w);
            }
        })
    }));
    let list: Rc<[Play]> = plays(c, o, game, which).into();
    let body = if list.is_empty() {
        el().w_full().h_full().center().child(text("No plays to show.").font(ty::BODY).color(p.muted))
    } else {
        let keys = list.clone();
        col()
            .key(format!("plays-{}", which as u8))
            .w_full()
            .h_full()
            .scroll(ScrollSpec { stick_bottom: false })
            .scroll_edge_fade(20.0)
            .child(col().key("play-rows").w_full().virtual_rows(
                list.len(),
                ROW_H,
                move |_: &State, i| format!("{}-{i}", keys[i].ms).into(),
                move |s: &State, i| play_row(s, &list[i], p, ROW_H),
            ))
    };
    panel(&p)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .h(36.0)
                .items_center()
                .justify_between()
                .child(heading("Plays", &p))
                .child(modes),
        )
        // As tall as the graph beside it.
        .child(el().w_full().h(PLOT_H + 60.0).child(body))
}

/// The colour of a change in the chance to win, matching the sign it is shown with.
fn swing_color(swing: f64, p: &Palette) -> Color {
    match (swing * 100.0).round() {
        n if n > 0.0 => p.good,
        n if n < 0.0 => p.bad,
        _ => p.muted,
    }
}

fn play_row(s: &State, play: &Play, p: Palette, h: f32) -> El {
    let c = Ctx { s, p, w: 0.0, h: 0.0 };
    let ms = play.ms;
    let on = s.review.open.as_ref().is_some_and(|o| o.pinned == Some(ms));
    let face = match &play.champion {
        Some((name, key)) => c.portrait(key, name, 28.0),
        None => el().size(28.0, 28.0).shrink_by(0.0).radius(7.0).fill(p.raised),
    };
    pressable(row().w_full().h(h).px(8.0).gap(10.0).items_center().radius(10.0), &p, move |s: &mut State| pin(s, ms))
        .press_scale(1.0)
        .fill(if on { p.raised } else { Color::TRANSPARENT })
        .checked(on)
        .label(format!("{}, {}", clock(ms), play.title))
        .child(number(38.0, clock(ms), p.faint))
        .child(face)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(1.0)
                .child(text(&play.title).font(ty::LABEL_STRONG).color(p.text).truncate().help_when_truncated(&play.title))
                .children(
                    play.detail
                        .as_ref()
                        .map(|d| text(d).font(ty::SMALL).color(p.muted).truncate().help_when_truncated(d)),
                ),
        )
        .child(match play.swing {
            Some(swing) => number(42.0, percent(swing), swing_color(swing, &p)),
            None => {
                let color = if play.good { p.good } else { p.bad };
                el().size(7.0, 7.0).shrink_by(0.0).radius(3.5).fill(color)
            }
        })
}

// ---------------------------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------------------------

/// `None` for modes without roles, which Coachless has no builds for.
fn items_panel(c: &Ctx, o: &Open, ordered: bool, checks: &[SlotCheck]) -> Option<El> {
    let p = &c.p;
    let (_, build) = o.build.as_ref()?;
    let head = |context: Option<String>| {
        row()
            .w_full()
            .items_baseline()
            .justify_between()
            .gap(16.0)
            .child(heading("Your items", p))
            .children(context.map(|t| text(t).font(ty::LABEL).color(p.muted).truncate().shrink()))
    };
    let message = |m: &str, action: Option<El>| {
        panel(p).gap(12.0).child(head(None)).child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(16.0)
                .child(text(m).font(ty::BODY).color(p.muted).wrap().shrink())
                .children(action),
        )
    };
    let report = match build {
        Fetch::Loading => return Some(message("Loading what Coachless recommends for this champion.", None)),
        Fetch::Failed(e) => {
            let again = button("retry-build", Some(&icons::REFRESH), "Try again", p, |s: &mut State| {
                if let Some(open) = &mut s.review.open {
                    open.build = None;
                }
                request_build(s);
            });
            return Some(message(e, Some(again)));
        }
        Fetch::Ready(report) => report,
    };
    if !ordered {
        // The analysis can still bring the order while it loads.
        let waiting = [o.analysis.as_ref().is_some_and(is_loading), o.game.as_ref().is_some_and(is_loading)];
        return Some(message(
            if waiting.contains(&true) {
                "Loading the order you bought them in."
            } else {
                "League kept no record of the order you bought items in, so they can't be compared slot by slot."
            },
            None,
        ));
    }
    if checks.is_empty() {
        return Some(message("Coachless has too few games on this patch to recommend items here.", None));
    }
    let matched = checks.iter().filter(|k| k.verdict == Verdict::Match).count();
    let bought = checks.iter().filter(|k| k.built.is_some()).count();
    Some(
        panel(p)
            .gap(18.0)
            .child(head(Some(format!("{}, patch {}", report.rank, report.patch))))
            .child(
                text(format!(
                    "{matched} of {bought} match the best choice. Numbers are win probability added by finishing the item there."
                ))
                .font(ty::LABEL)
                .color(p.muted)
                .wrap(),
            )
            .child(
                el().w_full()
                    .equal_columns(checks.len())
                    .items_start()
                    .children(checks.iter().map(|k| slot_column(c, k))),
            ),
    )
}

fn is_loading<T>(f: &Fetch<T>) -> bool {
    matches!(f, Fetch::Loading)
}

fn slot_column(c: &Ctx, k: &SlotCheck) -> El {
    const SIZE: f32 = 46.0;
    let p = &c.p;
    let (word, color) = match k.verdict {
        Verdict::Match => ("Best choice".to_string(), p.good),
        Verdict::Behind(gap) => (format!("{gap:.2} below best"), p.bad),
        Verdict::Unscored => ("Rarely bought".into(), p.muted),
        Verdict::NotBought => ("Not bought".into(), p.faint),
    };
    let ring = if k.verdict == Verdict::Match { p.tint } else { Color::TRANSPARENT };
    let icon = match &k.built {
        Some(s) => c.item(s.id, &s.name, SIZE).help(describe_stat(s)),
        None => el().size(SIZE, SIZE).radius(SIZE * 0.24).fill(Color::srgba(0xFFFFFF08)),
    };
    let name = k.built.as_ref().map_or("", |s| s.name.as_str());
    let alternative = |s: &Stat| {
        row()
            .h(28.0)
            .gap(7.0)
            .items_center()
            .help(describe_stat(s))
            .child(c.item(s.id, &s.name, 24.0))
            .child(
                el().w(38.0)
                    .child(text(wpa(s.wpa)).font(ty::NUM_SMALL).color(wpa_color(s.wpa, p))),
            )
    };
    col()
        .w_full()
        .min_w(0.0)
        .px(4.0)
        .items_center()
        .child(text(k.label).font(ty::LABEL).color(p.muted))
        .child(el().pt(10.0).child(ringed(icon, SIZE, SIZE * 0.24, ring)))
        .child(
            row().w_full().h(38.0).pt(8.0).justify_center().child(
                text(name)
                    .font(ty::SMALL.lh(14.0))
                    .color(p.text)
                    .align(Align::Center)
                    .wrap()
                    .max_lines(2)
                    .shrink(),
            ),
        )
        .child(
            row().h(26.0).items_center().children(k.built.as_ref().map(|s| {
                text(wpa(s.wpa)).font(ty::NUM).color(wpa_color(s.wpa, p))
            })),
        )
        .child(text(word).font(ty::SMALL).color(color).truncate())
        .child(
            col()
                .pt(12.0)
                .items_center()
                .children((!k.others.is_empty()).then(|| text("Others").font(ty::SMALL).color(p.faint)))
                .children(k.others.iter().map(alternative)),
        )
}

// ---------------------------------------------------------------------------------------------
// Teams
// ---------------------------------------------------------------------------------------------

/// Space for both sides' items on the same line as their numbers.
const WIDE: f32 = 1200.0;
const FACE: f32 = 34.0;

fn teams_panel(c: &Ctx, o: &Open, game: &Game) -> El {
    let p = &c.p;
    let wide = c.content_w() >= WIDE;
    let (ours, theirs): (Vec<&Line>, Vec<&Line>) = game.players.iter().partition(|l| game.is_ours(l));
    let has_roles = game.me().role.is_some();
    let lanes: Vec<(Option<Role>, Option<&Line>, Option<&Line>)> = if has_roles {
        Role::ALL_PLAYABLE.iter().map(|&r| (Some(r), with_role(&ours, r), with_role(&theirs, r))).collect()
    } else {
        (0..ours.len().max(theirs.len())).map(|i| (None, ours.get(i).copied(), theirs.get(i).copied())).collect()
    };
    let columns = [flexible(), GridTrack::fixed(76.0), flexible()];
    let events = o.timeline().map_or(&[][..], |g| g.events.as_slice());
    let title = |name: &str, team: &[&Line], mirrored: bool| {
        let align = if mirrored { Align::End } else { Align::Start };
        let totals = totals(team, events);
        col()
            .w_full()
            .min_w(0.0)
            .px(8.0)
            .gap(3.0)
            .child(text(name).font(ty::HEADING).color(p.text).align(align))
            .child(text(&totals).font(ty::LABEL).color(p.muted).align(align).truncate().help_when_truncated(&totals))
    };
    let lead = |l: &Line, r: &Line| {
        let gold = l.gold - r.gold;
        let words = if gold > 0 { format!("+{}", short(gold)) } else { short(gold) };
        let color = match gold {
            300.. => p.good,
            ..=-300 => p.bad,
            _ => p.muted,
        };
        text(words).font(ty::NUM_SMALL).color(color).help("Gold ahead or behind in this lane")
    };
    panel(p)
        .px(12.0)
        .gap(8.0)
        .child(
            el().w_full()
                .grid_columns(&columns)
                .child(title("Your team", &ours, false))
                .child(el())
                .child(title("Enemy team", &theirs, true)),
        )
        .child(
            el().w_full()
                .grid_columns(&columns)
                .child(labels(false, wide, p))
                .child(el().center().child(text("Gold gap").font(ty::SMALL).color(p.faint)))
                .child(labels(true, wide, p)),
        )
        .children(lanes.into_iter().map(|(role, l, r)| {
            let me = |line: Option<&Line>| line.is_some_and(|l| l.id == game.me().id);
            let half = |line: Option<&Line>, mirrored| {
                el().w_full()
                    .min_w(0.0)
                    .px(8.0)
                    .py(6.0)
                    .radius(12.0)
                    .fill(if me(line) { p.raised } else { Color::TRANSPARENT })
                    .children(line.map(|l| player(c, l, mirrored, wide)))
            };
            el().w_full()
                .grid_columns(&columns)
                .items_center()
                .child(half(l, false))
                .child(
                    col()
                        .items_center()
                        .gap(4.0)
                        .children(role.map(|r| role_icon_el(r, 15.0, p.muted).help(r.label())))
                        .children(l.zip(r).map(|(l, r)| lead(l, r))),
                )
                .child(half(r, true))
        }))
}

fn with_role<'a>(team: &[&'a Line], role: Role) -> Option<&'a Line> {
    team.iter().copied().find(|l| l.role == Some(role))
}

/// `"34 kills, 84.2k gold, 3 dragons, 1 Baron, 7 towers"`.
fn totals(team: &[&Line], events: &[crate::review::Event]) -> String {
    let side = team.first().map_or(0, |l| l.team);
    let took = |wanted: fn(EventKind) -> bool| events.iter().filter(|e| e.team == side && wanted(e.kind)).count();
    let count = |n: usize, one: &str| (n > 0).then(|| format!("{n} {one}{}", if n == 1 { "" } else { "s" }));
    let kills = team.iter().map(|l| l.kills).sum::<i64>();
    let gold = team.iter().map(|l| l.gold).sum::<i64>();
    let mut out = vec![format!("{kills} kills"), format!("{} gold", short(gold))];
    out.extend(
        [
            count(took(|k| matches!(k, EventKind::Dragon(_))), "dragon"),
            count(took(|k| k == EventKind::Baron), "Baron"),
            count(took(|k| k == EventKind::Tower), "tower"),
        ]
        .into_iter()
        .flatten(),
    );
    out.join(", ")
}

/// Lays one player's cells out from the outer edge towards the middle of the table.
fn cells(mut cells: Vec<El>, mirrored: bool) -> El {
    if mirrored {
        cells.reverse();
    }
    row().w_full().gap(10.0).items_center().children(cells)
}

const KDA_W: f32 = 82.0;
const TEAM_CS_W: f32 = 32.0;
const GOLD_W: f32 = 42.0;
const TEAM_ITEM: f32 = 22.0;
const TEAM_ITEMS_W: f32 = TEAM_ITEM * ITEM_SLOTS as f32 + 3.0 * (ITEM_SLOTS - 1) as f32;

fn labels(mirrored: bool, wide: bool, p: &Palette) -> El {
    let label = |w: f32, t: &str| {
        row().w(w).shrink_by(0.0).justify_end().child(text(t).font(ty::SMALL).color(p.faint))
    };
    let mut out = vec![el().w(FACE), el().grow(1.0)];
    if wide {
        out.push(el().w(TEAM_ITEMS_W));
    }
    out.extend([label(KDA_W, "K / D / A"), label(TEAM_CS_W, "CS"), label(GOLD_W, "Gold")]);
    cells(out, mirrored).px(8.0)
}

fn player(c: &Ctx, l: &Line, mirrored: bool, wide: bool) -> El {
    let p = &c.p;
    let (name, key) = champion(c.s, l.champion);
    let align = if mirrored { Align::End } else { Align::Start };
    let who = col()
        .grow(1.0)
        .shrink()
        .gap(1.0)
        .child(text(&name).font(ty::BODY_STRONG).color(p.text).align(align).truncate().help_when_truncated(&name))
        .children((!l.name.is_empty()).then(|| {
            text(&l.name).font(ty::SMALL).color(p.faint).align(align).truncate().help_when_truncated(&l.name)
        }));
    let items = item_strip(c, &l.items, TEAM_ITEM);
    let mut out = vec![c.portrait(&key, &name, FACE), who];
    let below = if wide {
        out.push(items);
        None
    } else {
        // Under the name, clear of the portrait.
        let strip = row().w_full().pt(5.0);
        Some(if mirrored { strip.pr(FACE + 10.0).justify_end() } else { strip.pl(FACE + 10.0) }.child(items))
    };
    out.extend([
        number(KDA_W, score(l), p.text),
        number(TEAM_CS_W, l.cs.to_string(), p.muted),
        number(GOLD_W, short(l.gold), p.muted),
    ]);
    col().w_full().min_w(0.0).child(cells(out, mirrored)).children(below)
}

// ---------------------------------------------------------------------------------------------
// Scenes
// ---------------------------------------------------------------------------------------------

/// Recorded games, as a signed-out player sees them.
pub fn scene_history(s: &mut State) {
    crate::scenes::base(s, Tab::Review);
    use_recorded_items(s);
    s.review.source = Source::League(sample::player());
    s.review.links = Links::Ready(Vec::new());
    s.review.games = Some(Ok(sample::history()));
}

/// A recorded game with its Coachless analysis.
pub fn scene_match(s: &mut State) {
    scene_history(s);
    s.account = Account::preview("you@example.com", true);
    let report = use_recorded_items(s);
    if let Some(row) = s.review.rows().first().cloned() {
        let mut open = Open::new(row, sample::player().riot_id);
        open.analysis = Some(Fetch::Ready(sample::analysis()));
        open.build = Some((Role::Top, Fetch::Ready(report)));
        s.review.open = Some(open);
    }
}

pub fn scene_offline(s: &mut State) {
    crate::scenes::base(s, Tab::Review);
    s.review.source = Source::Closed;
    s.review.links = Links::Ready(Vec::new());
}

/// The shared metadata only names items the other scenes use, so this adds the ones shown here.
fn use_recorded_items(s: &mut State) -> BuildReport {
    let (dd, report, items) = sample::build(&crate::scenes::demo_metadata());
    s.dd = Some(Arc::new(dd));
    s.review.items = Some(items);
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_splits_exactly_where_the_lead_changes_hands() {
        let pieces = halves(&[[0.0, 0.5], [0.2, 0.3], [0.4, 0.7], [0.6, 0.9]]);
        assert_eq!(pieces.len(), 2);
        assert!(pieces[0].0 && !pieces[1].0);
        let cross = *pieces[0].1.last().unwrap();
        assert!((cross[0] - 0.3).abs() < 1e-6 && cross[1] == 0.5);
        assert_eq!(pieces[1].1[0], cross);
        assert_eq!(pieces[1].1.last(), Some(&[0.6, 0.9]));
        assert!(halves(&[[0.0, 0.5]]).is_empty());
    }

    #[test]
    fn win_chance_is_only_offered_with_an_analysis() {
        let mut open = Open::new(sample::history().remove(0), String::new());
        open.graph = Some(Graph::Odds);
        assert!(open.graph() == Graph::Gold && open.game().is_none());
        open.analysis = Some(Fetch::Ready(sample::analysis()));
        assert!(open.graph() == Graph::Odds && open.plays() == Plays::Key);
        let curve = Curve::new(&open, open.game().unwrap(), Graph::Odds);
        assert_eq!(curve.describe(curve.points.len() - 1, Graph::Odds), "0% to win");
        assert!((0..curve.points.len()).all(|i| curve.place(i).iter().all(|v| (0.0..=1.0).contains(v))));
    }

    #[test]
    fn swings_are_coloured_by_their_sign_not_by_who_the_play_helped() {
        let p = palette(None);
        let game = sample::analysis().game;
        let team = game.me().team;
        // In the recorded game some towers fell while the chance to win drifted the other way.
        let mut disagree = 0;
        for e in &game.events {
            let swing = e.swing.unwrap();
            let shown = percent(swing);
            let color = match shown.chars().next() {
                Some('+') => p.good,
                Some('\u{2212}') => p.bad,
                _ => p.muted,
            };
            assert_eq!(swing_color(swing, &p), color, "{shown}");
            disagree += usize::from(shown != "0%" && (swing > 0.0) != (e.team == team));
        }
        assert!(disagree > 0);
    }

    #[test]
    fn switching_league_accounts_closes_the_other_players_game() {
        let mut s = State::default();
        scene_match(&mut s);
        let mut same = sample::player();
        same.riot_id = same.riot_id.to_lowercase();
        show_client_games(&mut s, same, sample::history());
        assert!(s.review.open.is_some());

        // League closing in between must not hide the switch.
        s.review.source = Source::Closed;
        let mut other = sample::player();
        other.riot_id = "Somebody#EUNE".into();
        show_client_games(&mut s, other, sample::history());
        assert!(s.review.open.is_none());
        assert_eq!(s.review.listed(), Some("Somebody#EUNE"));
    }

    #[test]
    fn a_game_from_another_sign_in_closes_with_it() {
        let mut s = State::default();
        scene_match(&mut s);
        s.review.source = Source::Closed;
        s.account = Account::default();
        s.review.links_for = Some("you@example.com".into());
        sync_account(&mut s);
        assert!(s.review.open.is_none() && s.review.games.is_none());
        assert!(s.review.linked().is_none());
    }
}
