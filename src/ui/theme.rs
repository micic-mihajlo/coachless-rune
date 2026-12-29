//! Colour, type, and the small set of controls every screen is built from.
//!
//! This is coachless.gg's own design system, with the values measured from the site
//! (`taste/coachless`). Surfaces are neutral. Teal is win probability gained, and whatever there is
//! to press; magenta is win probability lost. Numbers that matter carry a signal: five steps
//! underneath that say at a glance how strong they are.

use std::f32::consts::FRAC_PI_2;

use rune::tok::{TextStyle, motion};
use rune::{Align, Color, Cursor, El, Icon, IntoPressHandler, Shape, col, el, row, text};

use super::chrome::TITLEBAR_H;
use crate::assets::{icons, ui_icon_el};

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color,
    pub panel: Color,
    /// Controls, and whatever is selected.
    pub raised: Color,
    /// Around panels and between their parts.
    pub line: Color,
    /// Around controls and selected things.
    pub outline: Color,
    /// Between the rows of a table.
    pub rule: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    /// Win probability gained, and whatever there is to press.
    pub good: Color,
    /// Win probability lost.
    pub bad: Color,
    /// `good`, soft enough for text on `teal`.
    pub mint: Color,
    /// The dark teal behind whatever is recommended.
    pub teal: Color,
    /// Text on a `good` or white surface.
    pub ink: Color,
    pub hover: Color,
    pub press: Color,
}

pub fn palette() -> Palette {
    Palette {
        bg: Color::srgb(0x101011),
        panel: Color::srgb(0x17181A),
        raised: Color::srgb(0x1F2025),
        line: Color::srgb(0x282829),
        outline: Color::srgb(0x35363B),
        rule: Color::srgb(0x4C4C4D),
        text: Color::srgb(0xFFFFFF),
        muted: Color::srgb(0xC3C3C3),
        faint: Color::srgb(0x878788),
        good: Color::srgb(GAINS[2]),
        bad: Color::srgb(LOSSES[2]),
        mint: Color::srgb(GAINS[1]),
        teal: Color::srgb(0x121B1A),
        ink: Color::srgb(0x101011),
        hover: Color::srgba(0xFFFFFF0C),
        press: Color::srgba(0xFFFFFF16),
    }
}

/// Slight, solid and strong.
const GAINS: [u32; 3] = [0xDAFFF2, 0xA1FFDF, 0x34FFC9];
const LOSSES: [u32; 3] = [0xFFBACA, 0xFF8DA8, 0xFF5D85];

/// A rune tree's own colours.
#[derive(Clone, Copy)]
pub struct TreeColors {
    pub accent: Color,
    pub ground: Color,
    pub text: Color,
}

pub fn tree_colors(tree: i64) -> TreeColors {
    let [accent, ground, text] = match tree {
        8000 => [0xDDA967, 0x23190C, 0xECD3B2],
        8100 => [0xEC6575, 0x1C080A, 0xE7BCC2],
        8200 => [0xA170F7, 0x181125, 0xD3C4EE],
        8400 => [0x5BD251, 0x0E200D, 0xB5DAB2],
        _ => [0x5EB1C7, 0x0D242B, 0xAFD7E2],
    }
    .map(Color::srgb);
    TreeColors { accent, ground, text }
}

/// The ring around a stat shard: violet for adaptive force and tenacity, green for health.
pub fn shard_color(id: i64) -> Color {
    Color::srgb(match id {
        5008 | 5013 => 0x8445FF,
        5005 => 0xECC054,
        5007 | 5010 => 0xEEEDEE,
        _ => 0x20985D,
    })
}

/// Numbers always use tabular figures, so columns line up.
pub mod ty {
    use super::TextStyle;

    const TNUM: &str = "'tnum' 1";

