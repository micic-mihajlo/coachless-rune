//! Pro play: Worlds, where every game is a replay you can scrub through, and the 100 games ladder.
//!
//! On every graph the area above the middle line is teal and means the upper team is more likely
//! to win; below it is magenta and the lower team is ahead. Inside a game the upper team is always
//! the blue side, so the same two colours mark the sides on the map, the moments and the draft.

use std::f32::consts::{FRAC_PI_2, PI};

use rune::tok::TextStyle;
use rune::{
    Align, AlignContent, Color, Cursor, Drag, El, Icon, Image, IntoPressHandler, Latest, LineCap, LocalTime,
    Phase, ScrollSpec, Shape, ShapeGradient as Gradient, StrokeStyle, SurfaceFit, Tx, Waker, canvas_with,
    col, el, row, text,
};

use super::chrome::TITLEBAR_H;
use super::parts::Ctx;
use super::theme::{
    CONTROL_H, Palette, accent_button, back_button, badge, button, empty_state, icon_button, initials, module,
    module_head, pressable, quiet_button, segment, segments, sticky_labels, table_body, table_head, ty,
};
use super::{State, Tab, request_meta};
use crate::assets::{COACHLESS_CDN, icons, ready_pixels, role_icon_el, ui_icon_el};
use crate::proplay::{
    Act, Comeback, Curve, Entrant, Event, Frame, Game, GameInfo, LadderMatch, Replay, Series, Side,
    StarPlayer, Swing, Worlds, fetch_ladder, fetch_matches, fetch_replay, fetch_worlds, rank_label,
    recorded, region_label, sample, split_at, team_tag, window,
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
/// Height of the play by play, which scrolls on its own.
const FEED_H: f32 = 432.0;

static PLAY_ICON: Icon = Icon {
    name: "pro-play",
    view: 24.0,
    body: r#"<path d="M7.5 4.8V19.2L19 12Z" fill="currentColor" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>"#,
};
static PAUSE_ICON: Icon = Icon {
    name: "pro-pause",
    view: 24.0,
    body: r#"<path d="M8.5 5.5V18.5M15.5 5.5V18.5" fill="none" stroke="currentColor" stroke-width="3.4" stroke-linecap="round"/>"#,
};
static NEXT_ICON: Icon = Icon {
    name: "pro-next",
    view: 24.0,
    body: r#"<path d="M6 5.5V18.5L15 12Z" fill="currentColor" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M18.5 5.5V18.5" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/>"#,
};
static PREVIOUS_ICON: Icon = Icon {
    name: "pro-previous",
    view: 24.0,
    body: r#"<path d="M18 5.5V18.5L9 12Z" fill="currentColor" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M5.5 5.5V18.5" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/>"#,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Page {
    #[default]
    Worlds,
    Ladder,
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
    /// Play as soon as the replay loads.
    autoplay: bool,
    /// The key of what it was opened from, to go back to. Empty for the top of the page.
    from: String,
    at: i64,
    moment: Option<usize>,
    /// The player picked out among the contributions.
    followed: Option<usize>,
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
    /// The phase whose biggest swing tops the page: `early`, `mid` or `late`. `None` for the
    /// biggest of all.
    stage: Option<&'static str>,
    /// Limits the list of swings to one phase.
    phase: Option<&'static str>,
    /// Ranks drafts by how far they left the teams apart, not by how much they changed.
    by_gap: bool,
    /// The day whose matches are listed, as [`day_label`] writes it. `None` for the newest.
    day: Option<String>,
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

/// Whether the 100 game challenge is open, rather than Worlds.
pub fn on_ladder(s: &State) -> bool {
    s.proplay.page == Page::Ladder
}

/// Opens Worlds, or the 100 game challenge.
pub fn show(s: &mut State, ladder: bool, tx: &mut Tx) {
    s.tab = Tab::ProPlay;
    set_page(s, if ladder { Page::Ladder } else { Page::Worlds }, tx);
}

fn set_page(s: &mut State, page: Page, tx: &mut Tx) {
    s.proplay.page = page;
    tx.instant();
    tx.scroll_to_instant(stage_key(), 0.0, 0.0);
    open(s);
}

fn open_game(s: &mut State, series: &str, number: i64, start: Option<i64>, from: &str, tx: &mut Tx) {
    let (speed, feed) = s.proplay.game.as_ref().map_or((10, Feed::All), |g| (g.speed, g.feed));
    s.proplay.game = Some(OpenGame {
        series: series.into(),
        number,
        replay: None,
        error: None,
        start,
        autoplay: false,
        from: from.into(),
        at: 0,
        moment: None,
        followed: None,
        playing: None,
        speed,
        feed,
    });
    request_game(s);
    tx.instant();
    tx.scroll_to_instant(stage_key(), 0.0, 0.0);
}

/// Opens `game`, and comes back to the element keyed `from`.
fn opens(game: &GameInfo, start: Option<i64>, from: &str) -> impl Fn(&mut State, &mut Tx) + use<> {
    let (series, number, from) = (game.series.clone(), game.number, from.to_string());
    move |s, tx| open_game(s, &series, number, start, &from, tx)
}

fn close_game(s: &mut State, tx: &mut Tx) {
    s.proplay.game_worker.cancel();
    let game = s.proplay.game.take();
    tx.instant();
    match game {
        Some(g) if !g.from.is_empty() => tx.scroll_into_view(g.from),
        _ => tx.scroll_to_instant(stage_key(), 0.0, 0.0),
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
    g.followed = replay.players.iter().position(|x| x.name == replay.best_player);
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
    let mut autoplay = false;
    if let Some(result) = pro.game_worker.take()
        && let Some(g) = &mut pro.game
    {
        changed = true;
        match result {
            Ok(replay) => {
                show_replay(g, replay);
                autoplay = std::mem::take(&mut g.autoplay);
            }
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
    if autoplay {
        toggle_play(s, tx);
    }
    changed | tick_replay(s, now, tx)
}

// ---------------------------------------------------------------------------------------------
// Type
// ---------------------------------------------------------------------------------------------

/// Coachless sets everything about pro play in Inter's heaviest cut, pulled tight.
const fn black(size: f32, tracking: f32, lh: f32) -> TextStyle {
    TextStyle::new(size, 900.0).tracking(tracking).lh(lh).features("'tnum' 1")
}

/// The tournament's name.
const EVENT: TextStyle = black(88.0, -4.4, 80.0);
/// The swing at the top of Worlds.
const SWING: TextStyle = black(104.0, -6.2, 94.0);
/// The lowest point of the biggest comeback.
const LOW: TextStyle = black(112.0, -6.7, 96.0);
/// How long a game took.
const LENGTH: TextStyle = black(84.0, -4.2, 76.0);
/// A big part of the page, in capitals.
const PART: TextStyle = black(36.0, -1.44, 38.0);
const NUMERAL: TextStyle = black(54.0, -2.7, 54.0);
const PLAY: TextStyle = black(46.0, -2.4, 46.0);
const DELTA: TextStyle = black(32.0, -1.3, 32.0);
const TEAM: TextStyle = black(27.0, -0.6, 32.0);
const SCORE: TextStyle = black(24.0, 0.0, 26.0);
const STRONG: TextStyle = black(18.0, -0.3, 24.0);
const VALUE: TextStyle = black(15.0, -0.2, 20.0);
/// Quiet capitals over what they name.
const EYEBROW: TextStyle = TextStyle::new(11.0, 800.0).tracking(1.9).lh(16.0).features("'tnum' 1");

// ---------------------------------------------------------------------------------------------
// Small pieces
// ---------------------------------------------------------------------------------------------

fn percent(share: f32) -> String {
    format!("{:.1}%", share * 100.0)
}

/// `+12.7` or `−3.1`.
fn points(value: f64) -> String {
    let value = (value * 10.0).round() / 10.0;
    let sign = if value < 0.0 { '\u{2212}' } else { '+' };
    format!("{sign}{:.1}", value.abs())
}

/// A change in win probability, in points out of 100.
fn signed(share: f32) -> String {
    points(f64::from(share) * 100.0)
}

/// `38:56`.
fn clock(ms: i64) -> String {
    format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
}

fn count(n: i64, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// `Nov 14`.
fn short_date(t: &LocalTime) -> String {
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {}", MONTHS[(t.month as usize).clamp(1, 12) - 1], t.day)
}

/// `Sat, Nov 14`.
fn day_label(t: &LocalTime, at: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    // 1 January 1970 was a Thursday.
    let days = (at.div_euclid(1000) + i64::from(t.offset)).div_euclid(86_400);
    format!("{}, {}", DAYS[days.rem_euclid(7) as usize], short_date(t))
}

/// `Dragon` for `dragon`.
fn capitalised(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The blue side is teal and the red side magenta, as they are on the site's own game pages.
fn side_color(side: Side, p: &Palette) -> Color {
    match side {
        Side::Blue => p.good,
        Side::Red => p.bad,
    }
}

/// A picture from Coachless, or initials while it loads and when it can't.
fn remote(c: &Ctx, image: Option<Image>, name: &str, size: f32, round: bool) -> El {
    let radius = if round { size / 2.0 } else { 8.0 };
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

fn champion_key(c: &Ctx, id: i64) -> String {
    c.s.dd.as_ref().map(|dd| dd.champ_key(id)).unwrap_or_default()
}

fn champion_name(c: &Ctx, id: i64) -> String {
    c.s.dd.as_ref().map(|dd| dd.champ_name(id)).unwrap_or_default()
}

fn champion(c: &Ctx, id: i64, size: f32) -> El {
    let name = champion_name(c, id);
    c.portrait(&champion_key(c, id), &name, size).help(name)
}

fn round_champion(c: &Ctx, id: i64, size: f32) -> El {
    el().size(size, size).shrink_by(0.0).radius(size / 2.0).clip_rounded(size / 2.0).child(champion(c, id, size))
}

fn champions(c: &Ctx, ids: &[i64], size: f32) -> El {
    row().gap(3.0).shrink_by(0.0).children(ids.iter().map(|&id| champion(c, id, size)))
}

fn item(c: &Ctx, id: i64, size: f32) -> El {
    if id <= 0 {
        return c.item(0, "", size);
    }
    let name = c.s.dd.as_ref().map(|dd| dd.item_name(id)).unwrap_or_default();
    c.item(id, &name, size).help(name)
}

/// Splash art `w` by `h` that dissolves on every side but the one it hangs on: the left, or the
/// right when `mirrored`.
fn side_art(c: &Ctx, id: i64, [w, h]: [f32; 2], opacity: f32, mirrored: bool) -> El {
    let mut art = el().w_full().h_full();
    if let Some(px) = ready_pixels(&c.s.assets.champion_centered_splash(&champion_key(c, id))) {
        art = art.pixels_fit(px, SurfaceFit::Fill).surface_anchor(Align::Center, Align::Start);
    }
    let (left, right) = if mirrored { (0.65, 0.0) } else { (0.0, 0.65) };
    el().size(w, h)
        .opacity(opacity)
        .mask_fade_x(left, right)
        .inert()
        .child(el().w_full().h_full().mask_fade_y(0.2, 0.4).child(art))
}

/// A right-aligned number in a table.
fn number(value: impl Into<String>, w: f32, color: Color) -> El {
    row()
        .w(w)
        .shrink_by(0.0)
        .justify_end()
        .child(text(value.into()).font(ty::NUM).color(color))
}

fn eyebrow(label: &str, color: Color) -> El {
    text(label.to_uppercase()).font(EYEBROW).color(color)
}

/// A percentage whose sign is smaller than its number.
fn chance_figure(share: f32, style: TextStyle, color: Color) -> El {
    let sign = TextStyle::new(style.size * 0.55, 700.0);
    row()
        .items_baseline()
        .gap(style.size * 0.04)
        .shrink_by(0.0)
        .label(percent(share))
        .child(text(format!("{:.1}", share * 100.0)).font(style).color(color))
        .child(text("%").font(sign).color(color))
}

/// A card's surface: tighter corners than a [`panel`](super::theme::panel), as on the site's
/// Worlds pages.
fn card(p: &Palette) -> El {
    col().w_full().min_w(0.0).radius(12.0).fill(p.panel).border(1.0, p.line)
}

/// Whether a team won, spelled out.
fn result(won: bool, p: &Palette) -> El {
    let tag = el().h(24.0).px(10.0).shrink_by(0.0).radius(4.0).center();
    let words = |s: &str, color: Color| text(s).font(EYEBROW).color(color);
    if won {
        tag.fill(p.text).child(words("WIN", p.ink))
    } else {
        tag.border(1.0, p.outline).child(words("LOSS", p.faint))
    }
}

/// [`result`] in one letter.
fn result_mark(won: bool, size: f32, p: &Palette) -> El {
    let style = TextStyle::new(size * 0.55, 900.0);
    let tag = el().size(size, size).shrink_by(0.0).radius(4.0).center().label(if won { "Won" } else { "Lost" });
    if won {
        tag.fill(p.text).child(text("W").font(style).color(p.ink))
    } else {
        tag.border(1.0, p.outline).child(text("L").font(style).color(p.faint))
    }
}

/// A small fact in a box.
fn chip(icon: Option<&'static Icon>, label: String, p: &Palette) -> El {
    row()
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .shrink_by(0.0)
        .radius(8.0)
        .fill(p.raised)
        .border(1.0, p.line)
        .children(icon.map(|i| ui_icon_el(i, 12.0, p.muted)))
        .child(text(label).font(ty::SMALL).color(p.muted))
}

/// A button that leads on, with the site's arrow after its words.
fn onward<M>(key: &str, label: &str, p: &Palette, on_press: impl IntoPressHandler<M>) -> El {
    accent_button(key, None, label, p, on_press).child(ui_icon_el(&icons::ARROW_RIGHT, 14.0, p.mint))
}

/// The teal words on a card that opens a game when pressed.
fn review_link(p: &Palette) -> El {
    row()
        .gap(6.0)
        .items_center()
        .shrink_by(0.0)
        .child(text("Review").font(ty::LABEL_STRONG).color(p.good))
        .child(ui_icon_el(&icons::ARROW_RIGHT, 12.0, p.good))
}

/// A big part of a page: its name in capitals, and on the right a note or a control.
fn part(key: &str, title: &str, note: &str, control: Option<El>, p: &Palette) -> El {
    row()
        .key(key)
        .w_full()
        .min_h(CONTROL_H)
        .gap(18.0)
        .items_center()
        .justify_between()
        .child(text(title.to_uppercase()).font(PART).color(p.text).shrink_by(0.0))
        .child(
            row()
                .shrink()
                .gap(16.0)
                .items_center()
                .child(text(note).font(ty::BODY).color(p.faint).wrap().shrink().align(Align::End))
                .children(control),
        )
}

/// The player who did the most, in one line.
fn carry(c: &Ctx, id: i64, lead: &str, player: &str, value: Option<f32>) -> El {
    let p = &c.p;
    let words = |s: String, color: Color| text(s).font(ty::SMALL).color(color).shrink_by(0.0);
    row()
        .h(30.0)
        .pl(4.0)
        .pr(12.0)
        .gap(5.0)
        .items_center()
        .shrink_by(0.0)
        .radius(12.0)
        .fill(p.panel)
        .border(1.0, p.line)
        .child(round_champion(c, id, 22.0))
        .child(words(lead.into(), p.muted).pl(3.0))
        .child(text(player).font(ty::SMALL).color(p.text).shrink_by(0.0))
        .child(words(format!("on {}", champion_name(c, id)), p.muted))
        .children(value.map(|v| text(signed(v)).font(ty::NUM_SMALL).color(p.text).pl(3.0)))
}

/// One team across from the other at the top of a page.
fn contender(c: &Ctx, name: &str, side: Option<Side>, won: bool, size: f32) -> El {
    let p = &c.p;
    let style = if c.compact() { black(21.0, -0.5, 26.0) } else { TEAM };
    let place = side.map(|side| match side {
        Side::Blue => eyebrow("Blue side", p.good),
        Side::Red => eyebrow("Red side", p.bad),
    });
    col()
        .grow(1.0)
        .shrink()
        .flex_basis(0.0)
        .min_w(0.0)
        .gap(14.0)
        .items_center()
        .child(logo(c, name, size).opacity(if won { 1.0 } else { 0.45 }))
        .child(
            text(name)
                .font(style)
                .color(if won { p.text } else { p.faint })
                .max_w_full()
                .truncate()
                .help_when_truncated(name),
        )
        .children(place)
        .child(result(won, p))
}

// ---------------------------------------------------------------------------------------------
// Graphs
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Dot {
    /// Where a play began.
    Before,
    /// Where it ended.
    After,
    /// The lowest a team's chance got.
    Low,
}

struct Graph {
    curve: Curve,
    from: f32,
    to: f32,
    /// The team drawn above the middle line.
    top: Side,
    line: f32,
    band: Option<[f32; 2]>,
    dots: Vec<(f32, Dot)>,
    /// What the graph stands on, which its dots are cut out of.
    ground: Color,
}

fn dashed(on: f32, off: f32) -> StrokeStyle {
    StrokeStyle::new().with_cap(LineCap::Butt).with_dash_array([on, off])
}

/// Win probability over time: teal above the dashed 50% line, where the `top` team is ahead, and
/// magenta below it.
fn graph(g: Graph, p: &Palette) -> El {
    let p = *p;
    canvas_with(move |[w, h], _| {
        const SOFT: f32 = 0.36;
        let mid = h / 2.0;
        let x = |t: f32| (t - g.from) / (g.to - g.from).max(1.0) * w;
        let y = |blue: f32| GRAPH_PAD + (1.0 - g.top.chance(blue)) * (h - 2.0 * GRAPH_PAD);
        let mut shape = Shape::new();
        if let Some([from, to]) = g.band {
            shape = shape
                .rect([x(from), 0.0, (x(to) - x(from)).max(2.0), h], p.text.alpha(0.05))
                .stroke_styled(vec![[x(from), 0.0], [x(from), h]], false, 1.0, dashed(2.0, 3.0), p.faint);
        }
        let points: Vec<[f32; 2]> =
            window(&g.curve, g.from, g.to).into_iter().map(|[t, blue]| [x(t), y(blue)]).collect();
        for (up, run) in split_at(&points, mid) {
            let (color, edge) = if up { (p.good, 0.0) } else { (p.bad, h) };
            let mut area = run.clone();
            area.push([run[run.len() - 1][0], mid]);
            area.push([run[0][0], mid]);
            let wash = Gradient::linear([0.0, edge], [0.0, mid], [(0.0, color.alpha(SOFT)), (1.0, color.alpha(0.03))]);
            shape = shape.fill_gradient(area, wash).stroke(run, g.line, color);
        }
        shape = shape.stroke_styled(vec![[0.0, mid], [w, mid]], false, 1.0, dashed(3.0, 4.0), p.rule);
        for &(t, dot) in &g.dots {
            const R: f32 = 5.0;
            const RIM: f32 = 2.5;
            let (cx, cy) = (x(t), y(sample(&g.curve, t)));
            let disc = |shape: Shape, r: f32, color: Color| {
                shape.rounded_rect([cx - r, cy - r, r * 2.0, r * 2.0], r, color)
            };
            let (rim, heart) = match dot {
                Dot::Before => (p.muted, g.ground),
                Dot::After => (g.ground, p.good),
                Dot::Low => (g.ground, p.bad),
            };
            shape = match dot {
                Dot::Before => disc(disc(shape, R, rim), R - RIM, heart),
                Dot::After | Dot::Low => disc(disc(shape, R + RIM, rim), R, heart),
            };
        }
        shape
    })
}

/// Says what a graph shows, for whoever can't see it.
fn graph_label(game: &GameInfo, top: Side) -> String {
    format!(
        "Win probability over time. {} is ahead above the line, {} below it.",
        game.team(top),
        game.team(top.other())
    )
}

/// Minutes worth labelling under a graph `w` points wide.
fn time_ticks(duration: i64, w: f32) -> Vec<i64> {
    const STEP: i64 = 300_000;
    let step = if STEP as f32 / duration as f32 * w < 44.0 { STEP * 2 } else { STEP };
    (1..).map(|i| i * step).take_while(|&t| t < duration - 20_000).collect()
}

/// The minutes under a graph of a whole game.
fn time_axis(duration: i64, w: f32, p: &Palette) -> El {
    el().w(w).h(16.0).shrink_by(0.0).children(time_ticks(duration, w).into_iter().map(|t| {
        row()
            .absolute(t as f32 / duration as f32 * w - 24.0, 0.0)
            .w(48.0)
            .justify_center()
            .child(text(clock(t)).font(ty::NUM_TINY).color(p.faint))
    }))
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
    let pro = &c.s.proplay;
    match (pro.page, &pro.game) {
        (Page::Ladder, _) => ladder_page(c),
        (Page::Worlds, Some(g)) => game_page(c, g),
        (Page::Worlds, None) => match (&pro.worlds, unavailable(c, pro.worlds_error.as_deref())) {
            (Some(worlds), None) => worlds_page(c, worlds),
            (_, message) => {
                let message = message
                    .unwrap_or_else(|| c.loading("Loading Worlds", "Fetching every series from Coachless."));
                c.page(col().w_full().pt(TITLEBAR_H + 24.0).items_center().child(event_name(c)).child(message))
            }
        },
    }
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
        None => c.loading("Loading champions", "This takes a second or two."),
    })
}

// ---------------------------------------------------------------------------------------------
// Worlds: the biggest swing
// ---------------------------------------------------------------------------------------------

const PHASES: [(&str, &str); 3] = [("early", "Early"), ("mid", "Mid"), ("late", "Late")];

fn phase_name(s: &Swing) -> &'static str {
    PHASES.iter().find(|(id, _)| *id == s.phase).map_or("Late", |(_, name)| name)
}

fn size_of(s: &Swing) -> f32 {
    s.after - s.before
}

fn biggest<'a>(swings: &'a [Swing], phase: Option<&str>) -> Option<&'a Swing> {
    swings
        .iter()
        .filter(|s| phase.is_none_or(|phase| s.phase == phase))
        .max_by(|a, b| size_of(a).total_cmp(&size_of(b)))
}

fn event_name(c: &Ctx) -> El {
    let p = &c.p;
    let byline = row()
        .gap(9.0)
        .items_center()
        .child(text("Analyzed by").font(ty::HEADING).color(p.muted))
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(ui_icon_el(&icons::MARK, 20.0, p.text))
                .child(text("Coachless").font(ty::WORDMARK).color(p.text)),
        );
    col()
        .items_center()
        .gap(14.0)
        .child(text("WORLDS 2026").font(EVENT).color(p.text).shrink_by(0.0))
        .child(byline)
}

fn worlds_page(c: &Ctx, worlds: &Worlds) -> El {
    let p = &c.p;
    let top = col().w_full().pt(TITLEBAR_H + 24.0).items_center().child(event_name(c));
    if worlds.series.is_empty() {
        let message = empty_state("No games yet", "Series appear here once they are played.", None, p);
        return c.page(top.child(message));
    }
    let hero = c.s.proplay.stage.and_then(|phase| biggest(&worlds.swings, Some(phase)));
    let hero = hero.or_else(|| biggest(&worlds.swings, None));
    let art = hero.map(|s| side_art(c, s.champion, [c.w * 0.5, 560.0], 0.38, false).absolute(0.0, 120.0));
    let parts = [
        ("part-players", "Players", !worlds.players.is_empty()),
        ("part-swings", "Swings", hero.is_some()),
        ("part-comebacks", "Comebacks", !worlds.comebacks.is_empty()),
        ("part-drafts", "Drafts", true),
        ("part-matches", "Matches", true),
    ];
    let jumps = row().h(28.0).mt(10.0).gap(4.0).items_center().children(
        parts.iter().filter(|(_, _, shown)| *shown).map(|&(key, label, _)| {
            pressable(row().key(format!("to-{key}")).h_full().px(10.0).items_center().radius(8.0), p, move |_: &mut State, tx: &mut Tx| {
                tx.scroll_key_to(key, TITLEBAR_H + 16.0);
            })
            .hover_group()
            .label(format!("Go to {}", label.to_lowercase()))
            .child(text(label).font(ty::LABEL_STRONG).color(p.faint).group_color(p.text))
        }),
    );
    let sections = col()
        .w_full()
        .pt(96.0)
        .pb(72.0)
        .gap(96.0)
        .children((!worlds.players.is_empty()).then(|| contribution(c, worlds)))
        .children(hero.map(|_| swings(c, worlds)))
        .children((!worlds.comebacks.is_empty()).then(|| comebacks(c, worlds)))
        .child(drafts(c, worlds))
        .child(matches(c, worlds));
    col()
        .key("worlds")
        .w_full()
        .children(art)
        .child(c.page(top.child(jumps).children(hero.map(|s| stage(c, worlds, s)))))
        .child(c.page(sections))
}

/// The biggest play of the tournament, or of one phase of its games.
fn stage(c: &Ctx, worlds: &Worlds, s: &Swing) -> El {
    const AXIS: f32 = 34.0;
    let p = &c.p;
    let (team, foe) = (s.game.team(s.side), s.game.team(s.side.other()));
    let won = s.game.winner == s.side;
    let logo_size = if c.compact() { 104.0 } else { 128.0 };
    let what = if biggest(&worlds.swings, None).is_some_and(|top| std::ptr::eq(top, s)) {
        "Biggest swing of the tournament".into()
    } else {
        format!("Biggest swing of the {} game", phase_name(s).to_lowercase())
    };
    let quiet = |s: String| text(s).font(ty::BODY).color(p.muted).shrink_by(0.0);
    let strong = |v: f32| text(percent(v)).font(VALUE).color(p.text).shrink_by(0.0);
    let chance = row()
        .gap(6.0)
        .items_center()
        .child(quiet(format!("Win probability for {team}:")))
        .child(strong(s.before))
        .child(quiet("\u{2192}".into()))
        .child(strong(s.after));
    let facts = row()
        .w_full()
        .flex_wrap()
        .justify_center()
        .gap(6.0)
        .child(chip(Some(&icons::SWORDS), format!("{}\u{2013}{} kills", s.kills, s.deaths), p))
        .children(s.objectives.iter().map(|o| chip(None, capitalised(o), p)));
    let (series, number, start) = (s.game.series.clone(), s.game.number, s.start);
    let actions = row()
        .gap(10.0)
        .child(onward("full-analysis", "Full analysis", p, opens(&s.game, Some(s.start), "")))
        .child(button("watch-play", Some(&PLAY_ICON), "Watch the play", p, move |s: &mut State, tx: &mut Tx| {
            open_game(s, &series, number, Some(start), "", tx);
            if let Some(g) = &mut s.proplay.game {
                g.autoplay = true;
            }
        }));
    let middle = col()
        .w(if c.compact() { 440.0 } else { 480.0 })
        .shrink_by(0.0)
        .items_center()
        .child(eyebrow(&format!("{what} \u{b7} {}", clock(s.start)), p.faint))
        .child(text(signed(size_of(s))).font(SWING).color(p.good).mt(12.0))
        .child(chance.mt(14.0))
        .child(carry(c, s.champion, "Biggest contribution in this play:", &s.player, None).mt(14.0))
        .child(facts.mt(14.0))
        .child(actions.mt(22.0));
    let versus = row()
        .w_full()
        .items_center()
        .child(contender(c, team, None, won, logo_size))
        .child(middle)
        .child(contender(c, foe, None, !won, logo_size));

    let duration = s.curve.last().map_or(1.0, |point| point[0]);
    let w = c.content_w() - AXIS;
    let picture = Graph {
        curve: s.curve.clone(),
        from: 0.0,
        to: duration,
        top: s.side,
        line: 2.0,
        band: Some([s.band_start, s.end as f32]),
        dots: vec![(s.band_start, Dot::Before), (s.end as f32, Dot::After)],
        ground: p.bg,
    };
    let floor = row()
        .w_full()
        .child(
            row()
                .size(AXIS, 190.0)
                .shrink_by(0.0)
                .items_center()
                .child(text("50%").font(ty::NUM_TINY).color(p.faint)),
        )
        .child(
            col()
                .gap(8.0)
                .child(graph(picture, p).size(w, 190.0).label(graph_label(&s.game, s.side)))
                .child(time_axis(duration as i64, w, p)),
        );

    let phases = PHASES.iter().filter_map(|&(phase, name)| Some((phase, name, biggest(&worlds.swings, Some(phase))?)));
    let phases: Vec<El> = phases
        .map(|(phase, name, best)| phase_card(c, best, phase, name, std::ptr::eq(best, s)))
        .collect();
    col()
        .key("stage")
        .w_full()
        .pt(30.0)
        .child(versus)
        .child(floor.mt(30.0))
        .child(el().w_full().mt(22.0).equal_columns(phases.len()).gap(16.0).children(phases))
}

fn phase_card(c: &Ctx, s: &Swing, phase: &'static str, name: &str, on: bool) -> El {
    let p = &c.p;
    let (team, foe) = (s.game.team(s.side), s.game.team(s.side.other()));
    pressable(
        row()
            .key(format!("stage-{phase}"))
            .min_w(0.0)
            .px(20.0)
            .py(16.0)
            .gap(12.0)
            .items_center()
            .radius(12.0)
            .fill(if on { p.raised } else { p.panel })
            .border(1.0, if on { p.faint } else { p.line }),
        p,
        move |s: &mut State, tx: &mut Tx| {
            s.proplay.stage = Some(phase);
            tx.instant();
        },
    )
    .press_scale(0.985)
    .checked(on)
    .label(format!("Biggest swing of the {} game, {} for {team}", name.to_lowercase(), signed(size_of(s))))
    .child(
        col()
            .grow(1.0)
            .shrink()
            .gap(6.0)
            .child(eyebrow(&format!("{name} game \u{b7} {}", clock(s.start)), if on { p.muted } else { p.faint }).truncate())
            .child(matchup(c, team, "vs", foe, 24.0)),
    )
    .child(
        col()
            .shrink_by(0.0)
            .items_end()
            .gap(2.0)
            .child(text(signed(size_of(s))).font(DELTA).color(p.good))
            .child(text(format!("for {}", team_tag(team))).font(ty::NUM_TINY).color(p.faint)),
    )
}

/// `BLG vs HLE`, told from the first team.
fn matchup(c: &Ctx, team: &str, verb: &str, foe: &str, size: f32) -> El {
    let p = &c.p;
    row()
        .gap(8.0)
        .items_center()
        .child(logo(c, team, size))
        .child(text(team_tag(team)).font(VALUE).color(p.text).shrink_by(0.0))
        .child(text(format!("{verb} {}", team_tag(foe))).font(ty::LABEL).color(p.faint).truncate())
}

// ---------------------------------------------------------------------------------------------
// Worlds: players
// ---------------------------------------------------------------------------------------------

const PODIUM: usize = 3;
const GOLD: u32 = 0xDDA967;

fn contribution(c: &Ctx, worlds: &Worlds) -> El {
    let p = &c.p;
    let (first, rest) = worlds.players.split_at(worlds.players.len().min(PODIUM));
    let others = rest.iter().enumerate().map(|(i, x)| {
        let score = format!("{}\u{2013}{}", x.wins, x.losses);
        let line = format!("{}, {} for {}, {}, {score}", x.name, x.role.label(), x.team, count(x.games, "game"));
        let record = if c.compact() { score } else { format!("{} games, {score}", x.games) };
        row()
            .key(format!("star-{}", x.name))
            .min_w(0.0)
            .px(8.0)
            .py(12.0)
            .gap(6.0)
            .items_center()
            .radius(12.0)
            .fill(p.panel)
            .border(1.0, p.line)
            .help(line)
            .child(row().w(16.0).shrink_by(0.0).justify_center().child(text((i + PODIUM + 1).to_string()).font(ty::NUM_SMALL).color(p.faint)))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .gap(3.0)
                    .child(
                        row()
                            .gap(4.0)
                            .items_center()
                            .child(logo(c, &x.team, 16.0))
                            .child(text(&x.name).font(ty::LABEL_STRONG).color(p.text).truncate()),
                    )
                    .child(text(signed(x.impact)).font(VALUE).color(p.text))
                    .child(text(record).font(ty::NUM_TINY).color(p.faint)),
            )
    });
    col()
        .w_full()
        .gap(16.0)
        .child(part(
            "part-players",
            "Player contribution",
            "Average win probability contribution per game, players with 5+ games",
            None,
            p,
        ))
        .child(
            el().w_full()
                .equal_columns(PODIUM)
                .gap(16.0)
                .children(first.iter().enumerate().map(|(i, x)| star_card(c, x, i + 1))),
        )
        .children((!rest.is_empty()).then(|| el().w_full().equal_columns(rest.len().min(7)).gap(8.0).children(others)))
        .child(
            text("Contribution is the sum of win probability changes from each kill and objective. The change from an event is split evenly among participating players.")
                .font(ty::LABEL)
                .color(p.faint)
                .wrap(),
        )
}

fn star_card(c: &Ctx, x: &StarPlayer, place: usize) -> El {
    const H: f32 = 398.0;
    let p = &c.p;
    let w = (c.content_w() - 32.0) / PODIUM as f32;
    let art = side_art(c, x.champion, [w * 0.62, H - 54.0], 0.8, true);
    let first = place == 1;
    let words = col()
        .w_full()
        .h_full()
        .px(23.0)
        .py(22.0)
        .child(text(place.to_string()).font(NUMERAL).color(if first { Color::srgb(GOLD) } else { p.faint }))
        .child(logo(c, &x.team, 36.0).mt(12.0))
        .child(text(&x.name).font(black(30.0, -0.9, 36.0)).color(p.text).truncate().mt(10.0))
        .child(
            row()
                .mt(6.0)
                .gap(7.0)
                .items_center()
                .child(role_icon_el(x.role, 14.0, Color::srgb(GOLD)))
                .child(text(format!("{} \u{b7} {}", x.role.label(), x.team)).font(ty::SMALL).color(p.muted).truncate()),
        )
        .child(el().grow(1.0))
        .child(text(signed(x.impact)).font(NUMERAL).color(p.text))
        .child(
            text(format!(
                "Average {}per game ({} games, {}\u{2013}{})",
                if c.compact() { "" } else { "contribution " },
                x.games,
                x.wins,
                x.losses
            ))
            .font(ty::SMALL)
            .color(p.faint)
            .truncate()
            .mt(8.0),
        );
    el().key(format!("star-{}", x.name))
        .min_w(0.0)
        .h(H)
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.panel)
        .border(1.0, p.line)
        .help(champion_name(c, x.champion))
        .child(art.pin(None, Some(0.0), Some(0.0), None))
        .children(first.then(|| el().pin(Some(0.0), Some(0.0), Some(0.0), None).h(3.0).fill(Color::srgb(GOLD))))
        .child(words)
}

