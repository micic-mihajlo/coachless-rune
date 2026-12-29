//! Roulette: a reel of off-meta picks. Cards stand on a loop around the centre; spinning moves the
//! loop, and the winner's colours light the page when it lands.

use rune::tok::motion;
use rune::{Color, El, col, el, row, text};

use super::chrome::filters_button;
use super::parts::{Ctx, PAGE_TOP, card_text, shade, standing};
use super::theme::{
    back_button, button, empty_state, games, games_color, games_signal, page_head, pressable, primary_button,
    rate_color, rate_signal, ty, winrate_color, winrate_signal,
};
use super::{RouletteAnim, State, Tab, open_build_for, open_tab, refresh, start_spin};
use crate::assets::{icons, role_icon_el};
use crate::coachless::{FunBuildEntry, Role};

/// Cards further than this from the centre are invisible, so they can loop round unseen.
const VISIBLE: i32 = 3;
/// Between one card and the next, as a share of a card's width.
const SPREAD: f32 = 0.68;
/// While the reel spins, what belongs to the winner.
const DIMMED: f32 = 0.25;

pub fn view(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let spinning = s.roulette_anim != RouletteAnim::Idle;
    let pick = s.fun_builds.get(s.roulette_pick);
    let title = col()
        .w_full()
        .gap(8.0)
        .child(back_button("back", "Champions", p, |s: &mut State| open_tab(s, Tab::TierList)))
        .child(page_head("Roulette", "Picks that win more than half their games and almost nobody plays.", p));
    let filters = row()
        .w_full()
        .gap(12.0)
        .items_center()
        .justify_between()
        .child(c.role_control("fun-role", &Role::ALL_WITH_ANY, s.fun_role, |s, r| {
            s.fun_role = r;
            refresh(s);
        }))
        .child(filters_button(c));
    let body = match pick {
        Some(pick) => col().w_full().gap(24.0).child(reel(c, spinning)).child(result(c, pick, spinning)),
        None if c.list_loading() => {
            c.loading("Finding off-meta picks", "Checking which rare champions are winning on this patch.")
        }
        None => match c.list_error() {
            Some(error) => empty_state("Couldn't load picks", error, Some(c.retry_list()), p),
            None => empty_state("No off-meta picks here", "Try another role or more ranks.", None, p),
        },
    };
    let glow = pick.map(|pick| c.glow(&pick.champion_key, c.h).opacity(if spinning { 0.0 } else { 1.0 }));
    let content = col().w_full().pt(PAGE_TOP).pb(32.0).gap(20.0).child(title).child(filters).child(body);
    el().w_full().children(glow).child(c.page(content))
}

/// How far from the centre cards can be seen when there are `n`. At least one place on each side
/// stays hidden for them to loop through, unless there are too few to spare it.
fn visible(n: i32) -> i32 {
    VISIBLE.min((n - 1) / 2 - 1).max(1)
}

fn reel(c: &Ctx, spinning: bool) -> El {
    let (s, p) = (c.s, &c.p);
    let h = (c.h - 384.0).clamp(290.0, 560.0);
    let w = h * 0.55;
    let n = s.fun_builds.len() as i32;
    let visible = visible(n);
    let mid = c.content_w() / 2.0;
    let mut cards: Vec<(i32, El)> = s
        .fun_builds
        .iter()
        .enumerate()
        .map(|(i, b)| {
            // Signed shortest distance round the loop.
            let raw = (i as i32 - s.roulette_pick as i32).rem_euclid(n);
            let d = if raw > n / 2 { raw - n } else { raw };
            let depth = d.abs();
            let (hidden, centre) = (depth > visible, d == 0);
            let edge = if centre && !spinning { p.good.alpha(0.55) } else { p.text.alpha(0.12) };
            let card = c
                .loading_art(&b.champion_key, &b.champion, w, h, 12.0)
                .key(format!("reel-{}-{}", b.champion_key, b.role.label()))
                .absolute(mid - w / 2.0, 0.0)
                .opacity(if hidden { 0.0 } else { 1.0 })
                .shadow(30.0, 60.0, Color::srgba(0x0000008C))
                .child(role_slot(b.role, p.muted))
                .child(caption(c, b))
                .child(shade(d as f32, motion::GLIDE.into()))
                .child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).radius(12.0).border(1.0, edge).inert());
            let card = standing(card, d as f32, w * SPREAD, motion::GLIDE.into());
            if hidden || centre || spinning {
                return (depth, card.inert());
            }
            let card = pressable(card, p, move |s: &mut State| s.roulette_pick = i).press_scale(1.0);
            (depth, card)
        })
        .collect();
    // The nearest card is drawn last, over the ones behind it.
    cards.sort_by_key(|(depth, _)| std::cmp::Reverse(*depth));
    el().key("reel").w_full().h(h).children(cards.into_iter().map(|(_, card)| card))
}