    /// The question at the top of Home.
    pub const HERO: TextStyle = TextStyle::new(60.0, 700.0).tracking(-2.0).lh(62.0);
    /// The line under it.
    pub const LEAD: TextStyle = TextStyle::new(18.0, 400.0).lh(27.0);
    pub const LEAD_STRONG: TextStyle = TextStyle::new(18.0, 600.0).lh(27.0);
    /// A champion's name, in capitals.
    pub const NAME: TextStyle = TextStyle::new(48.0, 900.0).tracking(-1.9).lh(46.0);
    pub const NAME_SMALL: TextStyle = TextStyle::new(34.0, 900.0).tracking(-1.3).lh(34.0);
    pub const TITLE: TextStyle = TextStyle::new(36.0, 600.0).tracking(-0.7).lh(43.0);
    pub const SECTION: TextStyle = TextStyle::new(24.0, 600.0).tracking(0.2).lh(29.0);
    /// The one number a page is about.
    pub const FIGURE_LARGE: TextStyle = TextStyle::new(44.0, 700.0).tracking(-1.3).lh(46.0).features(TNUM);
    pub const FIGURE: TextStyle = TextStyle::new(22.0, 700.0).tracking(-0.2).lh(24.0).features(TNUM);
    /// A champion's name on their card.
    pub const CARD: TextStyle = TextStyle::new(20.0, 700.0).tracking(-0.4).lh(22.0).features(TNUM);
    pub const HEADING: TextStyle = TextStyle::new(16.0, 600.0);
    pub const BODY: TextStyle = TextStyle::new(14.0, 500.0).tracking(0.15).lh(20.0);
    pub const BODY_STRONG: TextStyle = TextStyle::new(14.0, 600.0).tracking(0.15);
    pub const LABEL: TextStyle = TextStyle::new(13.0, 500.0).tracking(0.15);
    pub const LABEL_STRONG: TextStyle = TextStyle::new(13.0, 600.0).tracking(0.15);
    pub const SMALL: TextStyle = TextStyle::new(12.0, 500.0).tracking(0.2);
    /// Beside the logo.
    pub const WORDMARK: TextStyle = TextStyle::new(20.0, 600.0).tracking(-0.56);
    pub const NAV: TextStyle = TextStyle::new(14.0, 500.0);
    /// A word or two in capitals, over what they name.
    pub const TAG: TextStyle = TextStyle::new(10.0, 700.0).tracking(1.1);
    pub const TAG_SMALL: TextStyle = TextStyle::new(9.0, 700.0).tracking(0.9);
    pub const NUM: TextStyle = TextStyle::new(14.0, 600.0).tracking(0.15).features(TNUM);
    pub const NUM_SMALL: TextStyle = TextStyle::new(12.0, 500.0).tracking(0.2).features(TNUM);
    pub const NUM_TINY: TextStyle = TextStyle::new(11.0, 500.0).tracking(0.1).features(TNUM);
    /// In a [`badge`](super::badge).
    pub const BADGE: TextStyle = TextStyle::new(10.5, 700.0).tracking(0.2);
}

// ---------------------------------------------------------------------------------------------
// Surfaces
// ---------------------------------------------------------------------------------------------

/// The height of everything in a row of filters.
pub const CONTROL_H: f32 = 44.0;

pub fn panel(p: &Palette) -> El {
    col().w_full().padding(20.0).radius(18.0).fill(p.panel).border(1.0, p.line)
}

/// A titled part of a page: a 42 point band, a hairline, then `body`.
pub fn module(head: El, body: El, p: &Palette) -> El {
    col().w_full().min_w(0.0).radius(12.0).clip_rounded(12.0).fill(p.panel).child(head).child(body)
}

/// The band at the top of a [`module`]: what it holds, a quieter note, and anything on the right.
pub fn module_head(title: &str, note: &str, extra: Option<El>, p: &Palette) -> El {
    row()
        .w_full()
        .h(42.0)
        .shrink_by(0.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.line)
        .child(text(title).font(ty::BODY_STRONG).color(p.text))
        .child(text(note).font(ty::SMALL).color(p.faint).truncate().grow(1.0).shrink())
        .children(extra)
}

/// A [`module`]'s band on `ground`, washed with `amount` of `accent` where its title is.
pub fn tinted(head: El, accent: Color, amount: f32, ground: Color) -> El {
    head.fill(ground).linear_gradient(FRAC_PI_2, [(0.0, accent.alpha(amount)), (1.0, accent.alpha(0.0))])
}

/// A page's name, and a line on what it shows.
pub fn page_head(title: &str, about: &str, p: &Palette) -> El {
    col()
        .min_w(0.0)
        .shrink()
        .gap(10.0)
        .child(text(title).font(ty::TITLE).color(p.text).truncate().help_when_truncated(title))
        .child(text(about).font(ty::BODY).color(p.muted).wrap().max_w(640.0))
}