// ---------------------------------------------------------------------------------------------
// Worlds: swings
// ---------------------------------------------------------------------------------------------

const SWING_W: f32 = 300.0;

fn swings(c: &Ctx, worlds: &Worlds) -> El {
    let (pro, p) = (&c.s.proplay, &c.p);
    let choices = std::iter::once((None, "All")).chain(PHASES.map(|(id, name)| (Some(id), name)));
    let filter = segments(choices.map(|(phase, label)| {
        segment("pro-phase", &format!("phase-{label}"), None, Some(label), pro.phase == phase, p, move |s: &mut State, tx: &mut Tx| {
            s.proplay.phase = phase;
            tx.instant();
            tx.scroll_to_instant("swings", 0.0, 0.0);
        })
    }));
    let mut shown: Vec<&Swing> = worlds
        .swings
        .iter()
        .filter(|s| pro.phase.is_none_or(|phase| s.phase == phase))
        .collect();
    shown.sort_by(|a, b| size_of(b).total_cmp(&size_of(a)));
    let strip = shown.len() as f32 * (SWING_W + 16.0) - 16.0;
    let overflows = strip > c.content_w();
    let step = |key: &str, label: &str, turn: f32, by: f32| {
        icon_button(key, &icons::ARROW_RIGHT, label, p, move |_: &mut State, tx: &mut Tx| {
            tx.read_scroll_offset("swings", move |_: &mut State, at, tx| {
                if let Some(at) = at {
                    let x = at.target.map_or(at.offset[0], |to| to[0]);
                    tx.scroll_to("swings", (x + by * (SWING_W + 16.0)).clamp(0.0, at.max[0]), 0.0);
                }
            });
        })
        .rotate(turn)
        .opacity(if overflows { 1.0 } else { 0.35 })
    };
    let control = row()
        .shrink_by(0.0)
        .gap(8.0)
        .items_center()
        .child(filter)
        .child(step("swings-back", "Previous swings", PI, -2.0))
        .child(step("swings-on", "More swings", 0.0, 2.0));
    let list = row()
        .key("swings")
        .w_full()
        .scroll_x()
        .scroll_edge_fade(48.0)
        .child(row().shrink_by(0.0).gap(16.0).children(shown.into_iter().map(|s| swing_card(c, s))));
    col()
        .w_full()
        .gap(24.0)
        .child(part("part-swings", "Biggest swings", "", Some(control), p))
        .child(list)
}

