//! Pro play: Worlds, where every game is a replay you can scrub through, and the 100 games ladder.
//!
//! On every graph the area above the middle line is blue and means the upper team is more likely
//! to win; below it is orange and the lower team is ahead. Inside a game the upper team is always
//! the blue side, so the same two colours mark the sides on the map, the moments and the draft.

use rune::{
    Color, Cursor, Drag, El, Icon, Image, Latest, LocalTime, Phase, ScrollSpec, Shape, SurfaceFit, Tx,
    Waker, canvas_with, col, el, row, text,
};

use super::chrome::TITLEBAR_H;
use super::parts::Ctx;
use super::theme::{
    Palette, button, empty_state, heading, icon_button, initials, panel, pressable, quiet_button, segment,
    segments, ty,
};
use super::{State, Tab, request_meta};
use crate::assets::{COACHLESS_CDN, icons, ready_pixels, role_icon_el, ui_icon_el};
use crate::proplay::{
    Act, Comeback, Curve, Entrant, Event, Frame, Game, GameInfo, LadderMatch, Replay, Series, Side, Swing,
    Worlds, fetch_ladder, fetch_matches, fetch_replay, fetch_worlds, rank_label, recorded, region_label,
    sample, split_at, team_tag, window,
};
use crate::scenes;

/// Playback moves this often. Springs fill in the frames between.
const TICK_SECONDS: f64 = 0.1;
const SPEEDS: [i64; 5] = [1, 2, 5, 10, 30];
/// An event this close to the current time counts as the one being shown.
const NEAR_MS: i64 = 500;
const MATCH_BATCH: usize = 10;
const DRAFTS_SHOWN: usize = 5;
/// Empty space above 100% and below 0% on a graph, so the line isn't cut.
const GRAPH_PAD: f32 = 5.0;

static PLAY: Icon = Icon {
    name: "pro-play",
    view: 24.0,
    body: r#"<path d="M7.5 4.8V19.2L19 12Z" fill="currentColor" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>"#,
};
static PAUSE: Icon = Icon {
    name: "pro-pause",
    view: 24.0,
    body: r#"<path d="M8.5 5.5V18.5M15.5 5.5V18.5" fill="none" stroke="currentColor" stroke-width="3.4" stroke-linecap="round"/>"#,
};
static NEXT: Icon = Icon {
    name: "pro-next",
    view: 24.0,
    body: r#"<path d="M6 5.5V18.5L15 12Z" fill="currentColor" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M18.5 5.5V18.5" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/>"#,
};
static PREVIOUS: Icon = Icon {
    name: "pro-previous",
    view: 24.0,
    body: r#"<path d="M18 5.5V18.5L9 12Z" fill="currentColor" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M5.5 5.5V18.5" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/>"#,
};

static CHEVRON_UP: Icon = Icon {
    name: "pro-chevron-up",
    view: 24.0,
    body: r#"<path d="M6.5 14.8L12 9.2L17.5 14.8" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static CHEVRON_LEFT: Icon = Icon {
    name: "pro-chevron-left",
    view: 24.0,
    body: r#"<path d="M14.8 6.5L9.2 12L14.8 17.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static CHEVRON_RIGHT: Icon = Icon {
    name: "pro-chevron-right",
    view: 24.0,
    body: r#"<path d="M9.2 6.5L14.8 12L9.2 17.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Page {
    #[default]
    Worlds,
    Ladder,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Show {
    #[default]
    Matches,
    Plays,
    Players,
}

/// What the play by play lists.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Feed {
    #[default]
    All,
    Kills,
    Objectives,
    Items,
    Moments,
}

struct OpenGame {
    series: String,
    number: i64,
    replay: Option<Replay>,
    error: Option<String>,
    /// Where to start once the replay loads. `None` picks the biggest moment.
    start: Option<i64>,
    at: i64,
    moment: Option<usize>,
    /// When playback last moved, on the window's clock.
    playing: Option<f64>,
    speed: i64,
    feed: Feed,
}

struct OpenPlayer {
    puuid: String,
    games: Vec<LadderMatch>,
    count: usize,
    error: Option<String>,
}

#[derive(Default)]
pub struct ProPlay {
    page: Page,
    show: Show,
    /// `early`, `mid` or `late`.
    phase: Option<&'static str>,
    /// Ranks drafts by how far they left the teams apart, not by how much they changed.
    by_gap: bool,
    series: Option<String>,
    worlds: Option<Worlds>,
    worlds_error: Option<String>,
    game: Option<OpenGame>,
    region: Option<i64>,
    ladder: Vec<Entrant>,
    ladder_error: Option<String>,
    player: Option<OpenPlayer>,
    worlds_worker: Latest<Result<Worlds, String>>,
    game_worker: Latest<Result<Replay, String>>,
    ladder_worker: Latest<Result<Vec<Entrant>, String>>,
    player_worker: Latest<Result<Vec<LadderMatch>, String>>,
}

impl ProPlay {
    pub fn attach_waker(&mut self, waker: &Waker) {
        self.worlds_worker.set_waker(waker.clone());
        self.game_worker.set_waker(waker.clone());
        self.ladder_worker.set_waker(waker.clone());
        self.player_worker.set_waker(waker.clone());
    }
}

// ---------------------------------------------------------------------------------------------
// Requests and actions
// ---------------------------------------------------------------------------------------------

/// Called when the screen is shown. Loads what is missing.
pub fn open(s: &mut State) {
    if s.is_scene {
        return;
    }
    s.assets.retry_failed();
    let auth = s.account.clone();
    let pro = &mut s.proplay;
    match pro.page {
        Page::Worlds => {
            if pro.worlds.is_none() && !pro.worlds_worker.is_pending() {
                pro.worlds_error = None;
                pro.worlds_worker.request((), |()| fetch_worlds());
            }
            if pro.game.as_ref().is_some_and(|g| g.error.is_some()) {
                request_game(s);
            }
        }
        // Players keep playing, so the table reloads on every visit and shows the last one meanwhile.
        Page::Ladder => {
            if !pro.ladder_worker.is_pending() {
                pro.ladder_error = None;
                pro.ladder_worker.request(auth, |auth| fetch_ladder(&auth));
            }
        }
    }
}

/// Neither Worlds nor the ladder depends on rank, patch or account.
pub fn filters_changed(_s: &mut State) {}

fn request_game(s: &mut State) {
    if s.is_scene {
        return;
    }
    let pro = &mut s.proplay;
    if let Some(g) = &mut pro.game {
        g.error = None;
        pro.game_worker
            .request((g.series.clone(), g.number), |(series, number)| fetch_replay(&series, number));
    }
}

fn request_player(s: &mut State) {
    if s.is_scene {
        return;
    }
    let auth = s.account.clone();
    let pro = &mut s.proplay;
    if let Some(p) = &mut pro.player {
        p.error = None;
        pro.player_worker
            .request((p.puuid.clone(), p.games.clone(), p.count, auth), |(puuid, games, count, auth)| {
                fetch_matches(&puuid, games, count, &auth)
            });
    }
}

fn stage_key() -> String {
    format!("stage-{}", Tab::ProPlay.label())
}

fn set_page(s: &mut State, page: Page, tx: &mut Tx) {
    s.proplay.page = page;
    tx.instant();
    tx.scroll_to_instant(stage_key(), 0.0, 0.0);
    open(s);
}

fn open_game(s: &mut State, series: &str, number: i64, start: Option<i64>, tx: &mut Tx) {
    let (speed, feed) = s.proplay.game.as_ref().map_or((10, Feed::All), |g| (g.speed, g.feed));
    s.proplay.game = Some(OpenGame {
        series: series.into(),
        number,
        replay: None,
        error: None,
        start,
        at: 0,
        moment: None,
        playing: None,
        speed,
        feed,
    });
    request_game(s);
    tx.instant();
    tx.scroll_to_instant(stage_key(), 0.0, 0.0);
}

fn opens(game: &GameInfo, start: Option<i64>) -> impl Fn(&mut State, &mut Tx) + 'static {
    let (series, number) = (game.series.clone(), game.number);
    move |s, tx| open_game(s, &series, number, start, tx)
}

fn close_game(s: &mut State, tx: &mut Tx) {
    s.proplay.game_worker.cancel();
    let game = s.proplay.game.take();
    tx.instant();
    // Back to the series the game belongs to.
    if let Some(g) = game
        && s.proplay.show == Show::Matches
    {
        tx.scroll_into_view(format!("series-{}", g.series));
        s.proplay.series = Some(g.series);
    }
}

fn show_replay(g: &mut OpenGame, replay: Replay) {
    let biggest = replay.biggest_moment();
    g.moment = match g.start {
        Some(at) => replay.moments.iter().position(|m| m.start <= at && at <= m.end),
        None => biggest,
    };
    let at = g.start.or(biggest.map(|i| replay.moments[i].start)).unwrap_or(0);
    g.at = at.clamp(0, replay.duration);
    g.replay = Some(replay);
}

fn seek(s: &mut State, at: i64, moment: Option<usize>) {
    if let Some(g) = &mut s.proplay.game
        && let Some(r) = &g.replay
    {
        g.at = at.clamp(0, r.duration);
        g.moment = moment;
    }
}

/// The time of the next kill or objective, or the one before.
fn neighbour(r: &Replay, at: i64, forward: bool) -> Option<i64> {
    let mut times = r.events.iter().filter(|e| e.gain.is_some()).map(|e| e.at);
    if forward {
        times.find(|&t| t > at + NEAR_MS)
    } else {
        times.take_while(|&t| t < at - NEAR_MS).last()
    }
}

fn step_event(s: &mut State, forward: bool, tx: &mut Tx) {
    let target = s
        .proplay
        .game
        .as_ref()
        .and_then(|g| neighbour(g.replay.as_ref()?, g.at, forward));
    if let Some(at) = target {
        seek(s, at, None);
    }
    tx.instant();
}

/// Arrow keys on the graph: one recorded change in the game per press.
fn step_frame(s: &mut State, steps: i32, tx: &mut Tx) {
    let target = s.proplay.game.as_ref().and_then(|g| {
        let r = g.replay.as_ref()?;
        let mut at = g.at;
        for _ in 0..steps.unsigned_abs() {
            let mut times = r.frames.iter().map(|f| f.at);
            let next = if steps > 0 { times.find(|&t| t > at) } else { times.take_while(|&t| t < at).last() };
            at = next.unwrap_or(at);
        }
        Some(at)
    });
    if let Some(at) = target {
        seek(s, at, None);
    }
    tx.instant();
}

fn toggle_play(s: &mut State, tx: &mut Tx) {
    let Some(g) = &mut s.proplay.game else { return };
    let Some(r) = &g.replay else { return };
    if g.playing.take().is_some() {
        return;
    }
    if g.at >= r.duration {
        g.at = 0;
    }
    g.moment = None;
    g.playing = Some(tx.clock());
    tx.wake_at(tx.clock() + TICK_SECONDS);
}

