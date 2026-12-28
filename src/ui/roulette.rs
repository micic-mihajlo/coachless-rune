//! Roulette: a reel of off-meta picks. Cards sit on a loop around the centre; spinning moves the
//! loop, and the winner's splash fades in behind the reel when it lands.

use std::f32::consts::FRAC_PI_2;

use rune::tok::motion;
use rune::{Color, El, col, el, row, text};

use super::chrome::TITLEBAR_H;
use super::parts::Ctx;
use super::theme::{button, empty_state, games, pressable, primary_button, quiet_button, ty};
use super::{RouletteAnim, State, Tab, open_build_for, open_tab, refresh, start_spin};
use crate::assets::{icons, role_icon_el, ui_icon_el};
use crate::coachless::{FunBuildEntry, Role};

/// Cards further than this from the centre are invisible, so they can loop round unseen.
const VISIBLE: i32 = 3;

pub fn view(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let spinning = s.roulette_anim != RouletteAnim::Idle;
    let back = ui_icon_el(&icons::CHEVRON_DOWN, 13.0, p.muted).rotate(FRAC_PI_2);
    let header = row()
        .w_full()
        .items_end()
        .justify_between()
        .gap(20.0)
        .child(
            col()
                .gap(4.0)
                .child(
                    quiet_button("back", Some(back), "Tier list", p, |s: &mut State| open_tab(s, Tab::TierList))
                        .label("Back to the tier list")
                        .self_start()
                        // Its padding hangs outside, so the arrow lines up with the title.
                        .ml(-8.0),
                )
                .child(text("Roulette").font(ty::TITLE).color(p.text))
                .child(
                    text("Picks that win more than half their games and almost nobody plays.")
                        .font(ty::BODY)
                        .color(p.muted),
                ),
        )
        .child(c.role_control("fun-role", &Role::ALL_WITH_ANY, s.fun_role, |s, r| {
            s.fun_role = r;
            refresh(s);
        }));
    let mut page = col().w_full();
    let pick = s.fun_builds.get(s.roulette_pick);
    if let Some(pick) = pick {
        page = page
            .child(c.splash(&pick.champion_key, c.h.max(640.0), if spinning { 0.0 } else { 0.34 }))
            .child(c.wash([0.5, 0.35], if spinning { 0.04 } else { 0.16 }));
    }
    let body = match pick {
        Some(pick) => col().w_full().items_center().gap(22.0).child(reel(c, spinning)).child(result(c, pick, spinning)),
        None if c.list_loading() => {
            empty_state("Finding off-meta picks", "Checking which rare champions are winning on this patch.", None, p)
        }
        None => match c.list_error() {
            Some(error) => empty_state("Couldn't load picks", error, Some(c.retry_list()), p),
            None => empty_state("No off-meta picks here", "Try another role or more ranks.", None, p),
        },
    };
    page.child(c.page(col().pt(TITLEBAR_H + 16.0).pb(36.0).gap(24.0).child(header).child(body)))
}

fn reel(c: &Ctx, spinning: bool) -> El {
    let s = c.s;
    let h = (c.h - 320.0).clamp(290.0, 620.0);
    let w = h * 0.56;
    let step = w + 18.0;
    let n = s.fun_builds.len() as i32;
    let mid = c.content_w() / 2.0;
    let cards = s.fun_builds.iter().enumerate().map(|(i, b)| {
        // Signed shortest distance round the loop.
        let raw = (i as i32 - s.roulette_pick as i32).rem_euclid(n);
        let d = if raw > n / 2 { raw - n } else { raw };
        let depth = d.unsigned_abs() as f32;
        let hidden = d.abs() > VISIBLE;
        let centre = d == 0;
        let mut card = c
            .loading_art(&b.champion_key, &b.champion, w, h, 20.0)
            .key(format!("reel-{}-{}", b.champion_key, b.role.label()))
            .absolute(mid - w / 2.0, 0.0)
            .offset(d as f32 * step * (1.0 - 0.035 * depth), 0.0)
            .scale(1.0 - 0.09 * depth.min(4.0))
            .opacity(if hidden { 0.0 } else { 1.0 - 0.24 * depth })
            .offset_motion(motion::GLIDE)
            .scale_motion(motion::GLIDE);
        if centre && !spinning {
            card = card.shadow(18.0, 60.0, Color::srgba(0x000000B0));
        }
        if hidden || centre || spinning {
            return card.inert();
        }
        pressable(card, &c.p, move |s: &mut State| s.roulette_pick = i)
            .press_scale(1.0)
            .hover_brightness(1.12)
    });
    el().key("reel").w_full().h(h).children(cards)
}

fn result(c: &Ctx, pick: &FunBuildEntry, spinning: bool) -> El {
    let p = &c.p;
    let (name, key, role) = (pick.champion.clone(), pick.champion_key.clone(), pick.role);
    let facts = row()
        .items_center()
        .gap(10.0)
        .child(role_icon_el(role, 15.0, p.muted))
        .child(text(role.label()).font(ty::BODY_STRONG).color(p.text))
        .child(text(format!("{:.1}% win rate", pick.winrate)).font(ty::BODY).color(p.muted))
        .child(text(format!("{:.1}% pick rate", pick.pick_rate)).font(ty::BODY).color(p.muted))
        .child(text(format!("{} games", games(pick.games))).font(ty::BODY).color(p.muted));
    let build = row()
        .items_center()
        .gap(8.0)
        .child(c.rune(&pick.keystone_icon, &pick.keystone, 36.0).help(&pick.keystone))
        .child(c.item(pick.first_item_id, &pick.first_item, 34.0).help(&pick.first_item))
        .child(c.item(pick.second_item_id, &pick.second_item, 34.0).help(&pick.second_item));
    // While the reel is moving the text would only flicker, so it waits, dimmed.
    row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(20.0)
        .child(
            col()
                .gap(5.0)
                .opacity(if spinning { 0.25 } else { 1.0 })
                .child(text(&pick.champion).font(ty::TITLE).color(p.text))
                .child(facts),
        )
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(el().pr(10.0).opacity(if spinning { 0.25 } else { 1.0 }).child(build))
                .child(
                    button("open-pick", None, "See full build", p, move |s: &mut State| {
                        open_build_for(s, &name, &key, role);
                    })
                    .disabled(spinning),
                )
                .child(
                    primary_button("spin", Some(&icons::SHUFFLE), "Spin", p, start_spin)
                        .w(112.0)
                        .disabled(spinning),
                ),
        )
}