fn swing_card(c: &Ctx, s: &Swing) -> El {
    // The minutes before a play, so its size reads against what came before.
    const LEAD_MS: f32 = 240_000.0;
    const TAIL_MS: f32 = 30_000.0;
    let p = &c.p;
    let (team, foe) = (s.game.team(s.side), s.game.team(s.side.other()));
    let won = s.game.winner == s.side;
    let end = s.curve.last().map_or(0.0, |point| point[0]);
    let picture = Graph {
        curve: s.curve.clone(),
        from: (s.band_start - LEAD_MS).max(0.0),
        to: (s.end as f32 + TAIL_MS).min(end),
        top: s.side,
        line: 2.0,
        band: Some([s.band_start, s.end as f32]),
        dots: vec![(s.band_start, Dot::Before)],
        ground: p.panel,
    };
    let taken = |label: String, good: bool| {
        let (ink, ground) = if good { (p.good, p.teal) } else { (p.bad, p.bad.alpha(0.07)) };
        row()
            .h(24.0)
            .px(8.0)
            .items_center()
            .shrink_by(0.0)
            .radius(4.0)
            .fill(ground)
            .child(text(label).font(TextStyle::new(12.0, 700.0)).color(ink))
    };
    let takings = row()
        .w_full()
        .h(54.0)
        .px(16.0)
        .flex_wrap()
        .align_content(AlignContent::Start)
        .gap(6.0)
        .children((s.kills > 0).then(|| taken(count(s.kills, "kill"), true)))
        .children((s.deaths > 0).then(|| taken(format!("{} lost", s.deaths), false)))
        .children(s.objectives.iter().map(|o| taken(capitalised(o), true)));
    let head = row()
        .w_full()
        .px(16.0)
        .justify_between()
        .child(
            col()
                .gap(4.0)
                .child(eyebrow(&format!("{} game \u{b7} {}", phase_name(s), clock(s.start)), p.faint))
                .child(text(signed(size_of(s))).font(PLAY).color(p.good))
                .child(
                    text(format!("{}: {} \u{2192} {}", team_tag(team), percent(s.before), percent(s.after)))
                        .font(ty::NUM_SMALL)
                        .color(p.faint),
                ),
        )
        .child(
            col()
                .w(72.0)
                .shrink_by(0.0)
                .items_center()
                .gap(7.0)
                .child(
                    el().size(54.0, 54.0)
                        .radius(10.0)
                        .center()
                        .border(2.0, p.good)
                        .child(champion(c, s.champion, 50.0)),
                )
                .child(text(&s.player).font(ty::LABEL_STRONG).color(p.text).max_w_full().truncate()),
        );
    pressable(
        col()
            .key(format!("swing-{}-{}-{}", s.game.series, s.game.number, s.start))
            .w(SWING_W)
            .shrink_by(0.0)
            .pt(17.0)
            .pb(14.0)
            .gap(14.0)
            .radius(12.0)
            .clip_rounded(12.0)
            .fill(p.panel)
            .border(1.0, p.line),
        p,
        opens(&s.game, Some(s.start), &format!("swing-{}-{}-{}", s.game.series, s.game.number, s.start)),
    )
    .press_scale(0.985)
    .hover_border(p.outline)
    .label(format!("{team} went from {} to {} against {foe}", percent(s.before), percent(s.after)))
    .child(
        el().pin(Some(0.0), Some(0.0), Some(0.0), None)
            .h(3.0)
            .linear_gradient(FRAC_PI_2, [(0.0, p.bad), (1.0, p.good)]),
    )
    .child(head)
    .child(
        row()
            .w_full()
            .px(16.0)
            .items_center()
            .justify_between()
            .child(matchup(c, team, "vs", foe, 24.0))
            .child(result_mark(won, 20.0, p)),
    )
    .child(row().w_full().pl(16.0).child(graph(picture, p).size(SWING_W - 17.0, 108.0).label(graph_label(&s.game, s.side))))
    .child(takings)
}

// ---------------------------------------------------------------------------------------------
// Worlds: comebacks
// ---------------------------------------------------------------------------------------------

fn comebacks(c: &Ctx, worlds: &Worlds) -> El {
    let p = &c.p;
    let (first, rest) = worlds.comebacks.split_at(1);
    col()
        .w_full()
        .gap(16.0)
        .child(part("part-comebacks", "Biggest comebacks", "Lowest win probability of the team that went on to win", None, p))
        .child(top_comeback(c, &first[0]))
        .children((!rest.is_empty()).then(|| {
            el().w_full()
                .equal_columns(rest.len().min(4))
                .gap(16.0)
                .children(rest.iter().map(|b| comeback_card(c, b)))
        }))
}