fn tick_replay(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let visible = tx.window_visible() && s.tab == Tab::ProPlay && s.proplay.page == Page::Worlds;
    let Some(g) = &mut s.proplay.game else { return false };
    let (Some(last), Some(r)) = (g.playing, &g.replay) else { return false };
    if !visible {
        g.playing = None;
        return true;
    }
    if now + 0.002 < last + TICK_SECONDS {
        tx.wake_at(last + TICK_SECONDS);
        return false;
    }
    // A late tick, such as the first after the PC sleeps, never skips ahead.
    let passed = (now - last).min(2.0 * TICK_SECONDS) * 1000.0;
    g.at = (g.at + (passed * g.speed as f64) as i64).min(r.duration);
    g.playing = (g.at < r.duration).then_some(now);
    if g.playing.is_some() {
        tx.wake_at(now + TICK_SECONDS);
    }
    tx.animated();
    true
}

fn toggle_player(s: &mut State, puuid: &str) {
    let was_open = s.proplay.player.take().is_some_and(|p| p.puuid == puuid);
    s.proplay.player_worker.cancel();
    if !was_open {
        s.proplay.player =
            Some(OpenPlayer { puuid: puuid.into(), games: Vec::new(), count: MATCH_BATCH, error: None });
        request_player(s);
    }
}

fn browse(s: &mut State, url: &str, tx: &mut Tx) {
    if tx.open_url(url).is_err() {
        s.say("Couldn't open your browser.", false);
    }
}

/// Takes finished background work. True when something changed on screen.
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    let pro = &mut s.proplay;
    if let Some(result) = pro.worlds_worker.take() {
        changed = true;
        match result {
            Ok(worlds) => pro.worlds = Some(worlds),
            Err(e) => pro.worlds_error = Some(e),
        }
    }
    if let Some(result) = pro.game_worker.take()
        && let Some(g) = &mut pro.game
    {
        changed = true;
        match result {
            Ok(replay) => show_replay(g, replay),
            Err(e) => g.error = Some(e),
        }
    }
    if let Some(result) = pro.ladder_worker.take() {
        changed = true;
        match result {
            Ok(rows) => pro.ladder = rows,
            Err(e) => pro.ladder_error = Some(e),
        }
    }
    if let Some(result) = pro.player_worker.take()
        && let Some(p) = &mut pro.player
    {
        changed = true;
        match result {
            Ok(games) => p.games = games,
            Err(e) => p.error = Some(e),
        }
    }
    changed | tick_replay(s, now, tx)
}

// ---------------------------------------------------------------------------------------------
// Small pieces
// ---------------------------------------------------------------------------------------------

fn percent(share: f32) -> String {
    format!("{:.1}%", share * 100.0)
}

/// `+12.7%` or `−3.1%`.
fn signed(share: f32) -> String {
    let value = (share * 1000.0).round() / 10.0;
    let sign = if value < 0.0 { '\u{2212}' } else { '+' };
    format!("{sign}{:.1}%", value.abs())
}

/// `38:56`.
fn clock(ms: i64) -> String {
    format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
}

fn count(n: i64, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
    "November", "December",
];

fn month(t: &LocalTime) -> &'static str {
    MONTHS[(t.month as usize).clamp(1, 12) - 1]
}

/// `Saturday 14 November`.
fn long_date(t: &LocalTime, at: i64) -> String {
    const DAYS: [&str; 7] = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"];
    // 1 January 1970 was a Thursday.
    let days = (at.div_euclid(1000) + i64::from(t.offset)).div_euclid(86_400);
    format!("{} {} {}", DAYS[days.rem_euclid(7) as usize], t.day, month(t))
}

/// `14 Nov`.
fn short_date(at: i64) -> String {
    let t = LocalTime::at(at);
    format!("{} {}", t.day, &month(&t)[..3])
}

fn side_color(side: Side, p: &Palette) -> Color {
    match side {
        Side::Blue => p.good,
        Side::Red => p.bad,
    }
}

/// A picture from Coachless, or initials while it loads and when it can't.
fn remote(c: &Ctx, image: Option<Image>, name: &str, size: f32, round: bool) -> El {
    let radius = if round { size / 2.0 } else { size * 0.24 };
    let frame = el().size(size, size).shrink_by(0.0).label(name);
    match ready_pixels(&image) {
        Some(px) if round => frame
            .radius(radius)
            .clip_rounded(radius)
            .child(el().w_full().h_full().radius(radius).pixels_fit(px, SurfaceFit::Fill)),
        Some(px) => frame.child(el().w_full().h_full().pixels_fit(px, SurfaceFit::Fit)),
        None => frame
            .radius(radius)
            .fill(c.p.raised)
            .center()
            .child(text(initials(name)).font(ty::SMALL).color(c.p.faint)),
    }
}

fn logo(c: &Ctx, team: &str, size: f32) -> El {
    let url = c.s.proplay.worlds.as_ref().and_then(|w| w.logos.get(team));
    let image = url.and_then(|url| c.s.assets.coachless_image(url));
    remote(c, image, team_tag(team), size, false).help(team)
}

fn champion_name(c: &Ctx, id: i64) -> String {
    c.s.dd.as_ref().map(|dd| dd.champ_name(id)).unwrap_or_default()
}

fn champion(c: &Ctx, id: i64, size: f32) -> El {
    let key = c.s.dd.as_ref().map(|dd| dd.champ_key(id)).unwrap_or_default();
    let name = champion_name(c, id);
    c.portrait(&key, &name, size).help(name)
}

fn champions(c: &Ctx, ids: &[i64], size: f32) -> El {
    row().gap(4.0).shrink_by(0.0).children(ids.iter().map(|&id| champion(c, id, size)))
}

fn item(c: &Ctx, id: i64, size: f32) -> El {
    if id <= 0 {
        return c.item(0, "", size);
    }
    let name = c.s.dd.as_ref().map(|dd| dd.item_name(id)).unwrap_or_default();
    c.item(id, &name, size).help(name)
}

fn chevron(icon: &'static Icon, color: Color) -> El {
    ui_icon_el(icon, 13.0, color)
}

/// A right-aligned number in a table.
fn number(value: impl Into<String>, w: f32, color: Color) -> El {
    row()
        .w(w)
        .shrink_by(0.0)
        .justify_end()
        .child(text(value.into()).font(ty::NUM).color(color))
}

/// The heading over a [`number`] column.
fn number_head(label: &str, w: f32, p: &Palette) -> El {
    row().w(w).shrink_by(0.0).justify_end().child(text(label).font(ty::LABEL).color(p.muted))
}

fn section(title: &str, detail: &str, control: Option<El>, p: &Palette) -> El {
    row()
        .w_full()
        .items_end()
        .justify_between()
        .gap(20.0)
        .child(
            col()
                .shrink()
                .gap(3.0)
                .child(heading(title, p))
                .child(text(detail).font(ty::BODY).color(p.muted).wrap()),
        )
        .children(control.map(|control| row().shrink_by(0.0).child(control)))
}

/// Both teams' chances with a bar between them.
fn odds(left: f32, p: &Palette) -> El {
    const BAR: f32 = 56.0;
    let share = left.clamp(0.0, 1.0);
    let figure = |chance: f32| {
        text(percent(chance))
            .font(ty::NUM)
            .color(if chance >= 0.5 { p.text } else { p.muted })
    };
    row()
        .gap(9.0)
        .items_center()
        .child(row().w(44.0).justify_end().child(figure(left)))
        .child(
            el().size(BAR, 4.0)
                .radius(2.0)
                .fill(Color::srgba(0xFFFFFF1F))
                .child(el().absolute(0.0, 0.0).size(BAR * share, 4.0).radius(2.0).fill(p.muted)),
        )
        .child(row().w(44.0).child(figure(1.0 - left)))
}

// ---------------------------------------------------------------------------------------------
// Graphs
// ---------------------------------------------------------------------------------------------

struct Graph {
    curve: Curve,
    from: f32,
    to: f32,
    /// The team drawn above the middle line.
    top: Side,
    line: f32,
    band: Option<[f32; 2]>,
    dots: Vec<f32>,
}

/// Win probability over time. Above the middle the `top` team is ahead.
fn graph(g: Graph, p: &Palette) -> El {
    let (above, below, dot) = (p.good, p.bad, p.text);
    canvas_with(move |[w, h], _| {
        let mid = h / 2.0;
        let x = |t: f32| (t - g.from) / (g.to - g.from).max(1.0) * w;
        let y = |blue: f32| GRAPH_PAD + (1.0 - g.top.chance(blue)) * (h - 2.0 * GRAPH_PAD);
        let mut shape = Shape::new();
        if let Some([from, to]) = g.band {
            shape = shape.rect([x(from), 0.0, (x(to) - x(from)).max(2.0), h], Color::srgba(0xFFFFFF14));
        }
        shape = shape.rect([0.0, mid - 0.5, w, 1.0], Color::srgba(0xFFFFFF33));
        let points: Vec<[f32; 2]> =
            window(&g.curve, g.from, g.to).into_iter().map(|[t, blue]| [x(t), y(blue)]).collect();
        for (up, run) in split_at(&points, mid) {
            let color = if up { above } else { below };
            let mut area = run.clone();
            area.push([run[run.len() - 1][0], mid]);
            area.push([run[0][0], mid]);
            shape = shape.fill(area, color.alpha(0.15)).stroke(run, g.line, color);
        }
        for &t in &g.dots {
            const R: f32 = 4.0;
            let (cx, cy) = (x(t), y(sample(&g.curve, t)));
            shape = shape.rounded_rect([cx - R, cy - R, R * 2.0, R * 2.0], R, dot);
        }
        shape
    })
}

/// A small graph with its teams and the even line named beside it.
fn labelled_graph(g: Graph, game: &GameInfo, h: f32, p: &Palette) -> El {
    let label = |s: &str, color: Color| text(s).font(ty::SMALL).color(color);
    let (top, bottom) = (g.top, g.top.other());
    row()
        .w_full()
        .gap(8.0)
        .child(
            col()
                .w(34.0)
                .h(h)
                .shrink_by(0.0)
                .justify_between()
                .child(label(team_tag(game.team(top)), p.good))
                .child(label("50%", p.faint))
                .child(label(team_tag(game.team(bottom)), p.bad)),
        )
        .child(graph(g, p).h(h).grow(1.0).shrink().label(format!(
            "Chance to win over time. {} is ahead above the line, {} below it.",
            game.team(top),
            game.team(bottom)
        )))
}

/// Minutes worth labelling under a graph `w` points wide.
fn time_ticks(duration: i64, w: f32) -> Vec<i64> {
    const STEP: i64 = 300_000;
    let step = if STEP as f32 / duration as f32 * w < 44.0 { STEP * 2 } else { STEP };
    (1..).map(|i| i * step).take_while(|&t| t < duration - 20_000).collect()
}

/// Moves crowded markers apart, keeping their order and staying inside `w`.
fn spread(mut xs: Vec<f32>, gap: f32, w: f32) -> Vec<f32> {
    for i in 1..xs.len() {
        xs[i] = xs[i].max(xs[i - 1] + gap);
    }
    let mut limit = w - gap / 2.0;
    for x in xs.iter_mut().rev() {
        *x = x.min(limit);
        limit = *x - gap;
    }
    xs
}

// ---------------------------------------------------------------------------------------------
// Page
// ---------------------------------------------------------------------------------------------

