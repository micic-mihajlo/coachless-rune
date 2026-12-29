//! Riot artwork elements, and the per-frame context every screen receives.

use std::f32::consts::{FRAC_PI_2, PI};

use rune::{Align, Color, Curve, El, Image, SurfaceFit, el, text};

use super::chrome::TITLEBAR_H;
use super::theme::{Palette, button, empty_state, games, initials, palette, segment, segments, ty, wpa};
use super::{Load, State, refresh, request_meta};
use crate::assets::{GLOW_SHARE, icons, ready_pixels, role_icon_el};
use crate::coachless::{RankTier, Role, Stat};

/// Page width below which layouts tighten.
const COMPACT: f32 = 1120.0;
/// Space above a page. Clears the window's buttons, which Windows puts in the top right corner.
pub const PAGE_TOP: f32 = TITLEBAR_H + 4.0;

pub struct Ctx<'a> {
    pub s: &'a State,
    pub p: Palette,
    /// What the sidebar leaves of the window.
    pub w: f32,
    pub h: f32,
    /// How much of art's colour is gone, in percent. See [`Ctx::greyed`].
    grey: u8,
}

impl<'a> Ctx<'a> {
    pub fn new(s: &'a State, w: f32, h: f32) -> Self {
        Self { s, p: palette(), w, h, grey: 0 }
    }

    pub fn compact(&self) -> bool {
        self.w < COMPACT
    }

    pub fn gutter(&self) -> f32 {
        if self.compact() { 28.0 } else { 40.0 }
    }

    /// Width available to page content. The cap grows on very wide windows, so a maximised
    /// window isn't mostly margin.
    pub fn content_w(&self) -> f32 {
        let cap = 1320.0 + ((self.w - 1720.0) * 0.4).clamp(0.0, 320.0);
        (self.w - 2.0 * self.gutter()).min(cap)
    }

    /// Centres page content and caps its width on large monitors.
    pub fn page(&self, content: El) -> El {
        el().w_full()
            .justify_center()
            .child(content.w(self.content_w()))
    }

    /// Stands in for what is still loading. Says so only once it has taken a moment.
    pub fn loading(&self, title: &str, body: &str) -> El {
        if self.s.is_scene {
            // Nothing is on its way, so don't say it is.
            let body = "It only shows recorded data. The real app loads this from Coachless.";
            return empty_state("Not in this preview", body, None, &self.p);
        }
        if self.s.slow { empty_state(title, body, None, &self.p) } else { el() }
    }

    /// Whether the build on screen is about to be replaced, and has been for a moment.
    pub fn build_loading(&self) -> bool {
        self.s.slow && self.s.build_load == Load::Loading
    }

    /// Whether the tier list or roulette is on its way, including the patch data it waits for.
    pub fn list_loading(&self) -> bool {
        self.s.list_load == Load::Loading || (self.s.dd.is_none() && self.s.build_error.is_none())
    }

    /// Why the tier list or roulette couldn't load.
    pub fn list_error(&self) -> Option<&str> {
        let s = self.s;
        s.list_error.as_deref().or(s.build_error.as_deref().filter(|_| s.dd.is_none()))
    }

    pub fn retry_list(&self) -> El {
        button("retry", Some(&icons::REFRESH), "Try again", &self.p, |s: &mut State| {
            if s.dd.is_some() { refresh(s) } else { request_meta(s) }
        })
    }