pub fn heading(title: &str, p: &Palette) -> El {
    text(title).font(ty::HEADING).color(p.text)
}

/// A few capitals over whatever they name.
pub fn tag(label: &str, color: Color) -> El {
    text(label.to_uppercase()).font(ty::TAG).color(color)
}

/// A solid teal word, such as "Live".
pub fn badge(label: &str, p: &Palette) -> El {
    el().h(17.0)
        .px(6.0)
        .shrink_by(0.0)
        .radius(4.0)
        .center()
        .fill(p.good)
        .child(text(label).font(ty::BADGE).color(p.ink))
}

/// A short message with an optional action, for locked data and fallbacks.
pub fn notice(message: &str, action: Option<El>, p: &Palette) -> El {
    row()
        .w_full()
        .min_h(CONTROL_H)
        .items_center()
        .justify_between()
        .gap(16.0)
        .px(16.0)
        .py(8.0)
        .radius(12.0)
        .fill(p.panel)
        .border(1.0, p.line)
        .child(text(message).font(ty::BODY).color(p.muted).wrap().shrink())
        .children(action)
}

/// Centred title, explanation and optional action for a screen with nothing to show.
pub fn empty_state(title: &str, body: &str, action: Option<El>, p: &Palette) -> El {
    col()
        .key("empty-state")
        .w_full()
        .py(72.0)
        .gap(10.0)
        .items_center()
        .child(text(title).font(ty::HEADING).color(p.text))
        .child(
            row().max_w(420.0).justify_center().child(
                text(body)
                    .font(ty::BODY)
                    .color(p.muted)
                    .wrap()
                    .shrink()
                    .align(Align::Center),
            ),
        )
        .children(action.map(|a| el().pt(8.0).child(a)))
}

// ---------------------------------------------------------------------------------------------
// Controls
// ---------------------------------------------------------------------------------------------

/// Press and hover behaviour shared by everything clickable.
pub fn pressable<M>(e: El, p: &Palette, on_press: impl IntoPressHandler<M>) -> El {
    e.role("button")
        .hover(p.hover)
        .press(p.press)
        .press_scale(0.97)
        .cursor(Cursor::Pointer)
        .focus_ring(1.5, 2.0, p.good)
        .on_press(on_press)
}

/// A pressable row of a list the arrow keys move through. Its fill shows what is chosen, so the
/// keyboard only needs a thin line.
pub fn list_row<M>(e: El, p: &Palette, on_press: impl IntoPressHandler<M>) -> El {
    pressable(e, p, on_press).press_scale(1.0).focusable(true).focus_ring(1.0, -1.0, p.good)
}

fn button_body(key: &str, icon: Option<&'static Icon>, label: &str, fg: Color) -> El {
    let mut b = row()
        .key(key)
        .h(40.0)
        .px(16.0)
        .gap(8.0)
        .items_center()
        .justify_center()
        .shrink_by(0.0)
        .radius(12.0);
    if let Some(ic) = icon {
        b = b.child(ui_icon_el(ic, 16.0, fg));
    }
    b.child(text(label).font(ty::LABEL_STRONG).color(fg))
}

/// The one main action on a screen.
pub fn primary_button<M>(
    key: &str,
    icon: Option<&'static Icon>,
    label: &str,
    p: &Palette,
    on_press: impl IntoPressHandler<M>,
) -> El {
    pressable(button_body(key, icon, label, p.ink), p, on_press)
        .fill(p.good)
        .hover(Color::TRANSPARENT)
        .hover_fill(p.mint)
}

/// The next best action, or one that leads to Coachless itself.
pub fn accent_button<M>(
    key: &str,
    icon: Option<&'static Icon>,
    label: &str,
    p: &Palette,
    on_press: impl IntoPressHandler<M>,
) -> El {
    pressable(button_body(key, icon, label, p.mint), p, on_press).fill(p.teal).border(1.0, p.good)
}

pub fn button<M>(
    key: &str,
    icon: Option<&'static Icon>,
    label: &str,
    p: &Palette,
    on_press: impl IntoPressHandler<M>,
) -> El {
    pressable(button_body(key, icon, label, p.text), p, on_press)
        .fill(p.bg.alpha(0.6))
        .border(1.0, p.outline)
        .hover(Color::TRANSPARENT)
        .hover_fill(p.raised)
}