pub fn view(c: &Ctx) -> El {
    let (pro, p) = (&c.s.proplay, &c.p);
    if pro.page == Page::Worlds
        && let Some(g) = &pro.game
    {
        return game_page(c, g);
    }
    let (title, detail) = match pro.page {
        Page::Worlds => ("Worlds 2026", "Every game, and the plays that decided it."),
        Page::Ladder => (
            "100 games, one winner",
            "The highest solo queue rank after 100 games wins. EUW and NA share one ladder.",
        ),
    };
    let switch = segments([(Page::Worlds, "Worlds"), (Page::Ladder, "Leaderboard")].map(|(page, label)| {
        segment("pro-page", &format!("page-{label}"), None, Some(label), pro.page == page, p, move |s: &mut State, tx: &mut Tx| {
            set_page(s, page, tx);
        })
    }));
    let header = row()
        .w_full()
        .items_end()
        .justify_between()
        .gap(20.0)
        .child(
            col()
                .shrink()
                .gap(4.0)
                .child(text(title).font(ty::TITLE).color(p.text))
                .child(text(detail).font(ty::BODY).color(p.muted).wrap()),
        )
        .child(row().shrink_by(0.0).child(switch));
    let body = match pro.page {
        Page::Worlds => match (&pro.worlds, unavailable(c, pro.worlds_error.as_deref())) {
            (Some(worlds), None) => worlds_page(c, worlds),
            (_, Some(message)) => message,
            _ => loading("Loading Worlds", "Fetching every series from Coachless.", p),
        },
        Page::Ladder => {
            let error = pro.ladder_error.as_deref().filter(|_| pro.ladder.is_empty());
            match unavailable(c, error) {
                Some(message) => message,
                None if pro.ladder.is_empty() => {
                    if pro.ladder_worker.is_pending() {
                        loading("Loading the leaderboard", "Fetching every player from Coachless.", p)
                    } else {
                        empty_state("Nobody is playing right now", "Coachless has no players on the leaderboard.", None, p)
                    }
                }
                None => ladder_page(c),
            }
        }
    };
    c.page(col().w_full().pt(TITLEBAR_H + 26.0).pb(48.0).gap(22.0).child(header).child(body))
}

fn loading(title: &str, detail: &str, p: &Palette) -> El {
    empty_state(title, detail, None, p)
}

/// Why nothing can be shown yet: this screen's own `error`, or champion names still missing.
fn unavailable(c: &Ctx, error: Option<&str>) -> Option<El> {
    let p = &c.p;
    if let Some(error) = error {
        let retry = button("retry", Some(&icons::REFRESH), "Try again", p, open);
        return Some(empty_state("Couldn't load this", error, Some(retry), p));
    }
    if c.s.dd.is_some() {
        return None;
    }
    Some(match &c.s.build_error {
        Some(error) => {
            let retry = button("retry", Some(&icons::REFRESH), "Try again", p, request_meta);
            empty_state("Couldn't load champions", error, Some(retry), p)
        }
        None => loading("Loading champions", "This takes a second or two.", p),
    })
}

fn worlds_page(c: &Ctx, worlds: &Worlds) -> El {
    let (pro, p) = (&c.s.proplay, &c.p);
    let show = segments(
        [(Show::Matches, "Matches"), (Show::Plays, "Big plays"), (Show::Players, "Best players")].map(|(show, label)| {
            segment("pro-show", &format!("show-{label}"), None, Some(label), pro.show == show, p, move |s: &mut State, tx: &mut Tx| {
                s.proplay.show = show;
                tx.instant();
            })
        }),
    );
    let games: usize = worlds.series.iter().map(|s| s.games.len()).sum();
    let bar = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(show)
        .child(
            text(format!("{games} games in {} series", worlds.series.len()))
                .font(ty::LABEL)
                .color(p.muted),
        );
    let body = match pro.show {
        Show::Matches if worlds.series.is_empty() => {
            empty_state("No games yet", "Series appear here once they are played.", None, p)
        }
        Show::Matches => matches(c, worlds),
        Show::Plays => plays(c, worlds),
        Show::Players => best_players(c, worlds),
    };
    col().w_full().gap(26.0).child(bar).child(body)
}

// ---------------------------------------------------------------------------------------------
// Worlds: matches
// ---------------------------------------------------------------------------------------------

/// Series by the player's own calendar day, newest day first and in playing order within it.
fn days(series: &[Series]) -> Vec<(String, Vec<&Series>)> {
    let mut sorted: Vec<&Series> = series.iter().collect();
    sorted.sort_by_key(|s| s.started);
    let mut days: Vec<(String, Vec<&Series>)> = Vec::new();
    for s in sorted {
        let label = long_date(&LocalTime::at(s.started), s.started);
        match days.last_mut() {
            Some((day, list)) if *day == label => list.push(s),
            _ => days.push((label, vec![s])),
        }
    }
    days.reverse();
    days
}

fn matches(c: &Ctx, worlds: &Worlds) -> El {
    let p = &c.p;
    col().key("matches").w_full().gap(28.0).children(days(&worlds.series).into_iter().map(|(day, series)| {
        col()
            .key(format!("day-{day}"))
            .w_full()
            .gap(10.0)
            .child(heading(&day, p))
            .child(panel(p).padding(6.0).children(series.into_iter().map(|s| series_row(c, s))))
    }))
}

/// Width of the outer columns, equal on both sides so the score stays centred.
const EDGE: f32 = 88.0;

fn series_row(c: &Ctx, s: &Series) -> El {
    let p = &c.p;
    let open = c.s.proplay.series.as_deref() == Some(s.id.as_str());
    let ahead = usize::from(s.score[1] > s.score[0]);
    let team = |i: usize| {
        text(&s.teams[i])
            .font(ty::BODY_STRONG)
            .color(if i == ahead { p.text } else { p.muted })
            .truncate()
            .help_when_truncated(&s.teams[i])
    };
    let points = |i: usize| {
        text(s.score[i].to_string())
            .font(ty::HEADING)
            .color(if i == ahead { p.text } else { p.faint })
    };
    let id = s.id.clone();
    let line = pressable(
        row().key("line").w_full().h(56.0).px(14.0).gap(14.0).items_center().radius(12.0),
        p,
        move |s: &mut State, tx: &mut Tx| {
            let open = s.proplay.series.as_ref() == Some(&id);
            s.proplay.series = (!open).then(|| id.clone());
            tx.instant();
        },
    )
    .press_scale(1.0)
    .expanded(open)
    .label(format!("{} {}, {} {}, best of {}", s.teams[0], s.score[0], s.teams[1], s.score[1], s.best_of))
    .child(el().w(EDGE).shrink_by(0.0).child(text(format!("Best of {}", s.best_of)).font(ty::LABEL).color(p.muted)))
    .child(row().grow(1.0).shrink().gap(12.0).items_center().justify_end().child(team(0)).child(logo(c, &s.teams[0], 28.0)))
    .child(
        row()
            .w(64.0)
            .shrink_by(0.0)
            .gap(9.0)
            .items_center()
            .justify_center()
            .child(points(0))
            .child(text("\u{2013}").font(ty::LABEL).color(p.faint))
            .child(points(1)),
    )
    .child(row().grow(1.0).shrink().gap(12.0).items_center().child(logo(c, &s.teams[1], 28.0)).child(team(1)))
    .child(
        row()
            .w(EDGE)
            .shrink_by(0.0)
            .justify_end()
            .child(chevron(if open { &CHEVRON_UP } else { &icons::CHEVRON_DOWN }, p.faint)),
    );
    let mut out = col().key(format!("series-{}", s.id)).w_full().child(line);
    if open {
        out = out.child(
            col()
                .key("games")
                .w_full()
                .pb(10.0)
                .child(
                    row()
                        .w_full()
                        .h(26.0)
                        .justify_center()
                        .items_center()
                        .child(text("Chance to win after the draft").font(ty::SMALL).color(p.faint)),
                )
                .children(s.games.iter().map(|g| {
                    // Teams swap sides between games but keep their place in the row.
                    let left = if g.info.blue == s.teams[0] { Side::Blue } else { Side::Red };
                    let lead = col()
                        .gap(2.0)
                        .child(text(format!("Game {}", g.info.number)).font(ty::LABEL_STRONG).color(p.text))
                        .child(text(clock(g.duration)).font(ty::NUM_SMALL).color(p.muted));
                    let tail = chevron(&CHEVRON_RIGHT, p.faint);
                    draft_row(c, g, left, [lead, tail], odds(left.chance(g.after_draft), p), true)
                })),
        );
    }
    out
}

/// One game as its two drafts, with something between them. Opens the replay.
fn draft_row(c: &Ctx, g: &Game, left: Side, [lead, tail]: [El; 2], middle: El, outcome: bool) -> El {
    let p = &c.p;
    let half = |side: Side| {
        let won = g.info.winner == side;
        let picks = champions(c, g.champions(side), 30.0).opacity(if won || !outcome { 1.0 } else { 0.45 });
        let label = (won && outcome).then(|| text("Won").font(ty::LABEL_STRONG).color(p.text));
        let cell = row().grow(1.0).shrink().gap(12.0).items_center();
        if side == left {
            cell.justify_end().children(label).child(picks)
        } else {
            cell.child(picks).children(label)
        }
    };
    pressable(
        row()
            .key(format!("game-{}-{}", g.info.series, g.info.number))
            .w_full()
            .h(54.0)
            .px(14.0)
            .gap(14.0)
            .items_center()
            .radius(12.0),
        p,
        opens(&g.info, None),
    )
    .press_scale(1.0)
    .label(format!("Open game {}, {} against {}", g.info.number, g.info.blue, g.info.red))
    .child(el().w(EDGE).shrink_by(0.0).child(lead))
    .child(half(left))
    .child(row().w(176.0).shrink_by(0.0).justify_center().child(middle))
    .child(half(left.other()))
    .child(row().w(EDGE).shrink_by(0.0).justify_end().child(tail))
}

// ---------------------------------------------------------------------------------------------
// Worlds: big plays
// ---------------------------------------------------------------------------------------------

fn plays(c: &Ctx, worlds: &Worlds) -> El {
    let (pro, p) = (&c.s.proplay, &c.p);
    let filter = segments([(None, "All"), (Some("early"), "Early"), (Some("mid"), "Mid"), (Some("late"), "Late")].map(
        |(phase, label)| {
            segment("pro-phase", &format!("phase-{label}"), None, Some(label), pro.phase == phase, p, move |s: &mut State, tx: &mut Tx| {
                s.proplay.phase = phase;
                tx.instant();
            })
        },
    ));
    let mut swings: Vec<&Swing> = worlds
        .swings
        .iter()
        .filter(|s| pro.phase.is_none_or(|phase| s.phase == phase))
        .collect();
    swings.sort_by(|a, b| (b.after - b.before).total_cmp(&(a.after - a.before)));
    let rank = segments([(false, "Biggest change"), (true, "Biggest gap")].map(|(gap, label)| {
        segment("pro-drafts", &format!("drafts-{label}"), None, Some(label), pro.by_gap == gap, p, move |s: &mut State, tx: &mut Tx| {
            s.proplay.by_gap = gap;
            tx.instant();
        })
    }));
    let weight = |g: &Game| (g.after_draft - if pro.by_gap { 0.5 } else { g.before_draft }).abs();
    let mut drafts: Vec<&Game> = worlds.series.iter().flat_map(|s| &s.games).collect();
    drafts.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
    let draft_detail = if pro.by_gap {
        "The most one-sided games before they started, by power ranking and draft."
    } else {
        "How far the draft moved a team's chance to win, starting from the power rankings."
    };
    col()
        .key("plays")
        .w_full()
        .gap(34.0)
        .child(
            col()
                .w_full()
                .gap(14.0)
                .child(section("Biggest swings", "Fights that changed who was going to win.", Some(filter), p))
                .child(
                    el().w_full()
                        .equal_columns(3)
                        .gap(14.0)
                        .children(swings.into_iter().map(|s| swing_card(c, s))),
                ),
        )
        .child(
            col()
                .w_full()
                .gap(14.0)
                .child(section("Biggest comebacks", "The lowest a winning team's chance ever got.", None, p))
                .child(panel(p).padding(6.0).children(worlds.comebacks.iter().map(|b| comeback_row(c, b)))),
        )
        .child(
            col()
                .w_full()
                .gap(14.0)
                .child(section("Decided in champ select", draft_detail, Some(rank), p))
                .child(
                    panel(p)
                        .padding(6.0)
                        .children(drafts.into_iter().take(DRAFTS_SHOWN).map(|g| draft_ranked(c, g, pro.by_gap))),
                )
                .child(
                    text("Uses Coachless's draft model with the LoL Esports power rankings from 4 October 2026.")
                        .font(ty::SMALL)
                        .color(p.faint)
                        .wrap(),
                ),
        )
}

