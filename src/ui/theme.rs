//! Colour, type, and the small set of controls every screen is built from.
//!
//! The interface is neutral graphite. Colour carries meaning in exactly three places: blue and
//! orange for win probability gained and lost (distinguishable with any colour vision), and one
//! tint sampled from the current champion's splash art.

use rune::tok::{TextStyle, motion};
use rune::{Align, Color, Cursor, El, Icon, IntoPressHandler, col, el, row, text};

use crate::assets::ui_icon_el;

/// Tint used before a champion's splash has loaded.
const DEFAULT_TINT: u32 = 0xD8C7A6;

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color,
    pub panel: Color,
    pub raised: Color,
    pub line: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    /// Win probability gained.
    pub good: Color,
    /// Win probability lost.
    pub bad: Color,
    /// The current champion's colour.
    pub tint: Color,
    /// Text on a `text`-coloured surface.
    pub ink: Color,
    pub hover: Color,
    pub press: Color,
}

pub fn palette(tint: Option<Color>) -> Palette {
    Palette {
        bg: Color::srgb(0x0D0E10),
        panel: Color::srgb(0x16171A),
        raised: Color::srgb(0x222428),
        line: Color::srgba(0xFFFFFF12),
        text: Color::srgb(0xF4F2ED),
        muted: Color::srgb(0xA9A8A3),
        faint: Color::srgb(0x85847F),
        good: Color::srgb(0x74B9FF),
        bad: Color::srgb(0xFF9066),
        tint: tint.unwrap_or(Color::srgb(DEFAULT_TINT)),
        ink: Color::srgb(0x131416),
        hover: Color::srgba(0xFFFFFF0C),
        press: Color::srgba(0xFFFFFF16),
    }
}

/// Tracking tightens as size grows; numbers always use tabular figures so columns line up.
pub mod ty {
    use super::TextStyle;

    const TNUM: &str = "'tnum' 1";

    pub const HERO: TextStyle = TextStyle::new(56.0, 720.0).tracking(-1.9).lh(58.0);
    pub const HERO_SMALL: TextStyle = TextStyle::new(44.0, 720.0).tracking(-1.4).lh(46.0);
    pub const FIGURE: TextStyle = TextStyle::new(40.0, 640.0).tracking(-1.2).lh(42.0).features(TNUM);
    pub const TITLE: TextStyle = TextStyle::new(28.0, 680.0).tracking(-0.7).lh(34.0);
    pub const HEADING: TextStyle = TextStyle::new(16.0, 620.0).tracking(-0.2);
    pub const BODY: TextStyle = TextStyle::new(13.5, 450.0).lh(20.0);
    pub const BODY_STRONG: TextStyle = TextStyle::new(13.5, 600.0);
    pub const LABEL: TextStyle = TextStyle::new(12.5, 500.0);
    pub const LABEL_STRONG: TextStyle = TextStyle::new(12.5, 620.0);
    pub const SMALL: TextStyle = TextStyle::new(11.5, 500.0).tracking(0.05);
    pub const NUM: TextStyle = TextStyle::new(13.0, 600.0).features(TNUM);
    pub const NUM_SMALL: TextStyle = TextStyle::new(11.5, 500.0).features(TNUM);
}

pub fn panel(p: &Palette) -> El {
    col()
        .w_full()
        .padding(20.0)
        .radius(18.0)
        .continuous_corners()
        .fill(p.panel)
        .border_gradient(1.0, Color::srgba(0xFFFFFF14), Color::srgba(0xFFFFFF06))
}

/// Press and hover behaviour shared by everything clickable.
pub fn pressable<M>(e: El, p: &Palette, on_press: impl IntoPressHandler<M>) -> El {
    e.role("button")
        .hover(p.hover)
        .press(p.press)
        .press_scale(0.97)
        .cursor(Cursor::Pointer)
        .focus_ring(2.0, 2.0, p.text)
        .on_press(on_press)
}