fn comeback_graph(b: &Comeback, line: f32, p: &Palette) -> El {
    let picture = Graph {
        curve: b.curve.clone(),
        from: 0.0,
        to: b.curve.last().map_or(1.0, |point| point[0]),
        top: b.game.winner,
        line,
        band: None,
        dots: vec![(b.at as f32, Dot::Low)],
        ground: p.panel,
    };
    graph(picture, p).label(graph_label(&b.game, b.game.winner))
}

fn top_comeback(c: &Ctx, b: &Comeback) -> El {
    let p = &c.p;
    let (winner, loser) = (b.game.team(b.game.winner), b.game.team(b.game.winner.other()));
    let words = if c.compact() { 320.0 } else { 340.0 };
    let w = c.content_w() - words - 32.0 - 2.0 * 33.0;
    let duration = b.curve.last().map_or(1, |point| point[0] as i64);
    let key = format!("comeback-{}-{}", b.game.series, b.game.number);
    card(p)
        .key(&key)
        .padding(32.0)
        .child(
            row()
                .w_full()
                .gap(32.0)
                .items_center()
                .child(
                    col()
                        .w(words)
                        .shrink_by(0.0)
                        .child(eyebrow("Comeback of the tournament", p.faint))
                        .child(chance_figure(b.low, LOW, p.bad).mt(12.0))
                        .child(
                            text(format!("{winner}'s lowest chance to win, at {}", clock(b.at)))
                                .font(ty::BODY)
                                .color(p.muted)
                                .wrap()
                                .mt(12.0),
                        )
                        .child(
                            row()
                                .mt(16.0)
                                .w_full()
                                .gap(10.0)
                                .items_center()
                                .child(logo(c, winner, 32.0))
                                .child(text(winner).font(STRONG).color(p.text).shrink_by(0.0))
                                .child(text(format!("beat {loser}")).font(ty::BODY).color(p.faint).truncate().help_when_truncated(loser)),
                        )
                        .child(row().mt(22.0).child(onward("review-comeback", "Review game", p, opens(&b.game, Some(b.at), &key)))),
                )
                .child(
                    col()
                        .gap(8.0)
                        .child(comeback_graph(b, 2.0, p).size(w, 230.0))
                        .child(time_axis(duration, w, p)),
                ),
        )
}

fn comeback_card(c: &Ctx, b: &Comeback) -> El {
    let p = &c.p;
    let (winner, loser) = (b.game.team(b.game.winner), b.game.team(b.game.winner.other()));
    let key = format!("comeback-{}-{}", b.game.series, b.game.number);
    pressable(card(p).key(&key).padding(20.0).gap(10.0), p, opens(&b.game, Some(b.at), &key))
        .press_scale(0.985)
        .hover_border(p.outline)
        .label(format!("{winner} beat {loser} from {}", percent(b.low)))
        .child(
            col()
                .gap(4.0)
                .child(chance_figure(b.low, black(44.0, -2.2, 44.0), p.bad))
                .child(text("lowest chance to win").font(ty::NUM_TINY).color(p.faint)),
        )
        .child(matchup(c, winner, "beat", loser, 24.0))
        .child(comeback_graph(b, 1.75, p).w_full().h(76.0))
        .child(
            row()
                .w_full()
                .items_center()
                .gap(5.0)
                .child(text("Low point").font(ty::LABEL).color(p.faint))
                .child(text(clock(b.at)).font(ty::NUM).color(p.text))
                .child(el().grow(1.0))
                .child(review_link(p)),
        )
}

// ---------------------------------------------------------------------------------------------
// Worlds: drafts
// ---------------------------------------------------------------------------------------------

/// The side a draft hurt, with its chance before and after. Both are rounded to what is shown, so
/// the change between them adds up on screen.
fn hurt(before: f32, after: f32) -> (Side, f32, f32) {
    let side = if after <= before { Side::Blue } else { Side::Red };
    let shown = |blue: f32| (side.chance(blue) * 1000.0).round() / 1000.0;
    (side, shown(before), shown(after))
}

fn drafts(c: &Ctx, worlds: &Worlds) -> El {
    let (pro, p) = (&c.s.proplay, &c.p);
    let gap = pro.by_gap;
    let toggle = segments([(true, "gap", "Gap after the draft"), (false, "change", "Change in champ select")].map(
        |(by_gap, key, label)| {
            segment("pro-drafts", &format!("drafts-{key}"), None, Some(label), gap == by_gap, p, move |s: &mut State, tx: &mut Tx| {
                s.proplay.by_gap = by_gap;
                tx.instant();
            })
        },
    ));
    let weight = |g: &Game| (g.after_draft - if gap { 0.5 } else { g.before_draft }).abs();
    let mut all: Vec<&Game> = worlds.series.iter().flat_map(|s| &s.games).collect();
    all.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
    all.truncate(DRAFTS_SHOWN);
    let note = if gap { "The most one-sided games before they started" } else { "How much champ select moved the pre-game win probability" };
    let last = all.len().saturating_sub(1);
    let rows = all.iter().enumerate().map(|(i, g)| draft_line(c, g, gap, i < last));
    col()
        .w_full()
        .gap(16.0)
        .child(part("part-drafts", "Lost in champ select?", note, None, p))
        .children(all.first().map(|g| top_draft(c, g, gap, toggle)))
        .child(eyebrow(if gap { "Biggest gaps" } else { "Biggest changes" }, p.faint).mt(8.0))
        .child(card(p).clip_rounded(12.0).children(rows))
        .child(
            text("Pre-game win probabilities combine Coachless's draft model with the LoL Esports Global Power Rankings of 4 October 2026, before Worlds.")
                .font(ty::LABEL)
                .color(p.faint)
                .wrap(),
        )
}

fn top_draft(c: &Ctx, g: &Game, gap: bool, toggle: El) -> El {
    let p = &c.p;
    let middle_w = if c.compact() { 196.0 } else { 250.0 };
    let w = (c.content_w() - 58.0 - middle_w - 48.0) / 2.0;
    let tile = (w - 4.0 * 8.0) / 5.0;
    let team = |side: Side| {
        let name = g.info.team(side);
        let color = side_color(side, p);
        let won = g.info.winner == side;
        let title = text(name).font(STRONG).color(p.text).truncate().help_when_truncated(name);
        let title = if side == Side::Blue {
            row().child(logo(c, name, 28.0)).child(title).child(result_mark(won, 18.0, p))
        } else {
            row().justify_end().child(result_mark(won, 18.0, p)).child(title).child(logo(c, name, 28.0))
        };
        let tiles = g.champions(side).iter().map(|&id| {
            let name = champion_name(c, id);
            let art = c.loading_art(&champion_key(c, id), &name, tile - 4.0, 152.0, 6.0);
            col()
                .w(tile)
                .gap(7.0)
                .items_center()
                .child(
                    el().size(tile, 156.0)
                        .shrink_by(0.0)
                        .radius(8.0)
                        .center()
                        .border(2.0, color)
                        .child(art.opacity(if won { 1.0 } else { 0.55 })),
                )
                .child(text(&name).font(ty::SMALL).color(p.faint).max_w_full().truncate().help_when_truncated(&name))
        });
        col()
            .w(w)
            .shrink_by(0.0)
            .gap(12.0)
            .child(title.w_full().gap(10.0).items_center())
            .child(row().gap(8.0).children(tiles))
    };
    let middle = col().w(middle_w).shrink_by(0.0).items_center();
    let middle = if gap {
        middle.gap(12.0).child(eyebrow("After the draft", p.faint)).child(odds(c, g, Side::Blue, black(28.0, -1.1, 32.0), None))
    } else {
        let (side, before, after) = hurt(g.before_draft, g.after_draft);
        middle
            .child(eyebrow("Change in champ select", p.faint))
            .child(text(signed(after - before)).font(black(44.0, -1.8, 46.0)).color(p.bad).mt(10.0))
            .child(
                text(format!("{} {} \u{2192} {}", team_tag(g.info.team(side)), percent(before), percent(after)))
                    .font(VALUE)
                    .color(p.text)
                    .mt(8.0),
            )
            .child(
                text("Before \u{2192} after the draft, with power rankings")
                    .font(ty::NUM_TINY)
                    .color(p.faint)
                    .wrap()
                    .align(Align::Center)
                    .mt(6.0),
            )
    };
    card(p)
        .padding(28.0)
        .gap(18.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(eyebrow(if gap { "Biggest gap after the draft" } else { "Biggest change in champ select" }, p.faint))
                .child(toggle),
        )
        .child(row().w_full().gap(24.0).items_center().child(team(Side::Blue)).child(middle).child(team(Side::Red)))
}

fn draft_line(c: &Ctx, g: &Game, gap: bool, ruled: bool) -> El {
    /// Longer names don't fit their column.
    const LONG_NAME: usize = 15;
    let p = &c.p;
    let names = if c.compact() { 90.0 } else { 160.0 };
    let team = |side: Side| {
        let name = g.info.team(side);
        let words = text(if c.compact() || name.len() > LONG_NAME { team_tag(name) } else { name }).font(VALUE).color(p.text).truncate().help(name);
        let cell = row().w(names).shrink_by(0.0).gap(8.0).items_center();
        if side == Side::Blue {
            cell.child(logo(c, name, 24.0)).child(words)
        } else {
            cell.justify_end().child(words).child(logo(c, name, 24.0))
        }
    };
    let middle = if gap {
        odds(c, g, Side::Blue, VALUE, Some(18.0)).max_w(240.0)
    } else {
        let (side, before, after) = hurt(g.before_draft, g.after_draft);
        col()
            .items_center()
            .gap(2.0)
            .child(
                text(format!("{} {}", team_tag(g.info.team(side)), signed(after - before)))
                    .font(VALUE)
                    .color(p.bad),
            )
            .child(text(format!("{} \u{2192} {}", percent(before), percent(after))).font(ty::NUM_SMALL).color(p.muted))
    };
    let key = format!("draft-{}-{}", g.info.series, g.info.number);
    pressable(
        row().key(&key).w_full().h(76.0).px(24.0).gap(16.0).items_center().border_sides([0.0, 0.0, f32::from(ruled), 0.0], p.line),
        p,
        opens(&g.info, None, &key),
    )
    .press_scale(1.0)
    .focus_ring(1.5, -2.0, p.good)
    .label(format!("Open game {}, {} against {}", g.info.number, g.info.blue, g.info.red))
    .child(team(Side::Blue))
    .child(champions(c, g.champions(Side::Blue), 28.0))
    .child(row().grow(1.0).shrink().justify_center().child(middle))
    .child(champions(c, g.champions(Side::Red), 28.0))
    .child(team(Side::Red))
}

/// Both teams' chances after the draft over a split bar, `left` first. `marks` adds who won.
fn odds(c: &Ctx, g: &Game, left: Side, style: TextStyle, marks: Option<f32>) -> El {
    let p = &c.p;
    let share = left.chance(g.after_draft).clamp(0.0, 1.0);
    let mark = |side: Side| marks.map(|size| result_mark(g.info.winner == side, size, p));
    let figure = |v: f32, color: Color| text(percent(v)).font(style).color(color).shrink_by(0.0);
    let values = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(row().gap(5.0).items_center().child(figure(share, p.good)).children(mark(left)))
        .child(row().gap(5.0).items_center().children(mark(left.other())).child(figure(1.0 - share, p.bad)));
    let bar = canvas_with({
        let p = *p;
        move |[w, h], _| {
            let cut = (w * share).clamp(3.0, w - 3.0);
            Shape::new()
                .rounded_rect_corners([0.0, 3.0, cut - 1.0, h - 6.0], [2.0, 0.0, 0.0, 2.0], p.good)
                .rounded_rect_corners([cut + 1.0, 3.0, w - cut - 1.0, h - 6.0], [0.0, 2.0, 2.0, 0.0], p.bad)
                .rect([w / 2.0 - 0.5, 0.0, 1.0, h], p.muted)
        }
    });
    col().w_full().gap(4.0).child(values).child(bar.w_full().h(14.0).a11y_hidden())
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
        let label = day_label(&LocalTime::at(s.started), s.started);
        match days.last_mut() {
            Some((day, list)) if *day == label => list.push(s),
            _ => days.push((label, vec![s])),
        }
    }
    days.reverse();
    days
}

fn matches(c: &Ctx, worlds: &Worlds) -> El {
    const TILE: f32 = 112.0;
    let p = &c.p;
    let days = days(&worlds.series);
    let open = days.iter().position(|(day, _)| Some(day) == c.s.proplay.day.as_ref()).unwrap_or(0);
    let games: usize = worlds.series.iter().map(|s| s.games.len()).sum();
    let tiles = days.iter().enumerate().map(|(i, (day, series))| {
        let on = i == open;
        let games: usize = series.iter().map(|s| s.games.len()).sum();
        let choice = day.clone();
        pressable(
            col()
                .key(format!("day-{day}"))
                .min_w(0.0)
                .padding(10.0)
                .gap(3.0)
                .radius(12.0)
                .fill(if on { p.raised } else { p.panel })
                .border(1.0, if on { p.faint } else { p.line }),
            p,
            move |s: &mut State, tx: &mut Tx| {
                s.proplay.day = Some(choice.clone());
                tx.instant();
            },
        )
        .checked(on)
        .child(text(day).font(ty::LABEL_STRONG).color(p.text).truncate())
        .child(text(count(games as i64, "game")).font(ty::SMALL).color(p.faint))
    });
    let columns = if c.compact() { 1 } else { 2 };
    col()
        .key("matches")
        .w_full()
        .gap(16.0)
        .child(part("part-matches", "Every match", &format!("{games} games \u{b7} {} series", worlds.series.len()), None, p))
        .child(el().w_full().equal_columns(((c.content_w() + 8.0) / TILE) as usize).gap(8.0).children(tiles))
        .children(days.get(open).map(|(_, series)| {
            el().w_full().equal_columns(columns).gap(16.0).items_start().children(series.iter().map(|s| series_card(c, s)))
        }))
}