/// `2 kills, dragon, 1 death`.
fn takings(s: &Swing) -> String {
    let mut parts = Vec::new();
    if s.kills > 0 {
        parts.push(count(s.kills, "kill"));
    }
    parts.extend(s.objectives.iter().cloned());
    if s.deaths > 0 {
        parts.push(count(s.deaths, "death"));
    }
    parts.join(", ")
}

fn swing_card(c: &Ctx, s: &Swing) -> El {
    // The minutes around a play, so its size reads against what came before.
    const LEAD_MS: f32 = 240_000.0;
    const TAIL_MS: f32 = 60_000.0;
    let p = &c.p;
    let (team, foe) = (s.game.team(s.side), s.game.team(s.side.other()));
    let end = s.curve.last().map_or(0.0, |point| point[0]);
    let phase = match s.phase.as_str() {
        "early" => "Early game",
        "mid" => "Mid game",
        _ => "Late game",
    };
    let picture = graph_window(s, (s.start as f32 - LEAD_MS).max(0.0), (s.end as f32 + TAIL_MS).min(end));
    pressable(
        panel(p)
            .key(format!("swing-{}-{}-{}", s.game.series, s.game.number, s.start))
            .min_w(0.0)
            .padding(18.0)
            .gap(14.0),
        p,
        opens(&s.game, Some(s.start)),
    )
    .press_scale(0.985)
    .label(format!("{team} went from {} to {} against {foe}", percent(s.before), percent(s.after)))
    .child(
        row()
            .w_full()
            .gap(12.0)
            .items_center()
            .child(champion(c, s.champion, 40.0))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .gap(2.0)
                    .child(text(&s.player).font(ty::BODY_STRONG).color(p.text).truncate())
                    .child(text(champion_name(c, s.champion)).font(ty::LABEL).color(p.muted).truncate()),
            )
            .child(text(signed(s.after - s.before)).font(ty::TITLE).color(p.good)),
    )
    .child(labelled_graph(picture, &s.game, 84.0, p))
    .child(
        row()
            .w_full()
            .gap(10.0)
            .items_center()
            .child(logo(c, team, 20.0))
            .child(text(format!("vs {}", team_tag(foe))).font(ty::LABEL).color(p.text).shrink_by(0.0))
            .child(el().grow(1.0))
            .child(text(format!("{phase}, {}", clock(s.start))).font(ty::NUM_SMALL).color(p.muted)),
    )
    .child(
        row()
            .w_full()
            .gap(10.0)
            .items_center()
            .justify_between()
            .child(text(takings(s)).font(ty::LABEL).color(p.muted).truncate().help_when_truncated(takings(s)))
            .child(
                text(if s.game.winner == s.side { "Won the game" } else { "Lost the game" })
                    .font(ty::LABEL)
                    .color(p.muted)
                    .shrink_by(0.0),
            ),
    )
}

fn graph_window(s: &Swing, from: f32, to: f32) -> Graph {
    Graph {
        curve: s.curve.clone(),
        from,
        to,
        top: s.side,
        line: 2.0,
        band: Some([s.band_start.max(from), s.end as f32]),
        dots: vec![s.end as f32],
    }
}

fn comeback_row(c: &Ctx, b: &Comeback) -> El {
    let p = &c.p;
    let (winner, loser) = (b.game.team(b.game.winner), b.game.team(b.game.winner.other()));
    let picture = Graph {
        curve: b.curve.clone(),
        from: 0.0,
        to: b.curve.last().map_or(1.0, |point| point[0]),
        top: b.game.winner,
        line: 1.75,
        band: None,
        dots: vec![b.at as f32],
    };
    pressable(
        row()
            .key(format!("comeback-{}-{}", b.game.series, b.game.number))
            .w_full()
            .px(14.0)
            .py(12.0)
            .gap(18.0)
            .items_center()
            .radius(12.0),
        p,
        opens(&b.game, Some(b.at)),
    )
    .press_scale(1.0)
    .label(format!("{winner} beat {loser} from {}", percent(b.low)))
    .child(row().w(84.0).shrink_by(0.0).justify_end().child(text(percent(b.low)).font(ty::TITLE).color(p.text)))
    .child(logo(c, winner, 32.0))
    .child(
        col()
            .w(190.0)
            .shrink_by(0.0)
            .gap(3.0)
            .child(text(winner).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(winner))
            .child(
                text(format!("Beat {} from {}", team_tag(loser), clock(b.at)))
                    .font(ty::LABEL)
                    .color(p.muted),
            ),
    )
    .child(el().grow(1.0).shrink().child(labelled_graph(picture, &b.game, 62.0, p)))
}

fn draft_ranked(c: &Ctx, g: &Game, by_gap: bool) -> El {
    let p = &c.p;
    let team = |side: Side| text(team_tag(g.info.team(side))).font(ty::LABEL_STRONG).color(p.text);
    let lead = row().gap(9.0).items_center().child(logo(c, &g.info.blue, 24.0)).child(team(Side::Blue));
    let tail = row().gap(9.0).items_center().child(team(Side::Red)).child(logo(c, &g.info.red, 24.0));
    let middle = if by_gap {
        odds(g.after_draft, p)
    } else {
        // Told from the team the draft hurt.
        let side = if g.after_draft <= g.before_draft { Side::Blue } else { Side::Red };
        let (before, after) = (side.chance(g.before_draft), side.chance(g.after_draft));
        col()
            .items_center()
            .gap(2.0)
            .child(
                text(format!("{} {}", team_tag(g.info.team(side)), signed(after - before)))
                    .font(ty::NUM)
                    .color(p.bad),
            )
            .child(text(format!("{} to {}", percent(before), percent(after))).font(ty::NUM_SMALL).color(p.muted))
    };
    draft_row(c, g, Side::Blue, [lead, tail], middle, by_gap)
}

// ---------------------------------------------------------------------------------------------
// Worlds: best players
// ---------------------------------------------------------------------------------------------

fn best_players(c: &Ctx, worlds: &Worlds) -> El {
    let p = &c.p;
    const ROLE: f32 = 110.0;
    const RECORD: f32 = 90.0;
    const GAMES: f32 = 70.0;
    const IMPACT: f32 = 90.0;
    let bar = if c.compact() { 120.0 } else { 220.0 };
    let top = worlds.players.iter().map(|x| x.impact).fold(0.001, f32::max);
    let head = row()
        .w_full()
        .h(36.0)
        .px(14.0)
        .gap(16.0)
        .items_center()
        .child(el().w(20.0).shrink_by(0.0))
        .child(el().grow(1.0).child(text("Player").font(ty::LABEL).color(p.muted)))
        .child(el().w(ROLE).shrink_by(0.0).child(text("Role").font(ty::LABEL).color(p.muted)))
        .child(number_head("Games", GAMES, p))
        .child(number_head("Won\u{2013}lost", RECORD, p))
        .child(number_head("Per game", IMPACT, p))
        .child(el().w(bar).shrink_by(0.0));
    let rows = worlds.players.iter().enumerate().map(|(i, x)| {
        row()
            .key(format!("star-{}", x.name))
            .w_full()
            .h(58.0)
            .px(14.0)
            .gap(16.0)
            .items_center()
            .child(el().w(20.0).shrink_by(0.0).child(text((i + 1).to_string()).font(ty::NUM_SMALL).color(p.faint)))
            .child(
                row()
                    .grow(1.0)
                    .shrink()
                    .gap(12.0)
                    .items_center()
                    .child(champion(c, x.champion, 38.0))
                    .child(
                        col()
                            .shrink()
                            .gap(2.0)
                            .child(text(&x.name).font(ty::BODY_STRONG).color(p.text).truncate())
                            .child(text(&x.team).font(ty::LABEL).color(p.muted).truncate().help_when_truncated(&x.team)),
                    )
                    .child(el().grow(1.0))
                    .child(logo(c, &x.team, 24.0)),
            )
            .child(
                row()
                    .w(ROLE)
                    .shrink_by(0.0)
                    .gap(7.0)
                    .items_center()
                    .child(role_icon_el(x.role, 14.0, p.faint))
                    .child(text(x.role.label()).font(ty::LABEL).color(p.muted)),
            )
            .child(number(x.games.to_string(), GAMES, p.muted))
            .child(number(format!("{}\u{2013}{}", x.wins, x.losses), RECORD, p.muted))
            .child(number(signed(x.impact), IMPACT, p.text))
            .child(
                el().w(bar)
                    .shrink_by(0.0)
                    .child(el().size((bar * x.impact / top).max(2.0), 6.0).radius(3.0).fill(p.good)),
            )
    });
    col()
        .key("best-players")
        .w_full()
        .gap(14.0)
        .child(section(
            "Who moved games the most",
            "Win probability a player added in an average game, with at least 5 played. Each kill and objective is shared between everyone who took part.",
            None,
            p,
        ))
        .child(panel(p).padding(6.0).child(head).children(rows))
}

// ---------------------------------------------------------------------------------------------
// One game
// ---------------------------------------------------------------------------------------------

fn game_page(c: &Ctx, g: &OpenGame) -> El {
    let p = &c.p;
    let series = c.s.proplay.worlds.as_ref().and_then(|w| w.series.iter().find(|s| s.id == g.series));
    let others = series.filter(|s| s.games.len() > 1).map(|s| {
        segments(s.games.iter().map(|other| {
            let n = other.info.number;
            segment("pro-game", &format!("number-{n}"), None, Some(&format!("Game {n}")), n == g.number, p, opens(&other.info, None))
        }))
    });
    let vod = g.replay.as_ref().and_then(|r| r.vod.clone());
    let bar = row()
        .w_full()
        .h(36.0)
        .items_center()
        .child(quiet_button("back", Some(chevron(&CHEVRON_LEFT, p.muted)), "All matches", p, close_game))
        .child(el().grow(1.0))
        .child(
            row()
                .gap(10.0)
                .items_center()
                .children(others)
                .children(vod.map(|url| {
                    button("vod", Some(&PLAY), "Watch the video", p, move |s: &mut State, tx: &mut Tx| browse(s, &url, tx))
                })),
        );
    let body = col().w_full().pt(TITLEBAR_H + 18.0).pb(48.0).gap(26.0).child(bar);
    let content = match (&g.replay, unavailable(c, g.error.as_deref())) {
        (_, Some(message)) => message,
        (Some(r), None) => return replay_page(c, g, r, body),
        (None, None) => loading("Loading the game", "Fetching the replay from Coachless.", p),
    };
    c.page(body.child(content))
}

