//! Visual design tokens, custom `rune-kit` theme, typography scale, and shared surface primitives.
//!
//! League-meets-Linear obsidian palette: deep cosmic surfaces, sharp 1px top-lit hairlines,
//! restrained warm hextech gold (`#D4AF6A`) reserved for focal moments, emerald (`#34D399`) for
//! positive winrate/WPA, and coral (`#FB7185`) for matchup danger or negative deltas.

use rune::tok::TextStyle;
use rune::{Color, El, el, text};
use rune_kit::{
    ButtonMetrics, BySize, FieldMetrics, Kit, PaletteFocus, PaletteSeed, Radius,
};

/// Semantic color palette for the entire Coachless desktop interface.
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color,
    pub sidebar: Color,
    pub surface1: Color,
    pub surface2: Color,
    pub surface3: Color,
    pub surface_glass: Color,
    pub border: Color,
    pub border_strong: Color,
    pub border_top: Color,
    pub border_bottom: Color,
    pub text: Color,
    pub text_muted: Color,
    pub text_faint: Color,
    pub gold: Color,
    pub gold_bright: Color,
    pub gold_soft: Color,
    pub gold_border: Color,
    pub emerald: Color,
    pub emerald_soft: Color,
    pub emerald_border: Color,
    pub coral: Color,
    pub coral_soft: Color,
    pub coral_border: Color,
    pub sky: Color,
    pub sky_soft: Color,
    pub sky_border: Color,
    pub violet: Color,
    pub violet_soft: Color,
    pub violet_border: Color,
    pub hover: Color,
    pub press: Color,
    pub shadow: Color,
    pub shadow_deep: Color,
    pub scrim: Color,
}

/// Returns the canonical obsidian + hextech gold palette.
pub fn palette() -> Palette {
    Palette {
        bg: Color::srgb(0x090A0F),
        sidebar: Color::srgb(0x0C0E15),
        surface1: Color::srgb(0x11141E),
        surface2: Color::srgb(0x171B28),
        surface3: Color::srgb(0x202638),
        surface_glass: Color::srgba(0x11141EC2),
        border: Color::srgba(0xFFFFFF15),
        border_strong: Color::srgba(0xFFFFFF29),
        border_top: Color::srgba(0xFFFFFF1E),
        border_bottom: Color::srgba(0xFFFFFF08),
        text: Color::srgb(0xF3F5FA),
        text_muted: Color::srgb(0x9BA5BC),
        text_faint: Color::srgb(0x6B758E),
        gold: Color::srgb(0xD4AF6A),
        gold_bright: Color::srgb(0xF1D79E),
        gold_soft: Color::srgba(0xD4AF6A22),
        gold_border: Color::srgba(0xD4AF6A66),
        emerald: Color::srgb(0x34D399),
        emerald_soft: Color::srgba(0x34D39920),
        emerald_border: Color::srgba(0x34D39952),
        coral: Color::srgb(0xFB7185),
        coral_soft: Color::srgba(0xFB718520),
        coral_border: Color::srgba(0xFB718555),
        sky: Color::srgb(0x60A5FA),
        sky_soft: Color::srgba(0x60A5FA20),
        sky_border: Color::srgba(0x60A5FA4D),
        violet: Color::srgb(0xA78BFA),
        violet_soft: Color::srgba(0xA78BFA22),
        violet_border: Color::srgba(0xA78BFA55),
        hover: Color::srgba(0xFFFFFF0D),
        press: Color::srgba(0xFFFFFF17),
        shadow: Color::srgba(0x00000068),
        shadow_deep: Color::srgba(0x00000099),
        scrim: Color::srgba(0x05060AC8),
    }
}

/// Editorial typographic scale using tabular numerals (`tnum`) for aligned stats.
pub mod ty {
    use super::TextStyle;

    pub const HERO: TextStyle = TextStyle::new(30.0, 760.0).tracking(-0.55);
    pub const PAGE_TITLE: TextStyle = TextStyle::new(22.0, 720.0).tracking(-0.35);
    pub const CARD_TITLE: TextStyle = TextStyle::new(15.5, 660.0).tracking(-0.15);
    pub const METRIC_LG: TextStyle = TextStyle::new(20.0, 720.0).features("'tnum' 1");
    pub const BODY: TextStyle = TextStyle::new(13.5, 500.0);
    pub const BODY_STRONG: TextStyle = TextStyle::new(13.5, 640.0);
    pub const LABEL: TextStyle = TextStyle::new(12.0, 520.0);
    pub const LABEL_STRONG: TextStyle = TextStyle::new(12.0, 650.0);
    pub const MICRO: TextStyle = TextStyle::new(10.5, 700.0).tracking(0.85);
    pub const MONO_SM: TextStyle = TextStyle::new(12.0, 540.0).mono().features("'tnum' 1");
    pub const MONO_MD: TextStyle = TextStyle::new(13.5, 640.0).mono().features("'tnum' 1");
}