fn series_card(c: &Ctx, s: &Series) -> El {
    let p = &c.p;
    let ahead = usize::from(s.score[1] > s.score[0]);
    let team = |i: usize| {
        let (name, lost) = (&s.teams[i], i != ahead);
        let words = text(if c.compact() { name } else { team_tag(name) })
            .font(black(16.0, 0.0, 22.0))
            .color(if lost { p.faint } else { p.text })
            .truncate();
        let mark = logo(c, name, 28.0).opacity(if lost { 0.45 } else { 1.0 });
        let cell = row().grow(1.0).shrink().flex_basis(0.0).gap(8.0).items_center();
        if i == 0 { cell.child(mark).child(words) } else { cell.justify_end().child(words).child(mark) }
    };
    let head = row()
        .w_full()
        .px(18.0)
        .py(16.0)
        .gap(10.0)
        .items_center()
        .label(format!("{} {}, {} {}, best of {}", s.teams[0], s.score[0], s.teams[1], s.score[1], s.best_of))
        .child(team(0))
        .child(
            col()
                .shrink_by(0.0)
                .items_center()
                .gap(3.0)
                .child(text(format!("{} \u{2013} {}", s.score[0], s.score[1])).font(SCORE).color(p.text))
                .child(eyebrow(&format!("Best of {}", s.best_of), p.faint)),
        )
        .child(team(1));
    card(p).key(format!("series-{}", s.id)).clip_rounded(12.0).child(head).children(s.games.iter().map(|g| match_game(c, s, g)))
}

fn match_game(c: &Ctx, s: &Series, g: &Game) -> El {
    let p = &c.p;
    // Teams swap sides between games but keep their place in the row.
    let left = if g.info.blue == s.teams[0] { Side::Blue } else { Side::Red };
    let size = if c.compact() { 28.0 } else { 22.0 };
    let tag = |side: Side| {
        text(team_tag(g.info.team(side)))
            .font(ty::LABEL_STRONG)
            .color(if g.info.winner == side { p.text } else { p.faint })
            .truncate()
    };
    let key = format!("game-{}-{}", g.info.series, g.info.number);
    pressable(
        col().key(&key).w_full().px(18.0).pt(10.0).pb(12.0).gap(6.0).border_sides([1.0, 0.0, 0.0, 0.0], p.line),
        p,
        opens(&g.info, None, &key),
    )
    .press_scale(1.0)
    .focus_ring(1.5, -2.0, p.good)
    .label(format!("Open game {}, {} against {}", g.info.number, g.info.blue, g.info.red))
    .child(
        row()
            .w_full()
            .items_center()
            .justify_between()
            .child(eyebrow(&format!("Game {} \u{b7} {}", g.info.number, clock(g.duration)), p.faint))
            .child(review_link(p)),
    )
    .child(
        row()
            .w_full()
            .gap(10.0)
            .items_center()
            .child(row().w(38.0).shrink_by(0.0).child(tag(left)))
            .child(champions(c, g.champions(left), size))
            .child(el().grow(1.0).shrink().child(odds(c, g, left, ty::NUM, Some(16.0))).help("Win probability after the draft"))
            .child(champions(c, g.champions(left.other()), size))
            .child(row().w(38.0).shrink_by(0.0).justify_end().child(tag(left.other()))),
    )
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
            segment("pro-game", &format!("number-{n}"), None, Some(&format!("Game {n}")), n == g.number, p, opens(&other.info, None, &g.from))
        }))
    });
    let bar = row()
        .w_full()
        .h(CONTROL_H)
        .items_center()
        .justify_between()
        .child(back_button("back", "Worlds 2026", p, close_game).self_center())
        .children(others);
    let top = col().w_full().pt(TITLEBAR_H).child(bar);
    match (&g.replay, unavailable(c, g.error.as_deref())) {
        (_, Some(message)) => c.page(top.child(message)),
        (Some(r), None) => replay_page(c, g, r, top),
        (None, None) => c.page(top.child(c.loading("Loading the game", "Fetching the replay from Coachless."))),
    }
}

/// The champion of whoever moved the game most on one side.
fn star(r: &Replay, side: Side) -> Option<i64> {
    let last = r.frames.last()?;
    let own = r.players.iter().zip(&last.players).filter(|(x, _)| x.side == side);
    own.max_by(|a, b| a.1.impact.total_cmp(&b.1.impact)).map(|(x, _)| x.champion)
}

fn replay_page(c: &Ctx, g: &OpenGame, r: &Replay, top: El) -> El {
    const GAP: f32 = 14.0;
    const STAGE: f32 = 430.0;
    let p = &c.p;
    let map_w = if c.compact() { 300.0 } else { 340.0 };
    let frame = r.frame_at(g.at);
    let glow = |side: Side, x: f32| {
        let color = side_color(side, p);
        el().pin(Some(0.0), Some(0.0), Some(0.0), None).h(STAGE).inert().radial_gradient(
            [x, 0.45],
            [c.w * 0.4, STAGE * 0.55],
            [(0.0, color.alpha(0.09)), (1.0, color.alpha(0.0))],
        )
    };
    let art = |side: Side| {
        let mirrored = side == Side::Red;
        let art = side_art(c, star(r, side)?, [c.w * 0.44, STAGE], 0.32, mirrored);
        Some(if mirrored { art.pin(None, Some(0.0), Some(0.0), None) } else { art.absolute(0.0, 0.0) })
    };
    let console = row()
        .w_full()
        .gap(GAP)
        .child(scoreboard(c, r, frame, g.at, Side::Blue))
        .child(
            col()
                .w(map_w)
                .shrink_by(0.0)
                .gap(8.0)
                .child(latest(r, g.at, p))
                .child(map(c, r, frame, map_w))
                .child(standing(r, g.at, p)),
        )
        .child(scoreboard(c, r, frame, g.at, Side::Red));
    let replay = col().w_full().gap(GAP).child(chart(c, g, r)).child(console);
    let body = col()
        .w_full()
        .pt(48.0)
        .pb(56.0)
        .gap(56.0)
        .child(replay)
        .child(contributions(c, g, r))
        .child(play_by_play(c, g, r))
        .child(draft(c, r));
    col()
        .key("replay")
        .w_full()
        .child(glow(Side::Blue, 0.18))
        .child(glow(Side::Red, 0.82))
        .children(art(Side::Blue))
        .children(art(Side::Red))
        .child(c.page(top.child(versus(c, r))))
        .child(c.page(body))
}

fn versus(c: &Ctx, r: &Replay) -> El {
    let p = &c.p;
    let team = |side: Side| contender(c, r.info.team(side), Some(side), r.info.winner == side, 104.0);
    let vod = r.vod.clone().map(|url| {
        button("vod", Some(&PLAY_ICON), "Watch the video", p, move |s: &mut State, tx: &mut Tx| browse(s, &url, tx)).mt(18.0)
    });
    let facts = col()
        .w(if c.compact() { 330.0 } else { 360.0 })
        .shrink_by(0.0)
        .items_center()
        .child(eyebrow(&format!("Game {} \u{b7} Best of {}", r.info.number, r.best_of), p.faint))
        .child(text(clock(r.duration)).font(LENGTH).color(p.text).mt(10.0))
        .child(text(short_date(&LocalTime::at(r.started))).font(ty::BODY).color(p.faint).mt(8.0))
        .child(carry(c, r.best_champion, "Biggest contribution:", &r.best_player, Some(r.best_impact)).mt(14.0))
        .children(vod);
    row().w_full().pt(24.0).items_center().child(team(Side::Blue)).child(facts).child(team(Side::Red))
}

fn chart(c: &Ctx, g: &OpenGame, r: &Replay) -> El {
    const AXIS: f32 = 54.0;
    const MARK: f32 = 22.0;
    const PAD: f32 = 20.0;
    let p = &c.p;
    let h = if c.h < 760.0 { 190.0 } else { 240.0 };
    let w = c.content_w() - 2.0 * PAD - AXIS;
    let x = |t: i64| t as f32 / r.duration as f32 * w;
    let y = |blue: f32| GRAPH_PAD + (1.0 - blue) * (h - 2.0 * GRAPH_PAD);
    let blue = sample(&r.curve, g.at as f32);
    let ahead = if blue >= 0.5 { Side::Blue } else { Side::Red };
    let current = g
        .moment
        .or_else(|| r.moments.iter().position(|m| m.start <= g.at && g.at < m.end))
        .and_then(|i| r.moments.get(i));

    let now = row()
        .gap(8.0)
        .items_center()
        .shrink_by(0.0)
        .child(text(clock(g.at)).font(ty::NUM_SMALL).color(p.faint))
        .child(logo(c, r.info.team(ahead), 18.0))
        .child(
            text(format!("{} {}", team_tag(r.info.team(ahead)), percent(ahead.chance(blue))))
                .font(VALUE)
                .color(side_color(ahead, p)),
        );

    let axis = |label: &str, top: f32| {
        row().absolute(0.0, top).h(16.0).items_center().child(text(label).font(ty::NUM_TINY).color(p.faint))
    };
    let team = |side: Side, top: f32| {
        row()
            .absolute(0.0, top)
            .h(16.0)
            .gap(5.0)
            .items_center()
            .child(logo(c, r.info.team(side), 16.0))
            .child(text(team_tag(r.info.team(side))).font(ty::BADGE).color(side_color(side, p)))
    };
    let scale = el()
        .size(AXIS, h)
        .shrink_by(0.0)
        .child(team(Side::Blue, 0.0))
        .child(axis("50%", h / 2.0 - 8.0))
        .child(team(Side::Red, h - 16.0));
    let marks = spread(r.moments.iter().map(|m| x(m.end)).collect(), MARK + 3.0, w);
    let plot = el()
        .key("win-chart")
        .size(w, h)
        .shrink_by(0.0)
        .cursor(Cursor::Pointer)
        .focus_ring(1.5, 2.0, p.good)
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
                    line: 2.0,
                    band: current.map(|m| [m.start as f32, m.end as f32]),
                    dots: Vec::new(),
                    ground: p.panel,
                },
                p,
            )
            .absolute(0.0, 0.0)
            .size(w, h)
            .inert(),
        )
        .child(el().key("playhead").absolute(x(g.at) - 0.75, 0.0).size(1.5, h).fill(p.text).inert())
        .children(r.moments.iter().zip(marks).enumerate().map(|(i, (m, left))| {
            let on = g.moment == Some(i);
            let color = side_color(m.side, p);
            let at = m.end;
            pressable(
                el().key(format!("mark-{i}"))
                    .absolute(left - MARK / 2.0, y(m.after).clamp(MARK / 2.0, h - MARK / 2.0) - MARK / 2.0)
                    .size(MARK, MARK)
                    .radius(MARK / 2.0)
                    .center()
                    .fill(if on { color } else { p.panel })
                    .border(1.5, color),
                p,
                move |s: &mut State, tx: &mut Tx| {
                    seek(s, at, Some(i));
                    tx.instant();
                },
            )
            .label(moment_label(m.label.as_str(), at, m.gain, r.info.team(m.side)))
            .help(moment_label(m.label.as_str(), at, m.gain, r.info.team(m.side)))
            .child(text((i + 1).to_string()).font(ty::BADGE).color(if on { p.ink } else { p.text }))
        }));
    let body = col()
        .w_full()
        .px(PAD)
        .pt(18.0)
        .pb(16.0)
        .gap(16.0)
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(row().child(scale).child(plot))
                .child(row().pl(AXIS).child(time_axis(r.duration, w, p))),
        )
        .child(transport(g, r, p))
        .child(moments(c, g, r));
    module(module_head("Win probability", "Drag to move through the game", Some(now), p), body, p)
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
        .child(
            accent_button(
                "play",
                Some(if playing { &PAUSE_ICON } else { &PLAY_ICON }),
                if playing { "Pause" } else { "Play" },
                p,
                toggle_play,
            )
            // As wide as "Pause", so nothing beside it moves.
            .w(98.0),
        )
        .child(icon_button("previous", &PREVIOUS_ICON, "Previous event", p, |s: &mut State, tx: &mut Tx| step_event(s, false, tx)))
        .child(icon_button("next", &NEXT_ICON, "Next event", p, |s: &mut State, tx: &mut Tx| step_event(s, true, tx)))
        .child(
            row()
                .pl(8.0)
                .gap(5.0)
                .child(text(clock(g.at)).font(VALUE).color(p.text))
                .child(text(format!("/ {}", clock(r.duration))).font(ty::NUM).color(p.faint)),
        )
        .child(el().grow(1.0))
        .child(speeds)
}

/// The plays that moved the game most. Pressing one goes to it.
fn moments(c: &Ctx, g: &OpenGame, r: &Replay) -> El {
    const NARROWEST: f32 = 118.0;
    let p = &c.p;
    let rim = col().w_full().pt(16.0).border_sides([1.0, 0.0, 0.0, 0.0], p.line);
    let n = r.moments.len();
    if n == 0 {
        return rim.child(text("Nothing in this game stood out.").font(ty::BODY).color(p.muted));
    }
    let fits = (c.content_w() - 40.0 + 8.0) / (NARROWEST + 8.0);
    let columns = if n as f32 <= fits { n.max(5) } else { n.div_ceil(2) };
    rim.child(el().w_full().equal_columns(columns).gap(8.0).children(r.moments.iter().enumerate().map(|(i, m)| {
        let on = g.moment == Some(i);
        let (color, team) = (side_color(m.side, p), r.info.team(m.side));
        let start = m.start;
        pressable(
            col()
                .key(format!("moment-{i}"))
                .min_w(0.0)
                .px(8.0)
                .py(10.0)
                .gap(4.0)
                .items_center()
                .radius(12.0)
                .fill(if on { p.raised } else { p.bg })
                .border(1.0, if on { color } else { p.line }),
            p,
            move |s: &mut State, tx: &mut Tx| {
                seek(s, start, Some(i));
                tx.instant();
            },
        )
        .checked(on)
        .label(moment_label(&m.label, m.start, m.gain, team))
        .child(text(format!("{} \u{b7} {}", i + 1, clock(m.start))).font(ty::NUM_TINY).color(p.faint))
        .child(text(&m.label).font(ty::LABEL_STRONG).color(p.text).max_w_full().truncate().help_when_truncated(&m.label))
        .child(
            row()
                .gap(5.0)
                .items_baseline()
                .child(text(signed(m.gain)).font(ty::NUM).color(color))
                .child(text(team_tag(team)).font(ty::SMALL).color(p.faint)),
        )
    })))
}