pub fn icon_button<M>(
    key: &str,
    icon: &'static Icon,
    label: &str,
    p: &Palette,
    on_press: impl IntoPressHandler<M>,
) -> El {
    pressable(
        el().key(key).size(36.0, 36.0).shrink_by(0.0).radius(8.0).center(),
        p,
        on_press,
    )
    .hover_group()
    .label(label)
    .help(label)
    .child(ui_icon_el(icon, 17.0, p.faint).group_color(p.text))
}

/// A teal link to more of the same, such as a list's "See all".
pub fn quiet_button<M>(
    key: &str,
    icon: Option<El>,
    label: &str,
    p: &Palette,
    on_press: impl IntoPressHandler<M>,
) -> El {
    pressable(
        row().key(key).h(28.0).px(8.0).gap(5.0).items_center().shrink_by(0.0).radius(8.0),
        p,
        on_press,
    )
    .children(icon)
    .child(text(label).font(ty::LABEL_STRONG).color(p.good))
}

/// The way back to the page this one opened from.
pub fn back_button<M>(key: &str, label: &str, p: &Palette, on_press: impl IntoPressHandler<M>) -> El {
    pressable(
        row().key(key).h(28.0).px(8.0).gap(6.0).items_center().self_start().shrink_by(0.0).radius(8.0),
        p,
        on_press,
    )
    .hover_group()
    .label(format!("Back to {label}"))
    // Its padding hangs outside, so the arrow lines up with what is under it.
    .ml(-8.0)
    .child(ui_icon_el(&icons::ARROW_LEFT, 14.0, p.faint).group_color(p.text))
    .child(text(label).font(ty::LABEL_STRONG).color(p.faint).group_color(p.text))
}

/// The box behind whichever option of one control is chosen. It glides between them.
pub fn selection_pill(group: &str, radius: f32, p: &Palette) -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(radius)
        .fill(p.raised)
        .border(1.0, p.outline)
        .matched(group)
        .matched_in_place()
        .matched_motion(motion::SNAP)
}

/// One option of a segmented control. Wrap several in [`segments`].
pub fn segment<M>(
    group: &str,
    key: &str,
    icon: Option<El>,
    label: Option<&str>,
    active: bool,
    p: &Palette,
    on_press: impl IntoPressHandler<M>,
) -> El {
    let pad = if label.is_some() { 12.0 } else { 9.0 };
    let mut content = row().items_center().gap(6.0).children(icon);
    if let Some(label) = label {
        content = content.child(
            text(label)
                .font(ty::LABEL_STRONG)
                .color(if active { p.text } else { p.faint })
                .group_color(p.text),
        );
    }
    let mut seg = el().key(key).h_full().px(pad).shrink_by(0.0).radius(8.0).center();
    if active {
        seg = seg.child(selection_pill(group, 8.0, p));
    }
    pressable(seg, p, on_press)
        .hover_group()
        .hover(if active { Color::TRANSPARENT } else { p.hover })
        .checked(active)
        .child(content)
}

pub fn segments(items: impl IntoIterator<Item = El>) -> El {
    let p = palette();
    row()
        .h(CONTROL_H)
        .shrink_by(0.0)
        .gap(2.0)
        .padding(4.0)
        .radius(12.0)
        .fill(p.panel)
        .border(1.0, p.line)
        .children(items)
}

// ---------------------------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------------------------

/// The top of a table card: column labels that stay in reach while their rows scroll past. The
/// rows under it go in a [`table_body`].
pub fn sticky_labels(labels: El, p: &Palette) -> El {
    // Only drawn once rows pass underneath, so the card keeps its rounded corners at rest.
    let ground = el().pin(Some(0.0), Some(-TITLEBAR_H), Some(0.0), Some(0.0)).fill(p.bg).stuck_reveal(8.0);
    el().w_full().sticky_top(TITLEBAR_H).child(ground).child(table_head(labels, p))
}

/// [`sticky_labels`] for a table too short to scroll.
pub fn table_head(labels: El, p: &Palette) -> El {
    el().w_full()
        .corners([18.0, 18.0, 0.0, 0.0])
        .fill(p.panel)
        .border_sides([1.0, 1.0, 0.0, 1.0], p.line)
        .child(el().w_full().border_sides([0.0, 0.0, 1.0, 0.0], p.rule).child(labels))
}

