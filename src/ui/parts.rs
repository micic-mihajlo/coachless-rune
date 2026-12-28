//! Riot artwork elements, and the per-frame context every screen receives.

use rune::{Align, Color, El, Image, SurfaceFit, el, text};

use super::theme::{Palette, button, games, initials, segment, segments, ty, wpa};
use super::{Load, State, refresh, request_meta};
use crate::assets::{icons, ready_pixels, role_icon_el};
use crate::coachless::{Role, Stat};

/// Window width below which layouts tighten.
const COMPACT: f32 = 1120.0;

pub struct Ctx<'a> {
    pub s: &'a State,
    pub p: Palette,
    pub w: f32,
    pub h: f32,
}

impl Ctx<'_> {
    pub fn compact(&self) -> bool {
        self.w < COMPACT
    }

    pub fn gutter(&self) -> f32 {
        if self.compact() { 24.0 } else { 36.0 }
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

    fn art(&self, image: Option<Image>, name: &str, w: f32, h: f32, radius: f32) -> El {
        let frame = el()
            .size(w, h)
            .shrink_by(0.0)
            .radius(radius)
            .clip_rounded(radius)
            .fill(self.p.raised);
        match ready_pixels(&image) {
            Some(px) => frame.child(el().w_full().h_full().radius(radius).pixels_fit(px, SurfaceFit::Fill)),
            None if name.is_empty() => frame,
            None => frame
                .center()
                .child(text(initials(name)).font(ty::SMALL).color(self.p.faint)),
        }
        .label(name)
    }

    pub fn portrait(&self, key: &str, name: &str, size: f32) -> El {
        let image = self.s.assets.champion_portrait(self.s.dd_ver(), key);
        self.art(image, name, size, size, size * 0.26)
    }

    pub fn item(&self, id: i64, name: &str, size: f32) -> El {
        let image = self.s.assets.item_icon(self.s.dd_ver(), id);
        self.art(image, name, size, size, size * 0.24)
    }

    /// An item with its name, WPA and sample in the tooltip.
    pub fn item_stat(&self, stat: &Stat, size: f32) -> El {
        self.item(stat.id, &stat.name, size).help(describe(stat))
    }

    pub fn spell(&self, key: &str, name: &str, size: f32) -> El {
        let image = self.s.assets.summoner_spell_icon(self.s.dd_ver(), key);
        self.art(image, name, size, size, size * 0.24).help(name)
    }

    /// Rune art is transparent, so it sits directly on the surface with no frame.
    pub fn rune(&self, icon: &str, name: &str, size: f32) -> El {
        let frame = el().size(size, size).shrink_by(0.0).label(name);
        match ready_pixels(&self.s.assets.rune_icon(icon)) {
            Some(px) => frame.child(el().w_full().h_full().pixels_fit(px, SurfaceFit::Fit)),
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
            .continuous_corners()
            .clip_rounded(radius)
            .fill(self.p.raised)
            .label(name);
        if let Some(px) = ready_pixels(&self.s.assets.champion_loading(key)) {
            let (x, y) = (-w * FRAME, -h * FRAME);
            frame = frame.child(
                el().pin(Some(x), Some(y), Some(x), Some(y))
                    .pixels_fit(px, SurfaceFit::Fill)
                    .surface_anchor(Align::Center, anchor),
            );
        }
        frame
    }

    /// Splash art that dissolves into the page: towards the left, where text sits, and downwards.
    pub fn splash(&self, key: &str, h: f32, opacity: f32) -> El {
        let mut art = el()
            .pin(Some(self.w * 0.14), Some(0.0), Some(0.0), Some(0.0))
            .mask_fade_x(0.5, 0.0);
        if let Some(px) = ready_pixels(&self.s.assets.champion_centered_splash(key)) {
            art = art.child(
                el().w_full()
                    .h_full()
                    .pixels_fit(px, SurfaceFit::Fill)
                    .surface_anchor(Align::Center, Align::Start),
            );
        }
        el().key(format!("splash-{key}"))
            .pin(Some(0.0), Some(0.0), Some(0.0), None)
            .h(h)
            .opacity(opacity)
            .mask_fade_y(0.0, 0.62)
            .inert()
            .child(art)
    }

    /// A soft wash of the champion's colour behind the top of the page.
    pub fn wash(&self, center: [f32; 2], strength: f32) -> El {
        el().pin(Some(0.0), Some(0.0), Some(0.0), None)
            .h(self.h.max(720.0))
            .mask_fade_y(0.0, 0.6)
            .inert()
            .radial_gradient(
                center,
                self.w * 0.62,
                [
                    (0.0, self.p.tint.alpha(strength)),
                    (0.5, self.p.tint.alpha(strength * 0.32)),
                    (1.0, self.p.tint.alpha(0.0)),
                ],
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
            let icon = role_icon_el(r, 15.0, if on { self.p.text } else { self.p.faint });
            // Unselected lanes show only their icon, which every League player knows.
            let label = (on || r == Role::All).then_some(r.label());
            segment(group, &format!("{group}-{}", r.label()), Some(icon), label, on, &self.p, move |s: &mut State| {
                on_select(s, r);
            })
            .label(r.label())
            .help(r.label())
        }))
    }
}

/// `"Runaan's Hurricane, +1.15 WPA in 9.1k games"`.
pub fn describe(stat: &Stat) -> String {
    match stat.wpa {
        Some(_) => format!("{}, {} WPA in {} games", stat.name, wpa(stat.wpa), games(stat.games)),
        None => stat.name.clone(),
    }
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