    /// The same screen, drawing art with `percent` of its colour gone. For whatever isn't chosen.
    pub fn greyed(&self, percent: u8) -> Ctx<'_> {
        Ctx { grey: percent, ..*self }
    }

    fn toned(&self, image: Option<Image>) -> Option<Image> {
        if self.grey == 0 { image } else { self.s.assets.greyed(&image, self.grey) }
    }

    fn art(&self, image: Option<Image>, name: &str, w: f32, h: f32, radius: f32) -> El {
        let frame = el().size(w, h).shrink_by(0.0).radius(radius).label(name);
        match ready_pixels(&self.toned(image)) {
            Some(px) => frame.pixels_fit(px, SurfaceFit::Fill),
            None if name.is_empty() => frame.fill(self.p.raised),
            None => frame
                .fill(self.p.raised)
                .center()
                .child(text(initials(name)).font(ty::SMALL).color(self.p.faint)),
        }
    }

    pub fn portrait(&self, key: &str, name: &str, size: f32) -> El {
        let image = self.s.assets.champion_portrait(self.s.dd_ver(), key);
        self.art(image, name, size, size, icon_radius(size))
    }

    pub fn item(&self, id: i64, name: &str, size: f32) -> El {
        let image = self.s.assets.item_icon(self.s.dd_ver(), id);
        self.art(image, name, size, size, icon_radius(size))
    }

    /// An item with its name, WPA and sample in the tooltip.
    pub fn item_stat(&self, stat: &Stat, size: f32) -> El {
        self.item(stat.id, &stat.name, size).help(describe(stat))
    }

    pub fn spell(&self, key: &str, name: &str, size: f32) -> El {
        let image = self.s.assets.summoner_spell_icon(self.s.dd_ver(), key);
        self.art(image, name, size, size, icon_radius(size)).help(name)
    }

    /// One of a champion's abilities, 0 to 3 for Q to R.
    pub fn ability(&self, key: &str, slot: usize, size: f32) -> El {
        const LETTERS: [&str; 4] = ["Q", "W", "E", "R"];
        self.art(self.s.assets.ability_icon(key, slot), LETTERS[slot], size, size, icon_radius(size))
    }

    /// A rank's crest, as Coachless draws it.
    pub fn crest(&self, tier: RankTier, size: f32) -> El {
        let frame = el().size(size, size).shrink_by(0.0).a11y_hidden();
        match ready_pixels(&self.s.assets.coachless_image(&tier.crest_url())) {
            Some(px) => frame.pixels_fit(px, SurfaceFit::Fit),
            None => frame,
        }
    }

    /// Rune art is transparent, so it sits directly on the surface with no frame.
    pub fn rune(&self, icon: &str, name: &str, size: f32) -> El {
        let frame = el().size(size, size).shrink_by(0.0).label(name);
        match ready_pixels(&self.toned(self.s.assets.rune_icon(icon))) {
            Some(px) => frame.pixels_fit(px, SurfaceFit::Fit),
            None => frame.radius(size / 2.0).fill(self.p.raised),
        }
    }

    pub fn loading_art(&self, key: &str, name: &str, w: f32, h: f32, radius: f32) -> El {
        // Riot bakes a dark frame into this art, so it's drawn oversized and the frame cropped.
        const FRAME: f32 = 0.045;
        // Shorter frames lose the feet, never the face. These three have theirs low in the art.
        let anchor = if matches!(key, "KogMaw" | "Gnar" | "Zac") { Align::End } else { Align::Start };
        let mut frame = el()
            .size(w, h)
            .radius(radius)
            .clip_rounded(radius)
            .fill(self.p.raised)
            .label(name);
        if let Some(px) = ready_pixels(&self.toned(self.s.assets.champion_loading(key))) {
            let (x, y) = (-w * FRAME, -h * FRAME);
            frame = frame.child(
                el().pin(Some(x), Some(y), Some(x), Some(y))
                    .pixels_fit(px, SurfaceFit::Fill)
                    .surface_anchor(Align::Center, anchor),
            );
        }
        frame
    }

    /// Splash art `w` wide along the right of a panel `h` tall. It dissolves towards the panel's
    /// text, and a little downwards.
    pub fn hero_art(&self, key: &str, w: f32, h: f32) -> El {
        /// How far down the art's spare height the panel looks. Faces are near the top.
        const LOOK: f32 = 0.2;
        let tall = (w * 9.0 / 16.0).max(h);
        let mut art = el().absolute(0.0, (h - tall) * LOOK).size(w, tall);
        if let Some(px) = ready_pixels(&self.s.assets.champion_centered_splash(key)) {
            art = art.pixels_fit(px, SurfaceFit::Fill);
        }
        // The panel is one flat colour, so painting that over the art looks the same as fading it out.
        let over = || el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
        let ground = self.p.panel;
        el().key(format!("hero-{key}"))
            .pin(None, Some(0.0), Some(0.0), None)
            .size(w, h)
            .clip_rounded(0.0)
            .inert()
            .child(art)
            .child(over().linear_gradient(FRAC_PI_2, [(0.0, ground), (0.6, ground.alpha(0.0))]))
            .child(over().linear_gradient(PI, [(0.5, ground.alpha(0.0)), (1.0, ground.alpha(0.7))]))
    }

    /// A champion's splash, blurred until only its colours are left, behind the top of a page.
    pub fn glow(&self, key: &str, h: f32) -> El {
        // The site lights the middle 60% of the page, from a little above it to a little below.
        let (w, tall) = (self.w * 0.6 / GLOW_SHARE, h * 1.2 / GLOW_SHARE);
        let mut light = el().key(format!("glow-{key}")).absolute((self.w - w) / 2.0, (h - tall) / 2.0).size(w, tall);
        if let Some(px) = ready_pixels(&self.s.assets.glow(&self.s.assets.champion_centered_splash(key))) {
            light = light.pixels_fit(px, SurfaceFit::Stretch).opacity(0.32);
        }
        let ground = self.p.bg;
        el().pin(Some(0.0), Some(0.0), Some(0.0), None).h(h).clip_rounded(0.0).inert().child(light).child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .linear_gradient(PI, [(0.45, ground.alpha(0.0)), (1.0, ground)]),
        )
    }

    pub fn role_control(
        &self,
        group: &str,
        roles: &[Role],
        active: Role,
        on_select: fn(&mut State, Role),
    ) -> El {
        segments(roles.iter().map(|&r| {
            let on = r == active;
            // Every League player knows these, so they go without labels.
            let color = match (on, r) {
                (true, Role::All) => self.p.good,
                (true, _) => self.p.text,
                (false, _) => self.p.faint,
            };
            let icon = role_icon_el(r, 18.0, color).group_color(if on { color } else { self.p.text });
            segment(group, &format!("{group}-{}", r.label()), Some(icon), None, on, &self.p, move |s: &mut State| {
                on_select(s, r);
            })
            .label(r.label())
            .help(r.label())
        }))
    }
}