fn replay_page(c: &Ctx, g: &OpenGame, r: &Replay, body: El) -> El {
    let side_w = if c.compact() { 300.0 } else { 340.0 };
    let frame = r.frame_at(g.at);
    let key = c.s.dd.as_ref().map(|dd| dd.champ_key(r.best_champion)).unwrap_or_default();
    let middle = row()
        .w_full()
        .gap(14.0)
        .items_start()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(14.0)
                .child(scoreboard(c, r, frame, g.at, Side::Blue))
                .child(scoreboard(c, r, frame, g.at, Side::Red)),
        )
        .child(
            col()
                .w(side_w)
                .shrink_by(0.0)
                .gap(14.0)
                .child(map(c, r, frame, side_w))
                .child(moments(c, g, r)),
        );
    let content = body
        .child(versus(c, r))
        .child(col().w_full().gap(14.0).child(chart(c, g, r)).child(middle).child(play_by_play(c, g, r)))
        .child(draft(c, r));
    col().w_full().child(c.splash(&key, 420.0, 0.42)).child(c.page(content))
}

fn versus(c: &Ctx, r: &Replay) -> El {
    let p = &c.p;
    let team = |side: Side| {
        let name = r.info.team(side);
        let won = r.info.winner == side;
        let place = if side == Side::Blue { "Blue side" } else { "Red side" };
        let result = row()
            .gap(8.0)
            .child(text(place).font(ty::LABEL_STRONG).color(side_color(side, p)))
            .child(text(if won { "Won" } else { "Lost" }).font(ty::LABEL_STRONG).color(if won { p.text } else { p.muted }));
        let words = col()
            .shrink()
            .gap(4.0)
            .child(text(name).font(ty::TITLE).color(p.text).truncate().help_when_truncated(name))
            .child(result);
        let cell = row().grow(1.0).shrink().gap(18.0).items_center();
        if side == Side::Blue {
            cell.justify_end().child(words.items_end()).child(logo(c, name, 56.0))
        } else {
            cell.child(logo(c, name, 56.0)).child(words)
        }
    };
    let facts = col()
        .w(150.0)
        .shrink_by(0.0)
        .items_center()
        .gap(3.0)
        .child(text(clock(r.duration)).font(ty::FIGURE).color(p.text))
        .child(
            text(format!("Game {}, best of {}", r.info.number, r.best_of))
                .font(ty::LABEL)
                .color(p.muted),
        )
        .child(text(short_date(r.started)).font(ty::LABEL).color(p.muted));
    let best = row()
        .w_full()
        .gap(10.0)
        .items_center()
        .justify_center()
        .child(champion(c, r.best_champion, 26.0))
        .child(
            text(format!(
                "{} on {} made the biggest difference, {}",
                r.best_player,
                champion_name(c, r.best_champion),
                signed(r.best_impact)
            ))
            .font(ty::BODY)
            .color(p.text)
            .truncate(),
        );
    col()
        .w_full()
        .gap(20.0)
        .child(row().w_full().gap(20.0).items_center().child(team(Side::Blue)).child(facts).child(team(Side::Red)))
        .child(best)
}

fn chart(c: &Ctx, g: &OpenGame, r: &Replay) -> El {
    const AXIS: f32 = 46.0;
    const MARK: f32 = 20.0;
    let p = &c.p;
    let h = if c.h < 760.0 { 190.0 } else { 240.0 };
    // The panel's padding and the labels beside the plot.
    let w = c.content_w() - 40.0 - AXIS;
    let x = |t: i64| t as f32 / r.duration as f32 * w;
    let y = |blue: f32| GRAPH_PAD + (1.0 - blue) * (h - 2.0 * GRAPH_PAD);
    let blue = sample(&r.curve, g.at as f32);
    let ahead = if blue >= 0.5 { Side::Blue } else { Side::Red };
    let current = g
        .moment
        .or_else(|| r.moments.iter().position(|m| m.start <= g.at && g.at < m.end))
        .and_then(|i| r.moments.get(i));

    let now = row()
        .gap(10.0)
        .items_center()
        .child(text(clock(g.at)).font(ty::NUM).color(p.muted))
        .child(logo(c, r.info.team(ahead), 20.0))
        .child(
            text(format!("{} {}", team_tag(r.info.team(ahead)), percent(ahead.chance(blue))))
                .font(ty::HEADING)
                .color(side_color(ahead, p)),
        );
    let head = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(heading("Chance to win", p))
        .child(now);

    let axis = |label: &str| text(label).font(ty::NUM_SMALL).color(p.faint);
    let scale = el()
        .size(AXIS, h)
        .shrink_by(0.0)
        .child(el().pin(Some(0.0), Some(0.0), None, None).child(axis("100%")))
        .child(row().absolute(0.0, h / 2.0 - 9.0).h(18.0).items_center().child(axis("50%")))
        .child(el().pin(Some(0.0), None, None, Some(0.0)).child(axis("100%")));
    let leading = |side: Side| {
        text(format!("{} ahead", team_tag(r.info.team(side))))
            .font(ty::LABEL_STRONG)
            .color(side_color(side, p))
    };
    let marks = spread(r.moments.iter().map(|m| x(m.end)).collect(), MARK + 4.0, w);
    let plot = el()
        .key("win-chart")
        .size(w, h)
        .shrink_by(0.0)
        .cursor(Cursor::Pointer)
        .focus_ring(2.0, 2.0, p.text)
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| {
            if d.phase == Phase::Up {
                return;
            }
            let duration = s.proplay.game.as_ref().and_then(|g| g.replay.as_ref()).map_or(0, |r| r.duration);
            let share = (d.x / d.w.max(1.0)).clamp(0.0, 1.0);
            seek(s, (f64::from(share) * duration as f64) as i64, None);
            tx.instant();
        })
        .on_step(step_frame)
        .role("slider")
        .range_value(g.at as f64, 0.0, r.duration as f64)
        .label(format!(
            "Game time. {}, {} has a {} chance to win.",
            clock(g.at),
            r.info.team(ahead),
            percent(ahead.chance(blue))
        ))
        .child(
            graph(
                Graph {
                    curve: r.curve.clone(),
                    from: 0.0,
                    to: r.duration as f32,
                    top: Side::Blue,
                    line: 2.25,
                    band: current.map(|m| [m.start as f32, m.end as f32]),
                    dots: Vec::new(),
                },
                p,
            )
            .absolute(0.0, 0.0)
            .size(w, h)
            .inert(),
        )
        .child(el().pin(Some(10.0), Some(6.0), None, None).inert().child(leading(Side::Blue)))
        .child(el().pin(Some(10.0), None, None, Some(6.0)).inert().child(leading(Side::Red)))
        .child(el().key("playhead").absolute(x(g.at) - 0.75, 0.0).size(1.5, h).fill(p.text).inert())
        .children(r.moments.iter().zip(marks).enumerate().map(|(i, (m, left))| {
            let color = side_color(m.side, p);
            let at = m.end;
            pressable(
                el().key(format!("mark-{i}"))
                    .absolute(left - MARK / 2.0, y(m.after).clamp(MARK / 2.0, h - MARK / 2.0) - MARK / 2.0)
                    .size(MARK, MARK)
                    .radius(MARK / 2.0)
                    .center()
                    .fill(p.bg)
                    .border(1.5, color),
                p,
                move |s: &mut State, tx: &mut Tx| {
                    seek(s, at, Some(i));
                    tx.instant();
                },
            )
            .label(moment_label(m.label.as_str(), at, m.gain, r.info.team(m.side)))
            .help(moment_label(m.label.as_str(), at, m.gain, r.info.team(m.side)))
            .child(text((i + 1).to_string()).font(ty::NUM_SMALL).color(p.text))
        }));
    let ticks = el().w(w).h(16.0).ml(AXIS).children(time_ticks(r.duration, w).into_iter().map(|t| {
        row()
            .absolute(x(t) - 24.0, 0.0)
            .w(48.0)
            .justify_center()
            .child(text(clock(t)).font(ty::NUM_SMALL).color(p.faint))
    }));
    panel(p)
        .gap(14.0)
        .child(head)
        .child(col().w_full().gap(6.0).child(row().child(scale).child(plot)).child(ticks))
        .child(transport(g, r, p))
}

fn moment_label(label: &str, at: i64, gain: f32, team: &str) -> String {
    format!("{label} at {}, {} for {team}", clock(at), signed(gain))
}

fn transport(g: &OpenGame, r: &Replay, p: &Palette) -> El {
    let playing = g.playing.is_some();
    let speeds = segments(SPEEDS.map(|speed| {
        segment("pro-speed", &format!("speed-{speed}"), None, Some(&format!("{speed}\u{d7}")), g.speed == speed, p, move |s: &mut State, tx: &mut Tx| {
            if let Some(g) = &mut s.proplay.game {
                g.speed = speed;
            }
            tx.instant();
        })
    }));
    row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(icon_button("previous", &PREVIOUS, "Previous event", p, |s: &mut State, tx: &mut Tx| step_event(s, false, tx)))
        .child(button(
            "play",
            Some(if playing { &PAUSE } else { &PLAY }),
            if playing { "Pause" } else { "Play" },
            p,
            toggle_play,
        ))
        .child(icon_button("next", &NEXT, "Next event", p, |s: &mut State, tx: &mut Tx| step_event(s, true, tx)))
        .child(
            row()
                .pl(8.0)
                .gap(5.0)
                .child(text(clock(g.at)).font(ty::NUM).color(p.text))
                .child(text(format!("of {}", clock(r.duration))).font(ty::NUM).color(p.muted)),
        )
        .child(el().grow(1.0))
        .child(speeds)
}