fn button_body(key: &str, icon: Option<&'static Icon>, label: &str, fg: Color) -> El {
    let mut b = row()
        .key(key)
        .h(36.0)
        .px(14.0)
        .gap(7.0)
        .items_center()
        .justify_center()
        .radius(10.0)
        .continuous_corners();
    if let Some(ic) = icon {
        b = b.child(ui_icon_el(ic, 15.0, fg));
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
        .fill(p.text)
        .hover_brightness(0.92)
}

pub fn button<M>(
    key: &str,
    icon: Option<&'static Icon>,
    label: &str,
    p: &Palette,
    on_press: impl IntoPressHandler<M>,
) -> El {
    pressable(button_body(key, icon, label, p.text), p, on_press).fill(p.raised)
}

pub fn icon_button<M>(
    key: &str,
    icon: &'static Icon,
    label: &str,
    p: &Palette,
    on_press: impl IntoPressHandler<M>,
) -> El {
    pressable(
        el().key(key).size(32.0, 32.0).radius(9.0).center(),
        p,
        on_press,
    )
    .label(label)
    .help(label)
    .child(ui_icon_el(icon, 16.0, p.muted))
}

/// A small text button for a secondary way onwards, such as a list's "See all".
pub fn quiet_button<M>(
    key: &str,
    icon: Option<El>,
    label: &str,
    p: &Palette,
    on_press: impl IntoPressHandler<M>,
) -> El {
    pressable(
        row().key(key).h(28.0).px(8.0).gap(4.0).items_center().shrink_by(0.0).radius(8.0),
        p,
        on_press,
    )
    .children(icon)
    .child(text(label).font(ty::LABEL_STRONG).color(p.muted))
}

/// A selected pill that glides between the options of one control.
pub fn selection_pill(group: &str, radius: f32, fill: Color) -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(radius)
        .fill(fill)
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
    let mut content = row().items_center().gap(6.0).children(icon);
    if let Some(label) = label {
        content = content.child(
            text(label)
                .font(ty::LABEL_STRONG)
                .color(if active { p.text } else { p.muted }),
        );
    }
    let mut seg = el().key(key).h(30.0).px(11.0).radius(8.0).center();
    if active {
        seg = seg.child(selection_pill(group, 8.0, Color::srgba(0xFFFFFF1F)));
    }
    pressable(seg, p, on_press)
        .hover(if active { Color::TRANSPARENT } else { p.hover })
        .checked(active)
        .child(content)
}

pub fn segments(items: impl IntoIterator<Item = El>) -> El {
    row()
        .gap(2.0)
        .padding(3.0)
        .radius(11.0)
        .fill(Color::srgba(0xFFFFFF0D))
        .children(items)
}

pub fn heading(title: &str, p: &Palette) -> El {
    text(title).font(ty::HEADING).color(p.text)
}

/// A short message with an optional action, for locked data and fallbacks.
pub fn notice(message: &str, action: Option<El>, p: &Palette) -> El {
    row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(16.0)
        .px(16.0)
        .py(10.0)
        .radius(14.0)
        .fill(p.panel)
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

/// `+1.15`, `−0.74`, or an en dash when the sample is too small to score.
pub fn wpa(value: Option<f64>) -> String {
    match value {
        Some(v) if v < -0.004 => format!("\u{2212}{:.2}", v.abs()),
        Some(v) => format!("+{:.2}", v.abs()),
        None => "\u{2013}".into(),
    }
}

pub fn wpa_color(value: Option<f64>, p: &Palette) -> Color {
    match value {
        // Within a tenth of a point is noise, so it gets no colour.
        Some(v) if v >= 0.1 => p.good,
        Some(v) if v <= -0.1 => p.bad,
        Some(_) => p.muted,
        None => p.faint,
    }
}

pub fn tier_mark(tier: &str, p: &Palette) -> El {
    let base = el().h(22.0).min_w(30.0).px(7.0).radius(7.0).center();
    match tier {
        "S+" => base.fill(p.text).child(text(tier).font(ty::LABEL_STRONG).color(p.ink)),
        "S" => base.fill(p.raised).child(text(tier).font(ty::LABEL_STRONG).color(p.text)),
        "A" => base.fill(p.panel).child(text(tier).font(ty::LABEL_STRONG).color(p.muted)),
        _ => base.child(text(tier).font(ty::LABEL).color(p.faint)),
    }
}

/// `870`, `2.7k`, `42.1k`, `138k`.
pub fn games(n: i64) -> String {
    match n {
        100_000.. => format!("{}k", (n + 500) / 1000),
        1_000.. => format!("{:.1}k", n as f64 / 1000.0),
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
        assert_eq!(games(2687), "2.7k");
        assert_eq!(games(42148), "42.1k");
        assert_eq!(games(138420), "138k");
    }
}