/// The site rounds icons by 8 points, and tiny ones less so they don't turn into circles.
fn icon_radius(size: f32) -> f32 {
    (size * 0.25).min(8.0)
}

/// `"Runaan's Hurricane, +1.15 WPA in 9.1K games"`.
pub fn describe(stat: &Stat) -> String {
    match stat.wpa {
        Some(_) => format!("{}, {} WPA in {} games", stat.name, wpa(stat.wpa), games(stat.games)),
        None => stat.name.clone(),
    }
}

// Cards standing one behind the other, as on Coachless's front page: how far away the eye is, how
// much deeper each card stands than the one before it, and how much further it turns.
const EYE: f32 = 1500.0;
const RECESS: f32 = 150.0;
const TURN_DEGREES: f32 = 16.0;

/// Stands a card `away` places from the front one, with `gap` points from each to the next.
pub fn standing(card: El, away: f32, gap: f32, glide: Curve) -> El {
    let scale = EYE / (EYE + RECESS * away.abs());
    card.perspective(EYE)
        .offset(away * gap * scale, 0.0)
        .offset_motion(glide)
        .scale(scale)
        .scale_motion(glide)
        .rotate_y((away * -TURN_DEGREES).to_radians())
        .rotate_y_motion(glide)
}

/// Darkens a card the further back it stands. A brightness filter would leave its art as it is.
pub fn shade(away: f32, glide: Curve) -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::BLACK)
        .opacity(0.26 * away.abs())
        .opacity_motion(glide)
        .inert()
}

/// Text along the bottom of a card, dark enough behind it to read over any art.
pub fn card_text(content: El) -> El {
    let ground = Color::srgb(0x080809);
    content
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .px(14.0)
        .pt(60.0)
        .pb(14.0)
        .linear_gradient(PI, [(0.0, ground.alpha(0.0)), (0.38, ground.alpha(0.82)), (1.0, ground.alpha(0.96))])
}

/// A ring around the recommended choice.
pub fn ringed(icon: El, size: f32, radius: f32, color: Color) -> El {
    el().size(size + 8.0, size + 8.0)
        .shrink_by(0.0)
        .radius(radius + 4.0)
        .border(2.0, color)
        .center()
        .child(icon)
}