/// Builds a bespoke dark `rune-kit` `Kit` harmonized with our obsidian + hextech gold palette.
pub fn build_kit() -> Kit {
    let base = rune_theme_opencode::kit(true);
    let p = palette();
    let mut k = Kit::from_palette_focus(
        PaletteSeed {
            bg: p.surface1,
            fg: p.text,
            accent: p.gold,
        },
        PaletteFocus::Accent,
    );
    k.glyph = base.glyph.clone();
    k.c.page = p.bg;
    k.c.bg_base = p.surface2;
    k.c.bg_deep = p.sidebar;
    k.c.layer_01 = p.surface1;
    k.c.layer_02 = p.surface2;
    k.c.layer_03 = p.surface3;
    k.c.bg_button_neutral = p.surface2;
    k.c.bg_contrast = p.gold;
    k.c.text_contrast = Color::srgb(0x0B0C10);
    k.c.icon_contrast = Color::srgb(0x0B0C10);
    k.c.bg_icon_button_contrast = p.gold;
    k.c.submit_fg = Color::srgb(0x0B0C10);
    k.c.submit_icon = Color::srgb(0x0B0C10);
    k.c.border_base = p.border;
    k.c.border_strong = p.border_strong;
    k.radius = Radius {
        xs: 4.0,
        sm: 6.0,
        md: 8.0,
        lg: 12.0,
        xl: 16.0,
    };

    let btn = |height, padding_x, radius, icon| ButtonMetrics {
        height,
        padding_x,
        radius,
        icon,
    };
    k.metrics.button = Some(BySize {
        mini: btn(24.0, 9.0, 6.0, 12.0),
        small: btn(28.0, 11.0, 7.0, 14.0),
        regular: btn(34.0, 14.0, 8.0, 15.0),
        large: btn(38.0, 18.0, 10.0, 16.0),
        extra_large: btn(42.0, 20.0, 12.0, 18.0),
    });
    k.metrics.field = Some(FieldMetrics {
        height: 34.0,
        large_height: 38.0,
        padding_x: 11.0,
        ..FieldMetrics::kit(&k)
    });
    k.legible_text()
}

/// Top-lit obsidian card container with subtle depth shadow.
pub fn card(p: &Palette) -> El {
    el().radius(14.0)
        .continuous_corners()
        .fill(p.surface1)
        .border_gradient(1.0, p.border_top, p.border_bottom)
        .shadow(8.0, 24.0, p.shadow)
}

/// Crisp rounded status/metadata pill.
pub fn pill(label: impl Into<String>, fg: Color, bg: Color, border: Color) -> El {
    el().px(9.0)
        .py(3.5)
        .radius(6.0)
        .fill(bg)
        .border(1.0, border)
        .center()
        .child(text(label.into()).font(ty::LABEL_STRONG).color(fg))
}

/// Compact uppercase micro-pill.
pub fn micro_pill(label: impl Into<String>, fg: Color, bg: Color, border: Color) -> El {
    el().px(7.0)
        .py(2.5)
        .radius(5.0)
        .fill(bg)
        .border(1.0, border)
        .center()
        .child(text(label.into()).font(ty::MICRO).color(fg))
}

/// Tier badge styled with semantic Riot-inspired hierarchy (`S+` gold, `S` amber, `A` sky, `B` emerald).
pub fn tier_badge(tier: &str, p: &Palette) -> El {
    let (fg, bg, border) = match tier {
        "S+" => (p.gold_bright, p.gold_soft, p.gold_border),
        "S" => (Color::srgb(0xFBBF24), Color::srgba(0xFBBF2420), Color::srgba(0xFBBF2452)),
        "A" => (p.sky, p.sky_soft, p.sky_border),
        "B" => (p.emerald, p.emerald_soft, p.emerald_border),
        "C" => (p.text_muted, p.surface2, p.border_strong),
        _ => (p.coral, p.coral_soft, p.coral_border),
    };
    el().min_w(34.0)
        .px(8.0)
        .py(3.0)
        .radius(6.0)
        .fill(bg)
        .border(1.0, border)
        .center()
        .child(text(tier).font(ty::LABEL_STRONG).color(fg))
}

/// Color for a winrate percentage (`50.0` baseline).
pub fn wr_color(wr: f64, p: &Palette) -> Color {
    if wr >= 52.0 {
        p.gold_bright
    } else if wr >= 50.0 {
        p.emerald
    } else if wr >= 48.5 {
        p.text_muted
    } else {
        p.coral
    }
}

/// Color for a WPA delta (Win Probability Added).
pub fn wpa_color(wpa: f64, p: &Palette) -> Color {
    if wpa >= 0.0 {
        p.emerald
    } else {
        p.coral
    }
}

/// Formats game counts cleanly (`42148` -> `"42.1k"`, `2687` -> `"2,687"`).
pub fn format_games(games: i64) -> String {
    if games >= 100_000 {
        format!("{:.0}k", games as f64 / 1000.0)
    } else if games >= 10_000 {
        format!("{:.1}k", games as f64 / 1000.0)
    } else if games >= 1_000 {
        format!("{},{:03}", games / 1000, games % 1000)
    } else {
        games.to_string()
    }
}

/// Extracts clean 1-2 character fallback initials for a champion or item name while icons load.
///
/// Strips apostrophes before word-splitting so possessives like `"Doran's Blade"` become `"DB"`
/// and `"Guinsoo's Rageblade"` becomes `"GR"`.
pub fn initials(name: &str) -> String {
    let cleaned: String = name.chars().filter(|&c| c != '\'' && c != '’').collect();
    let mut parts = cleaned
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty());
    let first = parts.next().unwrap_or("?");
    if let Some(second) = parts.next() {
        let a = first.chars().next().unwrap_or('?');
        let b = second.chars().next().unwrap_or('?');
        format!("{a}{b}").to_uppercase()
    } else {
        first.chars().take(2).collect::<String>().to_uppercase()
    }
}

#[cfg(test)]
mod tests {
    use super::initials;

    #[test]
    fn initials_strip_apostrophes_cleanly() {
        assert_eq!(initials("Doran's Blade"), "DB");
        assert_eq!(initials("Guinsoo's Rageblade"), "GR");
        assert_eq!(initials("Lethal Tempo"), "LT");
        assert_eq!(initials("Flash"), "FL");
    }
}