fn role_slot(role: Role, color: Color) -> El {
    row()
        .absolute(12.0, 12.0)
        .h(24.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(8.0)
        .fill(Color::srgba(0x0000008C))
        .child(role_icon_el(role, 13.0, color))
        .child(text(role.label()).font(ty::SMALL).color(color))
}

/// Who a card is, and the first item they build.
fn caption(c: &Ctx, b: &FunBuildEntry) -> El {
    let p = &c.p;
    let item = row()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .items_center()
        .child(c.item(b.first_item_id, &b.first_item, 26.0))
        .child(text(&b.first_item).font(ty::LABEL).color(p.muted).truncate().shrink());
    card_text(col().gap(8.0).child(text(&b.champion).font(ty::HEADING).color(p.text).truncate()).child(item))
}

/// A key number with its name above and its signal below.
fn figure(label: &str, value: String, color: Color, signal: El, c: &Ctx) -> El {
    col()
        .w(80.0)
        .shrink_by(0.0)
        .gap(5.0)
        .child(text(label).font(ty::SMALL).color(c.p.faint))
        .child(text(value).font(ty::FIGURE).color(color))
        .child(signal)
}

fn result(c: &Ctx, pick: &FunBuildEntry, spinning: bool) -> El {
    const STEP: f32 = 12.0;
    let p = &c.p;
    let (name, key, role) = (pick.champion.clone(), pick.champion_key.clone(), pick.role);
    let build = row()
        .h(32.0)
        .gap(8.0)
        .items_center()
        .child(role_icon_el(role, 16.0, p.muted))
        .child(text(role.label()).font(ty::BODY).color(p.muted))
        .child(el().size(1.0, 18.0).mx(6.0).fill(p.outline))
        .child(c.rune(&pick.keystone_icon, &pick.keystone, 32.0).help(&pick.keystone))
        .child(c.item(pick.first_item_id, &pick.first_item, 32.0).help(&pick.first_item))
        .child(c.item(pick.second_item_id, &pick.second_item, 32.0).help(&pick.second_item));
    let font = if c.compact() { ty::NAME_SMALL } else { ty::NAME };
    let identity = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(12.0)
        .child(
            text(pick.champion.to_uppercase())
                .font(font)
                .color(p.text)
                .truncate()
                .help_when_truncated(&pick.champion),
        )
        .child(build);
    let figures = row()
        .gap(if c.compact() { 16.0 } else { 28.0 })
        .shrink_by(0.0)
        .child(figure(
            "Win rate",
            format!("{:.1}%", pick.winrate),
            winrate_color(pick.winrate, p),
            winrate_signal(pick.winrate, STEP, p),
            c,
        ))
        .child(figure(
            "Pick rate",
            format!("{:.1}%", pick.pick_rate),
            rate_color(pick.pick_rate, p),
            rate_signal(pick.pick_rate, STEP, p),
            c,
        ))
        .child(figure("Games", games(pick.games), games_color(pick.games, p), games_signal(pick.games, STEP, p), c));
    // While the reel is moving the text would only flicker, so it waits, dimmed.
    let settled = if spinning { DIMMED } else { 1.0 };
    row()
        .w_full()
        .items_center()
        .gap(if c.compact() { 20.0 } else { 36.0 })
        .child(identity.opacity(settled))
        .child(figures.opacity(settled))
        .child(
            row()
                .gap(8.0)
                .shrink_by(0.0)
                .items_center()
                .opacity(if spinning { 0.45 } else { 1.0 })
                .child(
                    button("open-pick", None, "See full build", p, move |s: &mut State| {
                        open_build_for(s, &name, &key, role);
                    })
                    .disabled(spinning),
                )
                .child(
                    primary_button("spin", Some(&icons::SHUFFLE), "Spin", p, start_spin).w(112.0).disabled(spinning),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_loop_where_nobody_sees_them() {
        for n in 5..40_i32 {
            // Going round, a card jumps from one end of the loop to the other.
            let ends = [n / 2 - (n - 1), n / 2];
            assert!(ends.iter().any(|end| end.abs() > visible(n)), "{n} cards");
            assert!((1..=VISIBLE).contains(&visible(n)));
        }
    }
}