/// One team's players as they stood at the chosen time.
fn scoreboard(c: &Ctx, r: &Replay, frame: &Frame, at: i64, side: Side) -> El {
    const SCORE: f32 = 78.0;
    const CS: f32 = 36.0;
    const GOLD: f32 = 50.0;
    const ITEMS: f32 = 159.0;
    const IMPACT: f32 = 60.0;
    const TREND: f32 = 96.0;
    let p = &c.p;
    let wide = !c.compact();
    let team = r.info.team(side);
    let totals = frame.totals(side);
    let gold = |n: i64| format!("{:.1}k", n as f64 / 1000.0);
    let fact = |value: String, label: &str| {
        row()
            .gap(4.0)
            .shrink_by(0.0)
            .items_baseline()
            .child(text(value).font(ty::NUM).color(p.text))
            .child(text(label).font(ty::LABEL).color(p.muted))
    };
    let counted = |n: i64, one: &str| {
        let label = if n == 1 { one.to_string() } else { format!("{one}s") };
        fact(n.to_string(), &label)
    };
    let head = row()
        .w_full()
        .gap(14.0)
        .items_center()
        .child(
            row()
                .grow(1.0)
                .shrink()
                .gap(9.0)
                .items_center()
                .child(logo(c, team, 24.0))
                .child(text(team_tag(team)).font(ty::HEADING).color(side_color(side, p)).truncate()),
        )
        .child(counted(totals.kills, "kill"))
        .child(counted(totals.towers, "tower"))
        .child(counted(totals.dragons, "dragon"))
        .child(counted(totals.barons, "baron"))
        .child(counted(totals.grubs, "grub"))
        .child(fact(gold(totals.gold), "gold"));
    let columns = row()
        .w_full()
        .h(24.0)
        .gap(12.0)
        .items_center()
        .child(el().grow(1.0).child(text("Player").font(ty::LABEL).color(p.muted)))
        .child(number_head("K / D / A", SCORE, p))
        .child(number_head("CS", CS, p))
        .children(wide.then(|| number_head("Gold", GOLD, p)))
        .child(el().w(ITEMS).shrink_by(0.0).child(text("Items").font(ty::LABEL).color(p.muted)))
        .children(wide.then(|| el().w(TREND).shrink_by(0.0)))
        .child(number_head("Impact", IMPACT, p).help(
            "Win probability this player has added so far. Each kill and objective is shared between everyone who took part.",
        ));
    let rows = r.players.iter().zip(&frame.players).filter(|(x, _)| x.side == side).map(|(x, now)| {
        let status = match now.respawn {
            Some(back) => format!("Back in {}s", ((back - at) as f32 / 1000.0).round().max(0.0)),
            None => format!("Level {}", now.level),
        };
        row()
            .key(format!("player-{}", x.name))
            .w_full()
            .h(44.0)
            .gap(12.0)
            .items_center()
            .child(
                row()
                    .grow(1.0)
                    .shrink()
                    .gap(10.0)
                    .items_center()
                    .child(champion(c, x.champion, 32.0).opacity(if now.respawn.is_some() { 0.35 } else { 1.0 }))
                    .child(
                        col()
                            .shrink()
                            .gap(1.0)
                            .child(
                                row()
                                    .gap(6.0)
                                    .items_center()
                                    .child(text(&x.name).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(&x.name))
                                    .child(role_icon_el(x.role, 11.0, p.faint).help(x.role.label())),
                            )
                            .child(text(status).font(ty::NUM_SMALL).color(p.muted).truncate()),
                    ),
            )
            .child(number(format!("{} / {} / {}", now.kills, now.deaths, now.assists), SCORE, p.text))
            .child(number(now.cs.to_string(), CS, p.muted))
            .children(wide.then(|| number(gold(now.gold), GOLD, p.muted)))
            .child(row().w(ITEMS).shrink_by(0.0).gap(3.0).children(now.items.iter().map(|&id| item(c, id, 24.0))))
            .children(wide.then(|| impact_line(&x.impact, r.duration, p).size(TREND, 28.0).shrink_by(0.0)))
            .child(number(signed(now.impact), IMPACT, p.text))
    });
    panel(p)
        .key(if side == Side::Blue { "blue-board" } else { "red-board" })
        .gap(10.0)
        .child(head)
        .child(col().w_full().child(columns).children(rows))
}

/// A player's impact over the whole game, around a line at zero.
fn impact_line(impact: &Curve, duration: i64, p: &Palette) -> El {
    let curve = impact.clone();
    let color = p.muted;
    let top = curve.iter().map(|point| point[1].abs()).fold(0.1, f32::max);
    canvas_with(move |[w, h], _| {
        let mid = h / 2.0;
        let points: Vec<[f32; 2]> = curve
            .iter()
            .map(|[t, v]| [t / duration as f32 * w, mid - v / top * (mid - 2.0)])
            .collect();
        Shape::new()
            .rect([0.0, mid - 0.5, w, 1.0], Color::srgba(0xFFFFFF1F))
            .stroke(points, 1.5, color)
    })
    .label("Impact over the game")
}

/// Pushes overlapping map tokens apart, keeping each inside a map `size` points wide.
fn separate(mut at: Vec<[f32; 2]>, gap: f32, size: f32) -> Vec<[f32; 2]> {
    for _ in 0..40 {
        let mut moved = false;
        for i in 0..at.len() {
            for j in i + 1..at.len() {
                let (dx, dy) = (at[j][0] - at[i][0], at[j][1] - at[i][1]);
                let far = dx.hypot(dy);
                if far >= gap {
                    continue;
                }
                // Two players on the same spot part sideways.
                let (ux, uy) = if far < 0.01 { (1.0, 0.0) } else { (dx / far, dy / far) };
                let push = (gap - far) / 2.0 + 0.01;
                at[i] = [at[i][0] - ux * push, at[i][1] - uy * push];
                at[j] = [at[j][0] + ux * push, at[j][1] + uy * push];
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    let inside = |v: f32| v.clamp(gap / 2.0, size - gap / 2.0);
    at.into_iter().map(|[x, y]| [inside(x), inside(y)]).collect()
}

fn map(c: &Ctx, r: &Replay, frame: &Frame, size: f32) -> El {
    const TOKEN: f32 = 26.0;
    let p = &c.p;
    let places = frame.players.iter().map(|x| [x.place[0] * size, (1.0 - x.place[1]) * size]).collect();
    let mut ground = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).opacity(0.38);
    if let Some(px) = ready_pixels(&c.s.assets.coachless_image(&format!("{COACHLESS_CDN}extra/map.png"))) {
        ground = ground.pixels_fit(px, SurfaceFit::Fill);
    }
    el().key("map")
        .size(size, size)
        .radius(18.0)
        .continuous_corners()
        .clip_rounded(18.0)
        .fill(p.panel)
        .label("Where every player is")
        .child(ground)
        .children(separate(places, TOKEN + 2.0, size).into_iter().enumerate().map(|(i, [x, y])| {
            let player = &r.players[i];
            el().key(format!("token-{i}"))
                .absolute(x - TOKEN / 2.0, y - TOKEN / 2.0)
                .size(TOKEN, TOKEN)
                .radius(8.0)
                .center()
                .fill(p.bg)
                .border(2.0, side_color(player.side, p))
                .opacity(if frame.players[i].respawn.is_some() { 0.35 } else { 1.0 })
                .help(format!("{} on {}", player.name, champion_name(c, player.champion)))
                // The token's own tooltip names the player as well.
                .child(champion(c, player.champion, TOKEN - 5.0).inert())
        }))
}

fn moments(c: &Ctx, g: &OpenGame, r: &Replay) -> El {
    let p = &c.p;
    if r.moments.is_empty() {
        return panel(p)
            .gap(6.0)
            .child(heading("Key moments", p))
            .child(text("Nothing in this game stood out.").font(ty::BODY).color(p.muted));
    }
    panel(p).padding(12.0).gap(6.0).child(el().px(8.0).pt(8.0).child(heading("Key moments", p))).child(
        col().w_full().children(r.moments.iter().enumerate().map(|(i, m)| {
            let on = g.moment == Some(i);
            let (color, team) = (side_color(m.side, p), r.info.team(m.side));
            let start = m.start;
            pressable(
                row()
                    .key(format!("moment-{i}"))
                    .w_full()
                    .h(48.0)
                    .px(8.0)
                    .gap(11.0)
                    .items_center()
                    .radius(11.0)
                    .fill(if on { p.raised } else { Color::TRANSPARENT }),
                p,
                move |s: &mut State, tx: &mut Tx| {
                    seek(s, start, Some(i));
                    tx.instant();
                },
            )
            .press_scale(1.0)
            .checked(on)
            .label(moment_label(&m.label, m.start, m.gain, team))
            .child(
                el().size(20.0, 20.0)
                    .shrink_by(0.0)
                    .radius(10.0)
                    .center()
                    .border(1.5, color)
                    .child(text((i + 1).to_string()).font(ty::NUM_SMALL).color(p.text)),
            )
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .gap(1.0)
                    .child(text(&m.label).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(&m.label))
                    .child(text(clock(m.start)).font(ty::NUM_SMALL).color(p.muted)),
            )
            .child(
                col()
                    .shrink_by(0.0)
                    .items_end()
                    .gap(1.0)
                    .child(text(signed(m.gain)).font(ty::NUM).color(color))
                    .child(text(team_tag(team)).font(ty::SMALL).color(p.muted)),
            )
        })),
    )
}

fn listed(e: &Event, feed: Feed, r: &Replay) -> bool {
    match feed {
        Feed::All => true,
        Feed::Kills => matches!(e.act, Act::Kill { .. }),
        Feed::Objectives => matches!(e.act, Act::Objective(_)),
        Feed::Items => matches!(e.act, Act::Item { .. }),
        Feed::Moments => e.gain.is_some() && r.moments.iter().any(|m| m.start <= e.at && e.at <= m.end),
    }
}

fn play_by_play(c: &Ctx, g: &OpenGame, r: &Replay) -> El {
    let p = &c.p;
    let filter = segments(
        [
            (Feed::All, "All"),
            (Feed::Kills, "Kills"),
            (Feed::Objectives, "Objectives"),
            (Feed::Items, "Items"),
            (Feed::Moments, "Key moments"),
        ]
        .map(|(feed, label)| {
            segment("pro-feed", &format!("feed-{label}"), None, Some(label), g.feed == feed, p, move |s: &mut State, tx: &mut Tx| {
                if let Some(g) = &mut s.proplay.game {
                    g.feed = feed;
                }
                tx.instant();
                tx.scroll_to_instant("feed", 0.0, 0.0);
            })
        }),
    );
    let events: Vec<(usize, &Event)> =
        r.events.iter().enumerate().filter(|(_, e)| listed(e, g.feed, r)).collect();
    let current = events.iter().rev().find(|(_, e)| e.at <= g.at + NEAR_MS).map(|(i, _)| *i);
    let list = if events.is_empty() {
        row().w_full().py(24.0).justify_center().child(text("Nothing to list.").font(ty::BODY).color(p.muted))
    } else {
        col()
            .key("feed")
            .w_full()
            .h(400.0)
            .scroll(ScrollSpec { stick_bottom: false })
            .child(col().w_full().children(events.iter().map(|&(i, e)| event_row(c, r, e, i, g.at, current == Some(i)))))
    };
    panel(p)
        .padding(12.0)
        .gap(12.0)
        .child(
            el().w_full().px(8.0).pt(8.0).child(section(
                "Play by play",
                "Press a line to go to that moment.",
                Some(filter),
                p,
            )),
        )
        .child(list)
}

/// Event `i` of the game, with the graph at `now`.
fn event_row(c: &Ctx, r: &Replay, e: &Event, i: usize, now: i64, current: bool) -> El {
    let p = &c.p;
    let at = e.at;
    let name = |player: usize| text(&r.players[player].name).font(ty::BODY_STRONG).color(p.text);
    let face = |player: usize| champion(c, r.players[player].champion, 24.0);
    let word = |s: String| text(s).font(ty::BODY).color(p.muted);
    let team = r.info.team(e.side);
    let own_team = || [logo(c, team, 22.0), text(team_tag(team)).font(ty::BODY_STRONG).color(p.text)];
    let story: Vec<El> = match &e.act {
        Act::Kill { killer, victim, assists } => {
            let mut parts = match killer {
                Some(k) => vec![face(*k), name(*k), word("killed".into())],
                None => own_team().into_iter().chain([word("executed".into())]).collect(),
            };
            parts.extend([face(*victim), name(*victim)]);
            if *assists > 0 {
                parts.push(word(format!("with {}", count(*assists as i64, "assist"))));
            }
            parts
        }
        Act::Objective(what) => {
            let verb = if what.ends_with("tower") || what.ends_with("inhibitor") { "destroyed" } else { "took" };
            own_team()
                .into_iter()
                .chain([word(format!("{verb} the")), text(what.to_lowercase()).font(ty::BODY_STRONG).color(p.text)])
                .collect()
        }
        Act::Item { player, item: id } => {
            let bought = c.s.dd.as_ref().map(|dd| dd.item_name(*id)).unwrap_or_default();
            vec![face(*player), name(*player), word("finished".into()), item(c, *id, 24.0), word(bought)]
        }
    };
    let shares: Vec<String> = e
        .shares
        .iter()
        .map(|(player, share)| format!("{} {}", r.players[*player].name, signed(*share)))
        .collect();
    let line = pressable(
        row()
            .key(format!("event-{i}"))
            .w_full()
            .h(40.0)
            .px(8.0)
            .gap(12.0)
            .items_center()
            .radius(10.0)
            .fill(if current { p.raised } else { Color::TRANSPARENT })
            .opacity(if at > now + NEAR_MS { 0.5 } else { 1.0 }),
        p,
        move |s: &mut State, tx: &mut Tx| {
            seek(s, at, None);
            tx.instant();
        },
    )
    .press_scale(1.0)
    .child(number(clock(at), 40.0, p.muted))
    .child(el().size(3.0, 18.0).shrink_by(0.0).radius(1.5).fill(side_color(e.side, p)))
    .child(row().grow(1.0).shrink().gap(8.0).items_center().children(story))
    .children(e.gain.map(|(side, gain)| {
        row()
            .shrink_by(0.0)
            .gap(8.0)
            .items_baseline()
            .child(text(team_tag(r.info.team(side))).font(ty::LABEL).color(p.muted))
            .child(number(signed(gain), 58.0, side_color(side, p)))
    }));
    if shares.is_empty() { line } else { line.help(shares.join(", ")) }
}

fn draft(c: &Ctx, r: &Replay) -> El {
    let p = &c.p;
    let side = |side: Side| {
        let team = r.info.team(side);
        let bans = r.bans.iter().filter(|(s, _)| *s == side).map(|&(_, id)| champion(c, id, 26.0).opacity(0.45));
        let picks = r.picks.iter().filter(|x| x.side == side).map(|x| {
            let player = x.player.map(|i| &r.players[i]);
            row()
                .key(format!("pick-{}", x.number))
                .w_full()
                .h(48.0)
                .gap(12.0)
                .items_center()
                .child(
                    el().w(48.0)
                        .shrink_by(0.0)
                        .child(text(format!("Pick {}", x.number)).font(ty::NUM_SMALL).color(p.faint)),
                )
                .child(champion(c, x.champion, 34.0))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .gap(1.0)
                        .child(text(champion_name(c, x.champion)).font(ty::BODY_STRONG).color(p.text).truncate())
                        .children(player.map(|x| {
                            row()
                                .gap(6.0)
                                .items_center()
                                .child(role_icon_el(x.role, 11.0, p.faint))
                                .child(text(&x.name).font(ty::LABEL).color(p.muted).truncate())
                        })),
                )
                .child(number(signed(x.gain), 60.0, p.text))
        });
        panel(p)
            .min_w(0.0)
            .gap(14.0)
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .items_center()
                    .child(logo(c, team, 26.0))
                    .child(text(team).font(ty::HEADING).color(side_color(side, p)).truncate().help_when_truncated(team).grow(1.0))
                    .child(
                        text(format!(
                            "{} to {}",
                            percent(side.chance(r.before_draft)),
                            percent(side.chance(r.after_draft))
                        ))
                        .font(ty::NUM)
                        .color(p.text)
                        .shrink_by(0.0),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .items_center()
                    .child(el().w(54.0).shrink_by(0.0).child(text("Bans").font(ty::LABEL).color(p.muted)))
                    .children(bans),
            )
            .child(col().w_full().children(picks))
    };
    col()
        .w_full()
        .gap(14.0)
        .child(section(
            "Draft",
            "How each pick moved its team's chance to win, from the power rankings to the start of the game.",
            None,
            p,
        ))
        .child(
            el().w_full()
                .equal_columns(2)
                .gap(14.0)
                .items_start()
                .child(side(Side::Blue))
                .child(side(Side::Red)),
        )
}