pub fn table_body(p: &Palette) -> El {
    col()
        .w_full()
        .corners([0.0, 0.0, 18.0, 18.0])
        .fill(p.panel)
        .border_sides([0.0, 1.0, 1.0, 1.0], p.line)
}

/// The mark beside the column a table is sorted by.
pub fn sort_mark(p: &Palette) -> El {
    ui_icon_el(&icons::CARET_DOWN, 9.0, p.good)
}

// ---------------------------------------------------------------------------------------------
// Signals
// ---------------------------------------------------------------------------------------------

/// The width of one step under a table's numbers.
pub const STEP: f32 = 9.0;
/// The width of one step where numbers sit close together.
pub const STEP_SMALL: f32 = 6.0;

/// Steps in a signal.
pub const STEPS: usize = 5;
/// Sample sizes and percentages by how much weight they deserve, most first.
const WEIGHTS: [(i64, f64, u32); STEPS] = [
    (100_000, 15.0, 0xFFFFFF),
    (30_000, 8.0, 0xE8E8E8),
    (10_000, 4.0, 0xD1D1D1),
    (3_000, 1.5, 0xBABABA),
    (1_000, 0.5, 0xA3A3A3),
];

/// Five steps with `lit` of them on. The number beside it says the same, so readers skip it. Tables
/// show dozens of these, so each is drawn as one shape.
pub fn signal(lit: usize, color: Color, step: f32) -> El {
    let h = if step >= STEP { 4.0 } else { 3.0 };
    let steps = (0..STEPS).fold(Shape::with_capacity(STEPS), |shape, i| {
        let color = if i < lit { color } else { Color::srgba(0xFFFFFF1F) };
        shape.rounded_rect([i as f32 * (step + 1.0), 0.0, step, h], 1.5, color)
    });
    el().size(STEPS as f32 * (step + 1.0) - 1.0, h).shrink_by(0.0).shape(steps).a11y_hidden()
}

/// How strong a gain or loss is, from 0 to 2.
fn strength(points: f64) -> usize {
    match points.abs() {
        v if v <= 0.5 => 0,
        v if v < 1.0 => 1,
        _ => 2,
    }
}

/// Anything rounding to zero counts as a slight gain, as it does on the site.
fn is_loss(points: f64) -> bool {
    points < -0.004
}

/// `+1.15`, `−0.74`, or an en dash when the sample is too small to score.
pub fn wpa(value: Option<f64>) -> String {
    match value {
        Some(v) if is_loss(v) => format!("\u{2212}{:.2}", v.abs()),
        Some(v) => format!("+{:.2}", v.abs()),
        None => "\u{2013}".into(),
    }
}

/// Teal for a gain and magenta for a loss, paler the less it is.
pub fn wpa_color(value: Option<f64>, p: &Palette) -> Color {
    match value {
        Some(v) => Color::srgb(if is_loss(v) { LOSSES } else { GAINS }[strength(v)]),
        None => p.faint,
    }
}

/// The signal under a WPA. Three steps are the middle: more is a gain, fewer a loss.
pub fn wpa_signal(value: Option<f64>, step: f32, p: &Palette) -> El {
    let lit = match value {
        Some(v) if is_loss(v) => 3 - strength(v),
        Some(v) => 3 + strength(v),
        None => 0,
    };
    signal(lit, wpa_color(value, p), step)
}

/// A win rate's colour, by its distance from an even game.
pub fn winrate_color(rate: f64, p: &Palette) -> Color {
    wpa_color(Some(rate - 50.0), p)
}

pub fn winrate_signal(rate: f64, step: f32, p: &Palette) -> El {
    wpa_signal(Some(rate - 50.0), step, p)
}

/// The weight at `place` in [`WEIGHTS`]: how many steps, in which grey.
fn weight(place: Option<usize>, p: &Palette) -> (usize, Color) {
    place.map_or((0, p.faint), |i| (STEPS - i, Color::srgb(WEIGHTS[i].2)))
}

fn games_weight(n: i64, p: &Palette) -> (usize, Color) {
    weight(WEIGHTS.iter().position(|w| n >= w.0), p)
}

fn rate_weight(percent: f64, p: &Palette) -> (usize, Color) {
    weight(WEIGHTS.iter().position(|w| percent >= w.1), p)
}

