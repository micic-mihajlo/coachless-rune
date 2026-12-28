//! Champ select: both teams as a wall of portraits, then the build for the player's champion.
//! Pressing an enemy sets the matchup.

use rune::{Color, El, col, el, row, text};

use super::builds::report_body;
use super::chrome::TITLEBAR_H;
use super::parts::Ctx;
use super::theme::{button, empty_state, pressable, ty};
use super::{Load, State, Tab, open_tab, set_matchup};
use crate::assets::{icons, role_icon_el, ui_icon_el};
use crate::lcu::DraftSlot;

pub fn view(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    if !s.lcu.in_champ_select {
        return c.page(col().h(c.h).pt(TITLEBAR_H).pb(TITLEBAR_H * 1.5).justify_center().child(waiting(c)));
    }
    let gap = 8.0;
    let versus = 56.0;
    let w = ((c.content_w() - versus - gap * 10.0) / 10.0).min(118.0);
    let h = (w * 1.7).min(c.h * 0.3);
    let team = |slots: &[DraftSlot], enemy: bool| {
        row()
            .gap(gap)
            .children(slots.iter().enumerate().map(|(i, slot)| card(c, slot, i, enemy, w, h)))
    };
    let arena = row()
        .w_full()
        .justify_between()
        .items_center()
        .child(team(&s.lcu.allies, false))
        .child(text("vs").font(ty::HEADING).color(p.muted))
        .child(team(&s.lcu.enemies, true));
    let caption = row()
        .w_full()
        .justify_between()
        .child(text("Your team").font(ty::LABEL_STRONG).color(p.muted))
        .child(text("Choose an enemy to set your matchup").font(ty::LABEL).color(p.muted));
    let mut body = col()
        .w_full()
        .pt(TITLEBAR_H + 22.0)
        .pb(48.0)
        .gap(12.0)
        .child(caption)
        .child(arena);
    body = match s.shown_report() {
        _ if s.lcu.local_champion.is_none() => body.child(empty_state(
            "Waiting for your pick",
            "Hover or lock a champion and its build appears here.",
            None,
            p,
        )),
        _ if s.build_error.is_some() => {
            body.child(empty_state("Couldn't load your build", s.build_error.as_deref().unwrap_or_default(), None, p))
        }
        Some(report) => body.child(el().h(4.0)).child(report_body(c, report)),
        None if s.build_load == Load::Loading => body.child(empty_state("Loading your build", "This takes a second or two.", None, p)),
        None => body,
    };
    col().w_full().child(c.wash([0.3, 0.0], 0.14)).child(c.page(body))
}

fn card(c: &Ctx, slot: &DraftSlot, i: usize, enemy: bool, w: f32, h: f32) -> El {
    let p = &c.p;
    let picked = slot.champion_id > 0;
    let key = slot.champion_key.clone().unwrap_or_default();
    let matchup = enemy && picked && c.s.vs_key == key;
    let ring = match (slot.is_local, matchup) {
        (true, _) => Some(p.tint),
        (_, true) => Some(p.bad),
        _ => None,
    };
    let label = col()
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .px(9.0)
        .pt(30.0)
        .pb(9.0)
        .gap(2.0)
        .gradient(Color::srgba(0x0D0E1000), Color::srgba(0x0D0E10EB))
        .child(
            text(&slot.champion_name)
                .font(ty::LABEL_STRONG)
                .color(if picked { p.text } else { p.muted })
                .truncate(),
        )
        .child(
            row()
                .h(15.0)
                .gap(5.0)
                .items_center()
                .children(slot.role.map(|r| role_icon_el(r, 12.0, p.muted)))
                .children(
                    (slot.is_local || matchup)
                        .then(|| text(if matchup { "Matchup" } else { "You" }).font(ty::SMALL).color(p.text)),
                ),
        );
    let art = if picked {
        c.loading_art(&key, "", w, h, 14.0)
    } else {
        el().size(w, h)
            .radius(14.0)
            .continuous_corners()
            .clip_rounded(14.0)
            .fill(Color::srgba(0xFFFFFF08))
    };
    let mut tile = art.key(format!("{}-{i}", if enemy { "enemy" } else { "ally" })).child(label);
    if let Some(color) = ring {
        tile = tile.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(14.0)
                .continuous_corners()
                .border(2.0, color),
        );
    }
    if !(enemy && picked) {
        return tile;
    }
    let name = slot.champion_name.clone();
    pressable(tile, p, move |s: &mut State| set_matchup(s, &name, &key))
        .checked(matchup)
        .label(format!("Set matchup to {}", slot.champion_name))
        .hover_brightness(1.1)
}

fn waiting(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let title = if s.lcu.connected { "Ready for champ select" } else { "League isn't open" };
    col()
        .w_full()
        .items_center()
        .child(
            el().size(72.0, 72.0)
                .radius(22.0)
                .continuous_corners()
                .fill(p.panel)
                .center()
                .child(ui_icon_el(&icons::SWORDS, 30.0, if s.lcu.connected { p.good } else { p.muted })),
        )
        .child(
            empty_state(
                title,
                if s.lcu.connected {
                    "Your draft, lane opponent and build show up here as soon as champ select starts."
                } else {
                    "Start the League client and this page follows your draft, lane opponent and build."
                },
                Some(button("to-builds", None, "Browse builds", p, |s: &mut State| open_tab(s, Tab::Builds))),
                p,
            )
            .py(22.0),
        )
}