/// The last thing that changed the win probability, over the map.
fn latest(r: &Replay, at: i64, p: &Palette) -> El {
    let out = row().w_full().h(48.0).px(14.0).gap(12.0).items_center().radius(12.0).fill(p.panel).border(1.0, p.line);
    let last = r.events.iter().rev().filter(|e| e.at <= at + NEAR_MS).find_map(|e| Some((e, e.gain?)));
    let Some((e, (side, gain))) = last else {
        return out.child(text("Nothing has happened yet").font(ty::LABEL).color(p.faint));
    };
    let name = |i: usize| r.players[i].name.as_str();
    let what = match &e.act {
        Act::Kill { killer: Some(k), victim, .. } => format!("{} killed {}", name(*k), name(*victim)),
        Act::Kill { victim, .. } => format!("{} was executed", name(*victim)),
        Act::Objective(what) => format!("{}: {}", team_tag(r.info.team(e.side)), what.to_lowercase()),
        Act::Item { player, .. } => name(*player).into(),
    };
    let (ink, ground) = match side {
        Side::Blue => (p.good, p.teal),
        Side::Red => (p.bad, p.bad.alpha(0.08)),
    };
    out.child(text(clock(e.at)).font(ty::NUM_SMALL).color(p.faint).shrink_by(0.0))
        .child(text(&what).font(ty::LABEL_STRONG).color(p.text).truncate().help_when_truncated(&what).grow(1.0).shrink())
        .child(
            el().h(24.0).px(8.0).center().shrink_by(0.0).radius(8.0).fill(ground).child(text(signed(gain)).font(ty::NUM).color(ink)),
        )
}

/// Both teams' chances at this point, under the map.
fn standing(r: &Replay, at: i64, p: &Palette) -> El {
    let blue = sample(&r.curve, at as f32).clamp(0.0, 1.0);
    let figure = |v: f32, side: Side, w: f32| row().w(w).shrink_by(0.0).child(text(percent(v)).font(STRONG).color(side_color(side, p)));
    let palette = *p;
    let bar = canvas_with(move |[w, h], _| {
        let cut = w * blue;
        Shape::new()
            .rounded_rect([0.0, 0.0, w, h], h / 2.0, palette.bad)
            .rounded_rect_corners([0.0, 0.0, cut, h], [h / 2.0, 0.0, 0.0, h / 2.0], palette.good)
            .rect([cut - 1.0, 0.0, 2.0, h], palette.panel)
    });
    col()
        .w_full()
        // Fills what the map leaves of the boards' height.
        .grow(1.0)
        .justify_center()
        .px(14.0)
        .pt(10.0)
        .pb(12.0)
        .gap(5.0)
        .radius(12.0)
        .fill(p.panel)
        .border(1.0, p.line)
        .child(eyebrow("Win probability", p.faint))
        .child(
            row()
                .w_full()
                .gap(12.0)
                .items_center()
                .child(figure(blue, Side::Blue, 60.0))
                .child(bar.h(6.0).grow(1.0).shrink().a11y_hidden())
                .child(figure(1.0 - blue, Side::Red, 60.0).justify_end()),
        )
}

/// One team's players as they stood at the chosen time.
fn scoreboard(c: &Ctx, r: &Replay, frame: &Frame, at: i64, side: Side) -> El {
    const FACE: f32 = 40.0;
    let p = &c.p;
    let team = r.info.team(side);
    let totals = frame.totals(side);
    let gold = |n: i64| format!("{:.1}K", n as f64 / 1000.0);
    let counted = |n: i64, one: &str| {
        row()
            .gap(4.0)
            .shrink_by(0.0)
            .child(text(n.to_string()).font(ty::NUM_SMALL).color(p.text))
            .child(text(if n == 1 { one.to_string() } else { format!("{one}s") }).font(ty::SMALL).color(p.faint))
    };
    let head = col()
        .w_full()
        .px(14.0)
        .py(10.0)
        .gap(6.0)
        .fill(p.raised)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .items_center()
                .child(logo(c, team, 28.0))
                .child(text(team_tag(team)).font(STRONG).color(p.text).truncate().grow(1.0).shrink())
                .child(text(format!("{} gold", gold(totals.gold))).font(ty::NUM_SMALL).color(p.muted).shrink_by(0.0))
                .child(
                    row()
                        .min_w(34.0)
                        .justify_end()
                        .shrink_by(0.0)
                        .help("Kills")
                        .child(text(totals.kills.to_string()).font(black(26.0, -0.8, 28.0)).color(side_color(side, p))),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .child(counted(totals.towers, "tower"))
                .child(counted(totals.dragons, "dragon"))
                .child(counted(totals.barons, "baron"))
                .child(counted(totals.grubs, "grub")),
        );
    let rows = r.players.iter().zip(&frame.players).filter(|(x, _)| x.side == side).map(|(x, now)| {
        let dead = now.respawn.map(|back| ((back - at) as f32 / 1000.0).round().max(0.0));
        let face = el()
            .size(FACE, FACE)
            .shrink_by(0.0)
            .child(champion(c, x.champion, FACE).opacity(if dead.is_some() { 0.3 } else { 1.0 }))
            .children(dead.map(|s| {
                el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .center()
                    .inert()
                    .label(format!("Back in {s} seconds"))
                    .child(text(s.to_string()).font(VALUE).color(p.text))
            }))
            .child(
                el().pin(None, None, Some(-4.0), Some(-4.0))
                    .h(17.0)
                    .min_w(20.0)
                    .px(3.0)
                    .center()
                    .radius(4.0)
                    .fill(p.bg)
                    .border(1.0, p.outline)
                    .label(format!("Level {}", now.level))
                    .child(text(now.level.to_string()).font(ty::BADGE).color(p.text)),
            );
        row()
            .key(format!("player-{}", x.name))
            .w_full()
            .grow(1.0)
            .min_h(78.0)
            .px(14.0)
            .py(8.0)
            .gap(12.0)
            .items_center()
            .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
            .child(face)
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .gap(3.0)
                    .child(
                        row()
                            .gap(6.0)
                            .items_center()
                            .child(role_icon_el(x.role, 13.0, p.faint).help(x.role.label()))
                            .child(text(&x.name).font(ty::LABEL_STRONG).color(p.text).truncate().help_when_truncated(&x.name)),
                    )
                    .child(
                        row()
                            .gap(8.0)
                            .items_baseline()
                            .child(
                                text(format!("{}/{}/{}", now.kills, now.deaths, now.assists)).font(ty::NUM_SMALL).color(p.text).shrink_by(0.0),
                            )
                            .child(
                                text(format!("{} CS \u{b7} {}", now.cs, gold(now.gold)))
                                    .font(ty::NUM_SMALL)
                                    .color(p.faint)
                                    .truncate(),
                            ),
                    )
                    .child(row().gap(3.0).children(now.items.iter().map(|&id| item(c, id, 20.0)))),
            )
            .child(
                col()
                    .shrink_by(0.0)
                    .items_end()
                    .gap(1.0)
                    .help("Win probability this player has added so far. Each kill and objective is shared between everyone who took part.")
                    .child(text(signed(now.impact)).font(VALUE).color(p.text))
                    .child(text("WPA").font(ty::TAG).color(p.faint)),
            )
    });
    card(p)
        .key(if side == Side::Blue { "blue-board" } else { "red-board" })
        .grow(1.0)
        .shrink()
        .flex_basis(0.0)
        .clip_rounded(12.0)
        .child(head)
        .children(rows)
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
    const TOKEN: f32 = 28.0;
    let p = &c.p;
    let places = frame.players.iter().map(|x| [x.place[0] * size, (1.0 - x.place[1]) * size]).collect();
    let mut ground = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).opacity(0.8);
    if let Some(px) = ready_pixels(&c.s.assets.coachless_image(&format!("{COACHLESS_CDN}extra/map.png"))) {
        ground = ground.pixels_fit(px, SurfaceFit::Fill);
    }
    el().key("map")
        .size(size, size)
        .shrink_by(0.0)
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.panel)
        .border(1.0, p.line)
        .label("Where every player is")
        .child(ground)
        .children(separate(places, TOKEN + 2.0, size).into_iter().enumerate().map(|(i, [x, y])| {
            let player = &r.players[i];
            el().key(format!("token-{i}"))
                .absolute(x - TOKEN / 2.0, y - TOKEN / 2.0)
                .size(TOKEN, TOKEN)
                .radius(TOKEN / 2.0)
                .center()
                .fill(p.bg)
                .border(2.0, side_color(player.side, p))
                .opacity(if frame.players[i].respawn.is_some() { 0.35 } else { 1.0 })
                .help(format!("{} on {}", player.name, champion_name(c, player.champion)))
                // The token's own tooltip names the player as well.
                .child(round_champion(c, player.champion, TOKEN - 4.0).inert())
        }))
}

/// What every player added over the game, one line each, with one of them picked out.
fn contributions(c: &Ctx, g: &OpenGame, r: &Replay) -> El {
    const LIST: f32 = 300.0;
    const AXIS: f32 = 40.0;
    const H: f32 = 340.0;
    let p = &c.p;
    let w = c.content_w() - LIST - AXIS - 40.0;
    let lines: Vec<(Curve, Color)> = r.players.iter().map(|x| (x.impact.clone(), side_color(x.side, p))).collect();
    let most = lines.iter().flat_map(|(curve, _)| curve.iter()).map(|point| point[1].abs()).fold(0.05, f32::max);
    // The next 5 points up, so no line touches the edge.
    let top = (most * 20.0).ceil() / 20.0;
    let step = if top > 0.2 { 0.1 } else { 0.05 };
    let levels: Vec<f32> = (1..).map(|i| i as f32 * step).take_while(|v| *v < top + 0.001).flat_map(|v| [v, -v]).collect();
    let marks: Vec<f32> = levels.iter().copied().chain([0.0]).collect();
    let (duration, at, followed) = (r.duration as f32, g.at as f32, g.followed);
    let palette = *p;
    let plot = canvas_with(move |[w, h], _| {
        let y = |v: f32| (1.0 - v / top) * h / 2.0;
        let mut shape = Shape::new();
        for &level in &levels {
            shape = shape.rect([0.0, y(level) - 0.5, w, 1.0], palette.line);
        }
        shape = shape
            .stroke_styled(vec![[0.0, y(0.0)], [w, y(0.0)]], false, 1.0, dashed(4.0, 4.0), palette.rule)
            .rect([at / duration * w - 0.5, 0.0, 1.0, h], palette.rule);
        let line = |shape: Shape, i: usize, width: f32, alpha: f32| {
            let (curve, color) = &lines[i];
            let points: Vec<[f32; 2]> = curve.iter().map(|[t, v]| [t / duration * w, y(*v)]).collect();
            shape.stroke(points, width, color.alpha(alpha))
        };
        for i in (0..lines.len()).filter(|i| followed != Some(*i)) {
            shape = line(shape, i, 1.75, if followed.is_some() { 0.2 } else { 0.55 });
        }
        followed.into_iter().fold(shape, |shape, i| line(shape, i, 3.0, 1.0))
    });
    let level = |v: f32| {
        let label = if v == 0.0 { "0".into() } else { format!("{}{:.0}", if v < 0.0 { '\u{2212}' } else { '+' }, v.abs() * 100.0) };
        row()
            .absolute(0.0, (1.0 - v / top) * H / 2.0 - 8.0)
            .size(AXIS - 10.0, 16.0)
            .justify_end()
            .items_center()
            .child(text(label).font(ty::NUM_TINY).color(p.faint))
    };
    let total = |i: usize| r.frames.last().map_or(0.0, |f| f.players[i].impact);
    let mut order: Vec<usize> = (0..r.players.len()).collect();
    order.sort_by(|&a, &b| total(b).total_cmp(&total(a)));
    let list = col().w(LIST).shrink_by(0.0).py(8.0).border_sides([0.0, 0.0, 0.0, 1.0], p.line).children(order.into_iter().map(|i| {
        let (x, on) = (&r.players[i], g.followed == Some(i));
        pressable(
            row()
                .key(format!("follow-{i}"))
                .w_full()
                .h(38.0)
                .px(16.0)
                .gap(10.0)
                .items_center()
                .fill(if on { p.raised } else { Color::TRANSPARENT }),
            p,
            move |s: &mut State, tx: &mut Tx| {
                if let Some(g) = &mut s.proplay.game {
                    g.followed = (g.followed != Some(i)).then_some(i);
                }
                tx.instant();
            },
        )
        .press_scale(1.0)
        .focus_ring(1.5, -2.0, p.good)
        .checked(on)
        .label(format!("{} on {}, {}", x.name, champion_name(c, x.champion), signed(total(i))))
        .children(on.then(|| el().pin(Some(0.0), Some(0.0), None, Some(0.0)).w(3.0).fill(side_color(x.side, p))))
        .child(champion(c, x.champion, 26.0))
        .child(text(&x.name).font(ty::LABEL_STRONG).color(p.text).truncate())
        .child(el().size(8.0, 8.0).shrink_by(0.0).radius(2.0).fill(side_color(x.side, p)))
        .child(text(team_tag(r.info.team(x.side))).font(ty::SMALL).color(p.faint).grow(1.0))
        .child(text(signed(total(i))).font(VALUE).color(p.text))
    }));
    let body = row()
        .w_full()
        .child(
            col()
                .grow(1.0)
                .px(20.0)
                .pt(26.0)
                .gap(10.0)
                .child(
                    row()
                        .child(el().size(AXIS, H).shrink_by(0.0).children(marks.into_iter().map(level)))
                        .child(plot.size(w, H).label("Win probability each player added over the game")),
                )
                .child(row().pl(AXIS).child(time_axis(r.duration, w, p))),
        )
        .child(list);
    module(
        module_head("Player contribution", "Win probability added over the game. Press a player to pick out their line.", None, p),
        body,
        p,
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
    let last = events.last().map(|(i, _)| *i);
    let list = if events.is_empty() {
        row().w_full().h(FEED_H).center().child(text("Nothing to list.").font(ty::BODY).color(p.muted))
    } else {
        col()
            .key("feed")
            .w_full()
            .h(FEED_H)
            .scroll(ScrollSpec { stick_bottom: false })
            .child(col().w_full().children(events.iter().map(|&(i, e)| event_row(c, r, e, i, g.at, current == Some(i), last != Some(i)))))
    };
    let label = |s: &str| text(s).font(ty::SMALL).color(p.muted);
    let labels = row()
        .w_full()
        .h(38.0)
        .px(20.0)
        .gap(14.0)
        .items_center()
        .child(row().w(40.0).shrink_by(0.0).justify_end().child(label("Time")))
        .child(label("Event").pl(17.0).grow(1.0))
        .child(label("Win probability"));
    col()
        .w_full()
        .gap(20.0)
        .child(part("part-feed", "Play by play", "", Some(filter), p))
        .child(col().w_full().child(table_head(labels, p)).child(table_body(p).clip_rounded(18.0).child(list)))
}

/// Event `i` of the game, with the graph at `now`.
fn event_row(c: &Ctx, r: &Replay, e: &Event, i: usize, now: i64, current: bool, ruled: bool) -> El {
    let p = &c.p;
    let at = e.at;
    let name = |player: usize| text(&r.players[player].name).font(ty::BODY_STRONG).color(p.text);
    let face = |player: usize| champion(c, r.players[player].champion, 28.0);
    let word = |s: String| text(s).font(ty::BODY).color(p.faint);
    let team = r.info.team(e.side);
    let own_team = || [logo(c, team, 24.0), text(team_tag(team)).font(ty::BODY_STRONG).color(p.text)];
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
            vec![face(*player), name(*player), word("finished".into()), item(c, *id, 28.0), word(bought)]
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
            .h(48.0)
            .px(20.0)
            .gap(14.0)
            .items_center()
            .border_sides([0.0, 0.0, f32::from(ruled), 0.0], p.line)
            .fill(if current { p.raised } else { Color::TRANSPARENT })
            .opacity(if at > now + NEAR_MS { 0.5 } else { 1.0 }),
        p,
        move |s: &mut State, tx: &mut Tx| {
            seek(s, at, None);
            tx.instant();
        },
    )
    .press_scale(1.0)
    .focus_ring(1.5, -2.0, p.good)
    .child(number(clock(at), 40.0, p.faint))
    .child(el().size(3.0, 20.0).shrink_by(0.0).radius(1.5).fill(side_color(e.side, p)))
    .child(row().grow(1.0).shrink().gap(8.0).items_center().children(story))
    .children(e.gain.map(|(side, gain)| {
        row()
            .shrink_by(0.0)
            .gap(6.0)
            .items_baseline()
            .child(text(team_tag(r.info.team(side))).font(ty::SMALL).color(p.faint))
            .child(number(signed(gain), 46.0, side_color(side, p)))
    }));
    if shares.is_empty() { line } else { line.help(shares.join(", ")) }
}