/// The grey for a sample size: brighter the more it can be trusted.
pub fn games_color(n: i64, p: &Palette) -> Color {
    games_weight(n, p).1
}

pub fn games_signal(n: i64, step: f32, p: &Palette) -> El {
    let (lit, color) = games_weight(n, p);
    signal(lit, color, step)
}

/// The grey for a pick or ban rate.
pub fn rate_color(percent: f64, p: &Palette) -> Color {
    rate_weight(percent, p).1
}

pub fn rate_signal(percent: f64, step: f32, p: &Palette) -> El {
    let (lit, color) = rate_weight(percent, p);
    signal(lit, color, step)
}

/// A number over its signal, against the right edge of its column.
pub fn stacked(number: El, signal: El) -> El {
    col().items_end().gap(4.0).shrink_by(0.0).child(number).child(signal)
}

/// A WPA over its signal.
pub fn wpa_stat(value: Option<f64>, p: &Palette) -> El {
    stacked(text(wpa(value)).font(ty::NUM).color(wpa_color(value, p)), wpa_signal(value, STEP, p))
}

/// A sample size over its signal.
pub fn games_stat(n: i64, p: &Palette) -> El {
    stacked(text(games(n)).font(ty::NUM).color(games_color(n, p)), games_signal(n, STEP, p))
}

/// Only the best two tiers are teal.
pub fn tier_color(tier: &str, p: &Palette) -> Color {
    match tier {
        "S" => p.good,
        "A" => p.mint,
        _ => p.muted,
    }
}

/// A tier as the site writes it, without a box.
pub fn tier_mark(tier: &str, p: &Palette) -> El {
    text(tier).font(ty::BODY_STRONG).color(tier_color(tier, p))
}

/// `870`, `2.7K`, `42.1K`, `138K`, `2.5M`.
pub fn games(n: i64) -> String {
    match n {
        999_500.. => format!("{:.1}M", n as f64 / 1e6),
        100_000.. => format!("{}K", (n + 500) / 1000),
        1_000.. => format!("{:.1}K", n as f64 / 1000.0),
        _ => n.to_string(),
    }
}

/// One or two letters standing in for art that hasn't loaded (`"Doran's Blade"` → `"DB"`).
pub fn initials(name: &str) -> String {
    let cleaned: String = name.chars().filter(|&c| c != '\'' && c != '’').collect();
    let mut words = cleaned
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty());
    let first = words.next().unwrap_or("?");
    match words.next() {
        Some(second) => first.chars().take(1).chain(second.chars().take(1)).collect::<String>(),
        None => first.chars().take(2).collect(),
    }
    .to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_strip_apostrophes_cleanly() {
        assert_eq!(initials("Doran's Blade"), "DB");
        assert_eq!(initials("Guinsoo's Rageblade"), "GR");
        assert_eq!(initials("Flash"), "FL");
    }

    #[test]
    fn wpa_formats_sign_zero_and_missing() {
        assert_eq!(wpa(Some(1.148)), "+1.15");
        assert_eq!(wpa(Some(-0.737)), "\u{2212}0.74");
        assert_eq!(wpa(Some(-0.001)), "+0.00");
        assert_eq!(wpa(None), "\u{2013}");
    }

    #[test]
    fn game_counts_stay_short() {
        assert_eq!(games(870), "870");
        assert_eq!(games(2687), "2.7K");
        assert_eq!(games(42148), "42.1K");
        assert_eq!(games(138_420), "138K");
        assert_eq!(games(999_700), "1.0M");
        assert_eq!(games(2_480_623), "2.5M");
    }

    #[test]
    fn signals_step_where_the_site_does() {
        let p = palette();
        let lit = |v: f64| if is_loss(v) { 3 - strength(v) } else { 3 + strength(v) };
        assert_eq!([1.51, 0.68, 0.21, 0.0, -0.09, -0.74, -2.38].map(lit), [5, 4, 3, 3, 3, 2, 1]);
        let games = |n| games_weight(n, &p).0;
        assert_eq!([863_900, 45_300, 11_900, 7_300, 1_400, 646].map(games), [5, 4, 3, 2, 1, 0]);
        let rate = |v| rate_weight(v, &p).0;
        assert_eq!([18.6, 6.4, 2.3, 0.6, 0.2].map(rate), [5, 3, 2, 1, 0]);
    }
}