// ---------------------------------------------------------------------------------------------
// Ladder
// ---------------------------------------------------------------------------------------------

const PLACE: f32 = 26.0;
const REGION: f32 = 44.0;
const RANK: f32 = 136.0;
const TREND: f32 = 96.0;
const RECORD: f32 = 64.0;
const WINRATE: f32 = 58.0;
const PER_GAME: f32 = 66.0;
const CHAMPIONS: f32 = 90.0;
const STREAM: f32 = 32.0;

fn ladder_page(c: &Ctx) -> El {
    let (pro, p) = (&c.s.proplay, &c.p);
    let wide = !c.compact();
    let mut regions: Vec<i64> = pro.ladder.iter().map(|e| e.region).collect();
    regions.sort_unstable();
    regions.dedup();
    let choices = std::iter::once((None, "All")).chain(regions.into_iter().map(|r| (Some(r), region_label(r))));
    let filter = segments(choices.map(|(region, label)| {
        segment("pro-region", &format!("region-{label}"), None, Some(label), pro.region == region, p, move |s: &mut State, tx: &mut Tx| {
            s.proplay.region = region;
            tx.instant();
        })
    }));
    let shown: Vec<&Entrant> =
        pro.ladder.iter().filter(|e| pro.region.is_none_or(|region| e.region == region)).collect();
    let bar = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(filter)
        .child(text(count(shown.len() as i64, "player")).font(ty::LABEL).color(p.muted));
    let label = |s: &str, w: f32| el().w(w).shrink_by(0.0).child(text(s).font(ty::LABEL).color(p.muted));
    let head = row()
        .w_full()
        .h(36.0)
        .px(14.0)
        .gap(12.0)
        .items_center()
        .child(el().w(PLACE).shrink_by(0.0))
        .child(el().grow(1.0).child(text("Player").font(ty::LABEL).color(p.muted)))
        .child(label("Region", REGION))
        .child(
            row()
                .w(RANK)
                .shrink_by(0.0)
                .justify_between()
                .child(text("Rank").font(ty::LABEL).color(p.muted))
                .child(text("LP").font(ty::LABEL).color(p.muted)),
        )
        .child(label("LP trend", TREND))
        .child(number_head("Record", RECORD, p))
        .child(number_head("Won", WINRATE, p))
        .children(wide.then(|| number_head("LP a win", PER_GAME, p)))
        .children(wide.then(|| number_head("LP a loss", PER_GAME, p)))
        .child(label("Most played", CHAMPIONS))
        .child(el().w(STREAM).shrink_by(0.0));
    let rows = shown.into_iter().map(|e| {
        let details = pro.player.as_ref().filter(|open| open.puuid == e.puuid);
        col()
            .key(format!("entrant-{}", e.puuid))
            .w_full()
            .child(entrant_row(c, e, details.is_some(), wide))
            .children(details.map(|open| entrant_details(c, e, open)))
    });
    col()
        .key("ladder")
        .w_full()
        .gap(16.0)
        .child(bar)
        .child(panel(p).padding(6.0).child(head).children(rows))
}

fn points(value: f64) -> String {
    let sign = if value < 0.0 { "\u{2212}" } else { "+" };
    format!("{sign}{:.1}", value.abs())
}

fn entrant_row(c: &Ctx, e: &Entrant, open: bool, wide: bool) -> El {
    let p = &c.p;
    let puuid = e.puuid.clone();
    let played = e.wins + e.losses;
    let winrate = if played > 0 { format!("{:.1}%", e.wins as f64 / played as f64 * 100.0) } else { "\u{2013}".into() };
    let status = match (e.live, e.in_game) {
        (true, _) => Some("Live"),
        (_, true) => Some("In game"),
        _ => None,
    };
    pressable(
        row().key("line").w_full().h(56.0).px(14.0).gap(12.0).items_center().radius(12.0),
        p,
        move |s: &mut State, tx: &mut Tx| {
            toggle_player(s, &puuid);
            tx.instant();
        },
    )
    .press_scale(1.0)
    .expanded(open)
    .label(format!("{}, place {}, {} LP", e.name, e.place, e.lp))
    .child(el().w(PLACE).shrink_by(0.0).child(text(e.place.to_string()).font(ty::NUM).color(p.muted)))
    .child(
        row()
            .grow(1.0)
            .shrink()
            .gap(12.0)
            .items_center()
            .child(remote(c, c.s.assets.coachless_image(&e.picture), &e.name, 36.0, true))
            .child(
                col()
                    .shrink()
                    .gap(2.0)
                    .child(text(&e.name).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(&e.name))
                    .child(text(status.unwrap_or(&e.riot_id)).font(ty::SMALL).color(if status.is_some() { p.text } else { p.muted }).truncate()),
            ),
    )
    .child(el().w(REGION).shrink_by(0.0).child(text(region_label(e.region)).font(ty::LABEL).color(p.muted)))
    .child(
        row()
            .w(RANK)
            .shrink_by(0.0)
            .items_baseline()
            .justify_between()
            .child(text(rank_label(e.tier, e.division)).font(ty::LABEL).color(p.muted))
            .child(text(e.lp.to_string()).font(ty::NUM).color(p.text)),
    )
    .child(lp_trend(e, p).size(TREND, 30.0).shrink_by(0.0))
    .child(number(format!("{}\u{2013}{}", e.wins, e.losses), RECORD, p.text))
    .child(number(winrate, WINRATE, p.text))
    .children(wide.then(|| number(points(e.lp_per_win), PER_GAME, p.muted)))
    .children(wide.then(|| number(points(e.lp_per_loss), PER_GAME, p.muted)))
    .child(row().w(CHAMPIONS).shrink_by(0.0).gap(4.0).children(e.champions.iter().take(3).map(|&(id, wins, losses)| {
        champion(c, id, 27.0).help(format!(
            "{}, {} and {}",
            champion_name(c, id),
            count(wins, "win"),
            if losses == 1 { "1 loss".into() } else { format!("{losses} losses") }
        ))
    })))
    .child(el().w(STREAM).shrink_by(0.0).children(e.twitch.clone().map(|url| {
        icon_button("stream", &PLAY, "Open the stream on Twitch", p, move |s: &mut State, tx: &mut Tx| browse(s, &url, tx))
    })))
}