fn draft(c: &Ctx, r: &Replay) -> El {
    const MIDDLE: f32 = 220.0;
    let p = &c.p;
    let side = |side: Side| {
        let red = side == Side::Red;
        let color = side_color(side, p);
        let team = r.info.team(side);
        // The red side reads towards the middle too, so its rows run the other way.
        let ordered = |parts: Vec<El>| {
            let line = row().w_full().items_center();
            if red { line.justify_end().children(parts.into_iter().rev()) } else { line.children(parts) }
        };
        let bans = r.bans.iter().filter(|(s, _)| *s == side).map(|&(_, id)| champion(c, id, 26.0).opacity(0.4));
        let picks = r.picks.iter().filter(|x| x.side == side).map(|x| {
            let player = x.player.map(|i| &r.players[i]);
            let words = col()
                .grow(1.0)
                .shrink()
                .gap(1.0)
                .child(text(champion_name(c, x.champion)).font(ty::BODY_STRONG).color(p.text).truncate())
                .children(player.map(|x| {
                    ordered(vec![role_icon_el(x.role, 12.0, p.faint), text(&x.name).font(ty::SMALL).color(p.faint).truncate()]).gap(5.0)
                }));
            ordered(vec![
                row()
                    .w(34.0)
                    .shrink_by(0.0)
                    .child(text(format!("Pick {}", x.number)).font(ty::NUM_TINY).color(p.faint).shrink_by(0.0)),
                el().size(44.0, 44.0)
                    .shrink_by(0.0)
                    .radius(10.0)
                    .center()
                    .border(2.0, color)
                    .child(champion(c, x.champion, 40.0)),
                if red { words.items_end() } else { words },
                text(signed(x.gain)).font(STRONG).color(p.text).shrink_by(0.0),
            ])
            .key(format!("pick-{}", x.number))
            .h(60.0)
            .px(12.0)
            .gap(12.0)
            .radius(12.0)
            .fill(p.bg)
            .border(1.0, p.line)
        });
        col()
            .grow(1.0)
            .shrink()
            .flex_basis(0.0)
            .min_w(0.0)
            .gap(6.0)
            .child(
                ordered(vec![
                    logo(c, team, 28.0),
                    text(team).font(STRONG).color(p.text).truncate().help_when_truncated(team),
                ])
                .gap(10.0),
            )
            .child(
                ordered(std::iter::once(eyebrow("Bans", p.faint)).chain(bans).collect())
                    .gap(6.0)
                    .pt(6.0)
                    .pb(8.0),
            )
            .children(picks)
    };
    let blue = r.after_draft;
    let (loser, before, after) = hurt(r.before_draft, r.after_draft);
    let middle = col()
        .w(if c.compact() { 180.0 } else { MIDDLE })
        .shrink_by(0.0)
        .self_center()
        .items_center()
        .child(eyebrow("After the draft", p.faint))
        .child(
            row()
                .w_full()
                .mt(10.0)
                .justify_between()
                .child(chance_figure(blue, black(29.0, -0.9, 32.0), p.good))
                .child(chance_figure(1.0 - blue, black(29.0, -0.9, 32.0), p.bad)),
        )
        .child(
            row()
                .w_full()
                .h(8.0)
                .mt(8.0)
                .gap(2.0)
                .a11y_hidden()
                .child(el().h_full().grow(blue.max(0.01)).flex_basis(0.0).corners([2.0, 0.0, 0.0, 2.0]).fill(p.good))
                .child(el().h_full().grow((1.0 - blue).max(0.01)).flex_basis(0.0).corners([0.0, 2.0, 2.0, 0.0]).fill(p.bad)),
        )
        .child(eyebrow("Change", p.faint).mt(20.0))
        .child(
            text(format!("{} {}", team_tag(r.info.team(loser)), signed(after - before)))
                .font(VALUE)
                .color(p.bad)
                .mt(4.0),
        )
        .child(text(format!("{} \u{2192} {}", percent(before), percent(after))).font(ty::NUM_SMALL).color(p.muted).mt(2.0));
    col()
        .w_full()
        .gap(20.0)
        .child(part("part-draft", "Draft", "How each pick moved its team's win probability", None, p))
        .child(
            card(p).padding(24.0).child(
                row()
                    .w_full()
                    .gap(if c.compact() { 16.0 } else { 24.0 })
                    .items_start()
                    .child(side(Side::Blue))
                    .child(middle)
                    .child(side(Side::Red)),
            ),
        )
}

// ---------------------------------------------------------------------------------------------
// 100 Game Challenge
// ---------------------------------------------------------------------------------------------

/// Games each player gets.
const CHALLENGE: i64 = 100;
const PLACE: f32 = 30.0;
const SERVER: f32 = 48.0;
const TREND: f32 = 72.0;
const GAINS: f32 = 56.0;
const VALOR: f32 = 38.0;
const TOP_CHAMPIONS: f32 = 141.0;
const RANK: f32 = 104.0;
const FIRST: u32 = 0xF4C874;
const THIRD: u32 = 0xC78A5A;

fn ladder_page(c: &Ctx) -> El {
    let (pro, p) = (&c.s.proplay, &c.p);
    let error = pro.ladder_error.as_deref().filter(|_| pro.ladder.is_empty());
    let body = match unavailable(c, error) {
        Some(message) => message,
        None if !pro.ladder.is_empty() => ladder(c),
        None if pro.ladder_worker.is_pending() => {
            c.loading("Loading the leaderboard", "Fetching every player from Coachless.")
        }
        None => empty_state("Nobody is playing right now", "Coachless has no players on the leaderboard.", None, p),
    };
    let words = |s: &str, color: Color| text(s).font(ty::HERO).color(color).shrink_by(0.0);
    let title = col()
        .label("100 Games. 10 Days. 1 Winner.")
        .child(words("100 Games.", p.text))
        .child(row().gap(15.0).child(words("10 Days.", p.good)).child(words("1 Winner.", p.text)));
    let intro = col()
        .shrink()
        .gap(20.0)
        .child(title)
        .child(
            text("Solo/Duo queue, EUW and NA combined ladder. Highest rank after 100 games. If a competitor doesn't finish 100 games, their rank is locked at the deadline.")
                .font(ty::BODY)
                .color(p.muted)
                .wrap()
                .max_w(476.0),
        );
    let head = c.page(
        row()
            .w_full()
            .pt(TITLEBAR_H + 16.0)
            .pb(56.0)
            .gap(32.0)
            .items_center()
            .justify_between()
            .child(intro)
            .children(leaders(c)),
    );
    let glow = |x: f32, radius: f32, color: Color, alpha: f32| {
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).inert().radial_gradient(
            [x, 0.5],
            radius,
            [(0.0, color.alpha(alpha)), (1.0, color.alpha(0.0))],
        )
    };
    col()
        .key("challenge")
        .w_full()
        .child(
            el().w_full()
                .border_sides([0.0, 0.0, 1.0, 0.0], p.line)
                .child(glow(0.16, 280.0, p.bad, 0.11))
                .child(glow(0.88, 340.0, p.good, 0.22))
                .child(head),
        )
        .child(c.page(col().w_full().pt(32.0).pb(48.0).child(body)))
}

/// Whoever is first, who can be more than one.
fn leaders(c: &Ctx) -> Option<El> {
    let p = &c.p;
    let first: Vec<&Entrant> = c.s.proplay.ladder.iter().filter(|e| e.place == 1).take(3).collect();
    if first.is_empty() {
        return None;
    }
    let shared = first.len() > 1;
    let rows = first.into_iter().map(|e| {
        row()
            .w_full()
            .gap(12.0)
            .items_center()
            .child(remote(c, c.s.assets.coachless_image(&e.picture), &e.name, 40.0, true))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .gap(1.0)
                    .child(text(&e.name).font(ty::HEADING).color(p.text).truncate())
                    .child(text(format!("{} of {CHALLENGE} games", e.wins + e.losses)).font(ty::NUM_SMALL).color(p.faint)),
            )
            .child(lp(e.lp, p))
    });
    Some(
        col()
            .w(if c.compact() { 300.0 } else { 360.0 })
            .shrink_by(0.0)
            .px(24.0)
            .py(20.0)
            .gap(14.0)
            .radius(12.0)
            .fill(p.panel)
            .border(1.0, p.line)
            .child(eyebrow(if shared { "Sharing first place" } else { "First place" }, Color::srgb(FIRST)))
            .children(rows),
    )
}

fn lp(points: i64, p: &Palette) -> El {
    row()
        .gap(4.0)
        .items_baseline()
        .shrink_by(0.0)
        .child(text(points.to_string()).font(ty::NUM).color(p.text))
        .child(text("LP").font(ty::NUM_TINY).color(p.faint))
}

/// How wide the split bar of wins and losses is.
fn progress_w(c: &Ctx) -> f32 {
    if c.compact() { 174.0 } else { 210.0 }
}

fn ladder(c: &Ctx) -> El {
    let (pro, p) = (&c.s.proplay, &c.p);
    let mut regions: Vec<i64> = pro.ladder.iter().map(|e| e.region).collect();
    regions.sort_unstable();
    regions.dedup();
    let choices = std::iter::once((None, "All servers")).chain(regions.into_iter().map(|r| (Some(r), region_label(r))));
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
        .child(text(count(shown.len() as i64, "player")).font(ty::LABEL).color(p.faint));
    let label = |s: &str, w: f32| el().w(w).shrink_by(0.0).child(text(s).font(ty::SMALL).color(p.muted));
    let labels = row()
        .w_full()
        .h(38.0)
        .px(20.0)
        .gap(14.0)
        .items_center()
        .child(row().w(PLACE).shrink_by(0.0).justify_center().child(text("#").font(ty::SMALL).color(p.muted)))
        .child(text("Player").font(ty::SMALL).color(p.muted).grow(1.0))
        .child(row().w(SERVER).shrink_by(0.0).justify_center().child(text("Server").font(ty::SMALL).color(p.muted)))
        .child(label("Rank", RANK))
        .child(label("Trend", TREND))
        .child(label("W / L \u{b7} Progress", progress_w(c)))
        .child(row().w(GAINS).shrink_by(0.0).justify_end().child(text("LP gains").font(ty::SMALL).color(p.muted)))
        .children((!c.compact()).then(|| {
            row()
                .w(VALOR)
                .shrink_by(0.0)
                .justify_end()
                .child(text("Valor").font(ty::SMALL).color(p.muted))
                .help("How often Aegis of Valor raised a win's LP")
        }))
        .child(label("Top champions", TOP_CHAMPIONS));
    let last = shown.len().saturating_sub(1);
    let rows = shown.into_iter().enumerate().map(|(i, e)| {
        let details = pro.player.as_ref().filter(|open| open.puuid == e.puuid);
        col()
            .key(format!("entrant-{}", e.puuid))
            .w_full()
            .border_sides([0.0, 0.0, f32::from(i < last), 0.0], p.rule)
            .child(entrant_row(c, e, details.is_some()))
            .children(details.map(|open| entrant_details(c, e, open)))
    });
    col()
        .key("ladder")
        .w_full()
        .gap(16.0)
        .child(bar)
        .child(col().w_full().child(sticky_labels(labels, p)).child(table_body(p).clip_rounded(18.0).children(rows)))
}

fn server_tag(region: i64, p: &Palette) -> El {
    let name = region_label(region);
    let (accent, ink) = match name {
        "EUW" => (Color::srgb(0x3C7DCD), Color::srgb(0x87B5E8)),
        "NA" => (Color::srgb(0xDA0000), Color::srgb(0xFF9090)),
        _ => (p.faint, p.muted),
    };
    el().h(20.0)
        .px(7.0)
        .shrink_by(0.0)
        .radius(4.0)
        .center()
        .fill(accent.alpha(0.13))
        .border(1.0, accent.alpha(0.35))
        .child(text(name).font(ty::NUM_TINY).color(ink))
}

/// The rank's crest and LP, with the division where there is one.
fn rank(c: &Ctx, e: &Entrant) -> El {
    let p = &c.p;
    let name = rank_label(e.tier, e.division);
    let (tier, division) = name.split_once(' ').map_or((name.as_str(), None), |(tier, division)| (tier, Some(division)));
    let url = format!("{COACHLESS_CDN}ranked-emblem/{}_simple_b.png", tier.to_lowercase());
    let crest = el().size(20.0, 20.0).shrink_by(0.0);
    let crest = match ready_pixels(&c.s.assets.coachless_image(&url)) {
        Some(px) => crest.pixels_fit(px, SurfaceFit::Fit),
        None => crest,
    };
    row()
        .w(RANK)
        .shrink_by(0.0)
        .gap(8.0)
        .items_center()
        .label(format!("{name}, {} LP", e.lp))
        .help(name.clone())
        .child(crest)
        .children(division.map(|d| text(d).font(ty::NUM).color(p.muted)))
        .child(lp(e.lp, p))
}

/// Wins and losses out of the hundred games.
fn progress(e: &Entrant, w: f32, p: &Palette) -> El {
    let played = e.wins + e.losses;
    let share = |n: i64| n as f32 / played.max(CHALLENGE) as f32 * w;
    let words = |s: String, color: Color| text(s).font(ty::NUM_SMALL).color(color).shrink_by(0.0);
    let rate = (played > 0).then(|| format!("{:.1}%", e.wins as f64 / played as f64 * 100.0));
    col()
        .w(w)
        .shrink_by(0.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .gap(4.0)
                .items_baseline()
                .child(words(format!("{}W", e.wins), p.good))
                .child(words("-".into(), p.faint))
                .child(words(format!("{}L", e.losses), p.bad))
                .children(rate.map(|rate| text(rate).font(ty::NUM_TINY).color(p.faint).shrink_by(0.0).pl(2.0)))
                .child(el().grow(1.0))
                .child(
                    row()
                        .items_baseline()
                        .shrink_by(0.0)
                        .child(words(played.to_string(), Color::srgb(FIRST)))
                        .child(text(format!("/{CHALLENGE}")).font(ty::NUM_TINY).color(p.rule)),
                ),
        )
        .child(
            row()
                .w_full()
                .h(4.0)
                .radius(2.0)
                .clip_rounded(2.0)
                .fill(p.line)
                .a11y_hidden()
                .child(el().size(share(e.wins), 4.0).shrink_by(0.0).fill(p.good))
                .child(el().size(share(e.losses), 4.0).shrink_by(0.0).fill(p.bad)),
        )
}

fn entrant_row(c: &Ctx, e: &Entrant, open: bool) -> El {
    let p = &c.p;
    let puuid = e.puuid.clone();
    let place = match e.place {
        1 => Color::srgb(FIRST),
        2 => p.text,
        3 => Color::srgb(THIRD),
        _ => p.muted,
    };
    let status = match (e.live, e.in_game) {
        (true, _) => Some("Live"),
        (_, true) => Some("In game"),
        _ => None,
    };
    let gain = |v: f64, color: Color| text(points(v)).font(ty::NUM_SMALL).color(color);
    pressable(
        row()
            .key("line")
            .w_full()
            .h(70.0)
            .px(20.0)
            .gap(14.0)
            .items_center()
            .fill(if open { p.raised } else { Color::TRANSPARENT }),
        p,
        move |s: &mut State, tx: &mut Tx| {
            toggle_player(s, &puuid);
            tx.instant();
        },
    )
    .press_scale(1.0)
    .focus_ring(1.5, -2.0, p.good)
    .expanded(open)
    .label(format!("{}, place {}, {} LP", e.name, e.place, e.lp))
    .child(
        row()
            .w(PLACE)
            .shrink_by(0.0)
            .justify_center()
            .child(text(e.place.to_string()).font(if e.place <= 3 { black(18.0, 0.0, 22.0) } else { ty::NUM }).color(place)),
    )
    .child(
        row()
            .grow(1.0)
            .shrink()
            .gap(10.0)
            .items_center()
            .child(remote(c, c.s.assets.coachless_image(&e.picture), &e.name, 36.0, true))
            .child(
                col()
                    .shrink()
                    .gap(2.0)
                    .child(text(&e.name).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(&e.name))
                    .children(status.map(|status| row().child(badge(status, p)))),
            )
            .children(e.twitch.clone().map(|url| {
                icon_button("stream", &PLAY_ICON, "Open the stream on Twitch", p, move |s: &mut State, tx: &mut Tx| browse(s, &url, tx))
                    .size(28.0, 28.0)
            })),
    )
    .child(row().w(SERVER).shrink_by(0.0).justify_center().child(server_tag(e.region, p)))
    .child(rank(c, e))
    .child(lp_trend(e, p).size(TREND, 34.0).shrink_by(0.0))
    .child(progress(e, progress_w(c), p))
    .child(
        col()
            .w(GAINS)
            .shrink_by(0.0)
            .items_end()
            .gap(1.0)
            .child(gain(e.lp_per_win, p.good))
            .child(gain(e.lp_per_loss, p.bad)),
    )
    .children((!c.compact()).then(|| {
        let words = if e.boosted > 0 { format!("\u{d7}{}", e.boosted) } else { "\u{2013}".into() };
        row().w(VALOR).shrink_by(0.0).justify_end().child(text(words).font(ty::NUM_SMALL).color(p.muted))
    }))
    .child(row().w(TOP_CHAMPIONS).shrink_by(0.0).children(e.champions.iter().take(3).map(|&(id, wins, losses)| {
        let small = TextStyle::new(9.0, 600.0).features("'tnum' 1");
        col()
            .w(TOP_CHAMPIONS / 3.0)
            .shrink_by(0.0)
            .gap(3.0)
            .items_center()
            .child(round_champion(c, id, 28.0))
            .child(
                row()
                    .gap(2.0)
                    .child(text(format!("{wins}W")).font(small).color(p.good).shrink_by(0.0))
                    .child(text(format!("{losses}L")).font(small).color(p.bad).shrink_by(0.0)),
            )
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
        const R: f32 = 2.0;
        let (low, high) = history.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        let step = (w - 2.0 * R) / (history.len() - 1) as f32;
        let y = |v: f32| h - R - 2.0 - (v - low) / (high - low).max(1.0) * (h - 2.0 * R - 4.0);
        let points: Vec<[f32; 2]> = history.iter().enumerate().map(|(i, &v)| [R + i as f32 * step, y(v)]).collect();
        let [x, y] = points[points.len() - 1];
        Shape::new()
            .stroke(points, 1.25, color)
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
    let mut facts = e.riot_id.clone();
    if e.boosted > 0 {
        let times = if e.boosted == 1 { "once".into() } else { format!("{} times", e.boosted) };
        facts.push_str(&format!(" \u{b7} Aegis of Valor raised a win's LP {times}"));
    }
    let head = module_head("Recent games", &facts, Some(row().shrink_by(0.0).children(links)), p);
    let shown = open.games.iter().take(open.count);
    // Asking for more keeps the loaded games on screen; the new ones have no details yet.
    let games: Vec<&LadderMatch> = shown.filter(|g| !busy || g.detail.is_some()).collect();
    let last = games.len().saturating_sub(1);
    let games = games.into_iter().enumerate().map(|(i, g)| match_row(c, g, i < last));
    let line = || row().w_full().h(48.0).px(12.0).gap(8.0).items_center();
    let note = if let Some(error) = &open.error {
        let retry = quiet_button("retry-games", None, "Try again", p, request_player);
        Some(line().child(text(error).font(ty::BODY).color(p.muted).truncate().shrink()).child(retry))
    } else if busy {
        Some(line().child(text("Loading games").font(ty::BODY).color(p.muted)))
    } else if open.games.is_empty() {
        Some(line().child(text("No games recorded.").font(ty::BODY).color(p.muted)))
    } else if open.games.len() > open.count {
        Some(line().px(4.0).child(quiet_button("more-games", None, "Show more", p, |s: &mut State| {
            if let Some(p) = &mut s.proplay.player {
                p.count += MATCH_BATCH;
            }
            request_player(s);
        })))
    } else {
        None
    };
    let body = col().w_full().children(games).children(note);
    el().key("details")
        .w_full()
        .px(20.0)
        .pt(4.0)
        .pb(20.0)
        .fill(p.raised)
        .child(module(head, body, p).fill(p.bg).border(1.0, p.line))
}

fn match_row(c: &Ctx, g: &LadderMatch, ruled: bool) -> El {
    let p = &c.p;
    let (result, color) = match (g.remake, g.won) {
        (true, _) => ("Remake", p.faint),
        (_, true) => ("Win", p.good),
        _ => ("Loss", p.bad),
    };
    let gain = match g.lp {
        _ if g.remake => "\u{2013}".to_string(),
        lp if lp < 0 || !g.won => format!("\u{2212}{}", lp.abs()),
        lp => format!("+{lp}"),
    };
    let gain = number(gain, 34.0, color);
    let line = row()
        .key(format!("match-{}", g.id))
        .w_full()
        .h(52.0)
        .px(12.0)
        .gap(14.0)
        .items_center()
        .border_sides([0.0, 0.0, f32::from(ruled), 0.0], p.line)
        .child(el().w(48.0).shrink_by(0.0).child(text(result).font(ty::LABEL_STRONG).color(color)))
        .child(if g.boosted { gain.help("Raised by Aegis of Valor") } else { gain });
    let date = row()
        .w(46.0)
        .shrink_by(0.0)
        .justify_end()
        .child(text(short_date(&LocalTime::at(g.at))).font(ty::NUM_SMALL).color(p.faint));
    let Some(d) = &g.detail else {
        return line
            .child(text("Details aren't available for this game.").font(ty::LABEL).color(p.faint).grow(1.0))
            .child(date);
    };
    let dd = c.s.dd.as_ref();
    let spells = d.spells.iter().map(|&id| {
        let (key, name) = dd.map(|dd| (dd.spell_key(id), dd.spell_name(id))).unwrap_or_default();
        c.spell(&key, &name, 22.0)
    });
    let (rune, rune_name) = dd.map(|dd| (dd.rune_icon(d.keystone), dd.rune_name(d.keystone))).unwrap_or_default();
    let share = (d.team_kills > 0)
        .then(|| format!("{:.0}% of kills", (d.kills + d.assists) as f64 / d.team_kills as f64 * 100.0));
    line.child(
        row()
            .shrink_by(0.0)
            .gap(6.0)
            .items_center()
            .child(champion(c, d.champion, 34.0))
            .child(role_icon_el(d.role, 13.0, p.faint).help(d.role.label()))
            .child(c.rune(&rune, &rune_name, 24.0).help(rune_name.clone()))
            .children(spells),
    )
    .child(
        row()
            .shrink_by(0.0)
            .gap(8.0)
            .items_center()
            .child(text("vs").font(ty::SMALL).color(p.faint))
            .child(champion(c, d.opponent, 28.0)),
    )
    .child(number(format!("{} / {} / {}", d.kills, d.deaths, d.assists), 84.0, p.text))
    .children((!c.compact()).then(|| {
        row()
            .w(84.0)
            .shrink_by(0.0)
            .children(share.map(|share| text(share).font(ty::NUM_SMALL).color(p.faint)))
    }))
    .child(row().grow(1.0).shrink().justify_end().gap(4.0).children(d.items.iter().map(|&id| item(c, id, 26.0))))
    .child(number(clock(d.seconds * 1000), 42.0, p.muted))
    .child(date)
}

// ---------------------------------------------------------------------------------------------
// Scenes
// ---------------------------------------------------------------------------------------------

pub fn scene_worlds(s: &mut State) {
    scenes::base(s, Tab::ProPlay);
    s.proplay.worlds = Some(recorded::worlds());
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
        autoplay: false,
        from: String::new(),
        at: 0,
        moment: None,
        followed: None,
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
        assert_eq!((signed(0.1476), signed(-0.0312), signed(-0.0001)), ("+14.8".into(), "\u{2212}3.1".into(), "+0.0".into()));
        assert_eq!((clock(2_336_000), clock(59_999)), ("38:56".into(), "0:59".into()));
        assert_eq!(points(-26.68), "\u{2212}26.7");
        let at = 1_794_685_999_000;
        assert_eq!(day_label(&LocalTime::at_offset(at, 0), at), "Sat, Nov 14");
        assert_eq!(day_label(&LocalTime::at_offset(at, 18_000), at), "Sun, Nov 15");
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
        open_game(&mut s, "3012986", 2, None, "game-3012986-2", &mut tx);
        let g = s.proplay.game.as_ref().unwrap();
        assert!(g.number == 2 && g.replay.is_none());
        close_game(&mut s, &mut tx);
        assert!(s.proplay.game.is_none());
    }
}