fn lp_trend(e: &Entrant, p: &Palette) -> El {
    let history = e.lp_history.clone();
    if history.len() < 2 {
        return el();
    }
    let change = history[history.len() - 1] - history[0];
    let color = if change < 0.0 { p.bad } else { p.good };
    let direction = if change < 0.0 { "Down" } else { "Up" };
    let words = format!("{direction} {} LP in the latest games", change.abs());
    canvas_with(move |[w, h], _| {
        const R: f32 = 2.5;
        let (low, high) = history.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        let step = (w - 2.0 * R) / (history.len() - 1) as f32;
        let y = |v: f32| h - R - 2.0 - (v - low) / (high - low).max(1.0) * (h - 2.0 * R - 4.0);
        let points: Vec<[f32; 2]> = history.iter().enumerate().map(|(i, &v)| [R + i as f32 * step, y(v)]).collect();
        let [x, y] = points[points.len() - 1];
        Shape::new()
            .stroke(points, 1.75, color)
            .rounded_rect([x - R, y - R, 2.0 * R, 2.0 * R], R, color)
    })
    .label(words.clone())
    .help(words)
}

fn entrant_details(c: &Ctx, e: &Entrant, open: &OpenPlayer) -> El {
    let p = &c.p;
    let busy = c.s.proplay.player_worker.is_pending();
    let links = [("Twitch", &e.twitch), ("YouTube", &e.youtube), ("X", &e.twitter)];
    let links = links.into_iter().filter_map(|(label, url)| {
        let url = url.clone()?;
        Some(quiet_button(&format!("link-{label}"), None, label, p, move |s: &mut State, tx: &mut Tx| browse(s, &url, tx)))
    });
    let mut facts = format!("{} LP a win, {} a loss", points(e.lp_per_win), points(e.lp_per_loss));
    if e.boosted > 0 {
        let times = if e.boosted == 1 { "once".into() } else { format!("{} times", e.boosted) };
        facts.push_str(&format!(". Aegis of Valor raised a gain {times}"));
    }
    let head = row()
        .w_full()
        .h(36.0)
        .gap(12.0)
        .items_center()
        .child(text("Recent games").font(ty::LABEL_STRONG).color(p.text).shrink_by(0.0))
        .child(text(facts).font(ty::LABEL).color(p.muted).truncate().grow(1.0))
        .child(row().shrink_by(0.0).children(links));
    let shown = open.games.iter().take(open.count);
    // Asking for more keeps the loaded games on screen; the new ones have no details yet.
    let games = shown.filter(|g| !busy || g.detail.is_some()).map(|g| match_row(c, g));
    let note = if let Some(error) = &open.error {
        let retry = quiet_button("retry-games", None, "Try again", p, request_player);
        Some(row().w_full().gap(8.0).items_center().child(text(error).font(ty::BODY).color(p.muted).wrap().shrink()).child(retry))
    } else if busy {
        Some(row().w_full().py(8.0).child(text("Loading games").font(ty::BODY).color(p.muted)))
    } else if open.games.is_empty() {
        Some(row().w_full().py(8.0).child(text("No games recorded.").font(ty::BODY).color(p.muted)))
    } else if open.games.len() > open.count {
        Some(row().w_full().child(quiet_button("more-games", None, "Show more", p, |s: &mut State| {
            if let Some(p) = &mut s.proplay.player {
                p.count += MATCH_BATCH;
            }
            request_player(s);
        })))
    } else {
        None
    };
    col().key("details").w_full().px(14.0).pb(16.0).gap(4.0).child(head).children(games).children(note)
}

fn match_row(c: &Ctx, g: &LadderMatch) -> El {
    let p = &c.p;
    let (result, color) = match (g.remake, g.won) {
        (true, _) => ("Remake", p.faint),
        (_, true) => ("Won", p.good),
        _ => ("Lost", p.bad),
    };
    let lp = match g.lp {
        _ if g.remake => "\u{2013}".to_string(),
        lp if lp < 0 || !g.won => format!("\u{2212}{}", lp.abs()),
        lp => format!("+{lp}"),
    };
    let lp = number(lp, 38.0, p.text);
    let line = row()
        .key(format!("match-{}", g.id))
        .w_full()
        .h(44.0)
        .gap(14.0)
        .items_center()
        .child(el().w(50.0).shrink_by(0.0).child(text(result).font(ty::LABEL_STRONG).color(color)))
        .child(if g.boosted { lp.help("Raised by Aegis of Valor") } else { lp });
    let date = number(short_date(g.at), 50.0, p.muted);
    let Some(d) = &g.detail else {
        return line
            .child(text("Details aren't available for this game.").font(ty::LABEL).color(p.muted).grow(1.0))
            .child(date);
    };
    let dd = c.s.dd.as_ref();
    let spells = d.spells.iter().map(|&id| {
        let (key, name) = dd.map(|dd| (dd.spell_key(id), dd.spell_name(id))).unwrap_or_default();
        c.spell(&key, &name, 20.0)
    });
    let (rune, rune_name) = dd.map(|dd| (dd.rune_icon(d.keystone), dd.rune_name(d.keystone))).unwrap_or_default();
    let share = (d.team_kills > 0)
        .then(|| format!("{:.0}% of kills", (d.kills + d.assists) as f64 / d.team_kills as f64 * 100.0));
    line.child(
        row()
            .shrink_by(0.0)
            .gap(6.0)
            .items_center()
            .child(champion(c, d.champion, 32.0))
            .child(role_icon_el(d.role, 13.0, p.faint).help(d.role.label()))
            .child(c.rune(&rune, &rune_name, 22.0).help(rune_name.clone()))
            .children(spells),
    )
    .child(
        row()
            .shrink_by(0.0)
            .gap(8.0)
            .items_center()
            .child(text("vs").font(ty::LABEL).color(p.faint))
            .child(champion(c, d.opponent, 26.0)),
    )
    .child(number(format!("{} / {} / {}", d.kills, d.deaths, d.assists), 84.0, p.text))
    .children((!c.compact()).then(|| {
        row()
            .w(92.0)
            .shrink_by(0.0)
            .children(share.map(|share| text(share).font(ty::NUM_SMALL).color(p.muted)))
    }))
    .child(row().grow(1.0).shrink().justify_end().gap(3.0).children(d.items.iter().map(|&id| item(c, id, 25.0))))
    .child(number(clock(d.seconds * 1000), 42.0, p.muted))
    .child(date)
}

// ---------------------------------------------------------------------------------------------
// Scenes
// ---------------------------------------------------------------------------------------------

pub fn scene_worlds(s: &mut State) {
    scenes::base(s, Tab::ProPlay);
    let worlds = recorded::worlds();
    s.proplay.series = worlds.series.iter().max_by_key(|s| s.started).map(|s| s.id.clone());
    s.proplay.worlds = Some(worlds);
}

pub fn scene_game(s: &mut State) {
    scene_worlds(s);
    let replay = recorded::replay();
    let mut game = OpenGame {
        series: replay.info.series.clone(),
        number: replay.info.number,
        replay: None,
        error: None,
        start: None,
        at: 0,
        moment: None,
        playing: None,
        speed: 10,
        feed: Feed::All,
    };
    show_replay(&mut game, replay);
    s.proplay.game = Some(game);
}

pub fn scene_leaderboard(s: &mut State) {
    scenes::base(s, Tab::ProPlay);
    let (ladder, games) = recorded::ladder();
    s.proplay.page = Page::Ladder;
    s.proplay.player = ladder.first().map(|e| OpenPlayer {
        puuid: e.puuid.clone(),
        count: games.len(),
        games,
        error: None,
    });
    s.proplay.ladder = ladder;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_the_same_everywhere() {
        assert_eq!((signed(0.1476), signed(-0.0312), signed(-0.0001)), ("+14.8%".into(), "\u{2212}3.1%".into(), "+0.0%".into()));
        assert_eq!((clock(2_336_000), clock(59_999)), ("38:56".into(), "0:59".into()));
        assert_eq!(points(-26.68), "\u{2212}26.7");
        let at = 1_794_685_999_000;
        assert_eq!(long_date(&LocalTime::at_offset(at, 0), at), "Saturday 14 November");
        assert_eq!(long_date(&LocalTime::at_offset(at, 18_000), at), "Sunday 15 November");
    }

    #[test]
    fn days_run_newest_first_and_series_in_playing_order() {
        let worlds = recorded::worlds();
        let days = days(&worlds.series);
        assert_eq!(days.iter().map(|(_, s)| s.len()).sum::<usize>(), worlds.series.len());
        assert!(days.is_sorted_by(|a, b| a.1[0].started > b.1[0].started));
        assert!(days.iter().all(|(_, s)| s.is_sorted_by(|a, b| a.started <= b.started)));
    }

    #[test]
    fn crowded_markers_part_without_leaving_the_graph() {
        let out = spread(vec![10.0, 12.0, 95.0, 99.0], 20.0, 100.0);
        assert!(out.windows(2).all(|w| w[1] - w[0] >= 20.0 - 0.001));
        assert_eq!(out.last(), Some(&90.0));
        assert_eq!(spread(vec![5.0, 50.0], 20.0, 100.0), [5.0, 50.0]);
        assert!(spread(Vec::new(), 20.0, 100.0).is_empty());
    }

    #[test]
    fn players_on_one_spot_become_separate_tokens() {
        let out = separate(vec![[50.0, 50.0]; 3], 20.0, 300.0);
        for i in 0..3 {
            for j in i + 1..3 {
                assert!((out[i][0] - out[j][0]).hypot(out[i][1] - out[j][1]) > 19.0);
            }
        }
        assert_eq!(separate(vec![[-10.0, 400.0]], 20.0, 300.0), [[10.0, 290.0]]);
    }

    #[test]
    fn a_game_opens_at_its_biggest_moment_and_steps_between_events() {
        let mut s = State::default();
        scene_game(&mut s);
        let g = s.proplay.game.as_ref().unwrap();
        let r = g.replay.as_ref().unwrap();
        let moment = &r.moments[g.moment.unwrap()];
        assert_eq!(g.at, moment.start);
        assert!(r.moments.iter().all(|m| m.gain <= moment.gain));
        let next = neighbour(r, g.at, true).unwrap();
        assert!(next > g.at && neighbour(r, next, false).is_some_and(|t| t < next));
        assert!(neighbour(r, 0, false).is_none() && neighbour(r, r.duration, true).is_none());
        seek(&mut s, i64::MAX, None);
        let g = s.proplay.game.as_ref().unwrap();
        assert_eq!(g.at, g.replay.as_ref().unwrap().duration);
    }

    #[test]
    fn a_hidden_window_pauses_the_replay_where_it_was() {
        let mut s = State::default();
        scene_game(&mut s);
        seek(&mut s, 0, None);
        let mut tx = Tx::default();
        toggle_play(&mut s, &mut tx);
        assert!(tick_replay(&mut s, 0.1, &mut tx));
        let at = s.proplay.game.as_ref().unwrap().at;
        assert!(at > 0);
        tx.window_hidden = true;
        assert!(tick_replay(&mut s, 0.2, &mut tx));
        tx.window_hidden = false;
        assert!(!tick_replay(&mut s, 600.0, &mut tx));
        let g = s.proplay.game.as_ref().unwrap();
        assert!(g.at == at && g.playing.is_none());
    }

    #[test]
    fn opening_another_game_drops_the_replay_on_screen() {
        let mut s = State::default();
        scene_game(&mut s);
        let mut tx = Tx::default();
        open_game(&mut s, "3012986", 2, None, &mut tx);
        let g = s.proplay.game.as_ref().unwrap();
        assert!(g.number == 2 && g.replay.is_none());
        close_game(&mut s, &mut tx);
        assert!(s.proplay.game.is_none());
        assert_eq!(s.proplay.series.as_deref(), Some("3012986"));
    }
}
