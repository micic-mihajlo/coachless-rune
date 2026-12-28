//! The window's own titlebar with navigation and global filters, the menus that open from it, and
//! toasts.

use rune::{Align, Color, Cursor, El, Side, Transition, Vec2, col, el, row, text};
use rune::tok::motion;

use super::account::avatar;
use super::parts::Ctx;
use super::theme::{button, pressable, segment, segments, selection_pill, ty};
use super::{Menu, PickerMode, State, Tab, Toast, change_filters, open_account, open_picker, open_tab};
use crate::assets::{icons, ui_icon_el};
use crate::coachless::RankBracket;

pub const TITLEBAR_H: f32 = 52.0;
/// Patches listed in the menu. Older ones describe a different game.
const PATCHES_SHOWN: usize = 8;

pub fn titlebar(c: &Ctx, trailing: f32) -> El {
    let (s, p) = (c.s, &c.p);
    let nav = row().gap(2.0).children(Tab::ALL.map(|tab| {
        let active = s.tab == tab;
        let mut item = el()
            .key(format!("nav-{}", tab.label()))
            .h(32.0)
            .px(12.0)
            .radius(9.0)
            .center();
        if active {
            item = item.child(selection_pill("nav", 9.0, Color::srgba(0xFFFFFF1A)));
        }
        let live = tab == Tab::ChampSelect && s.lcu.in_champ_select;
        pressable(item, p, move |s: &mut State| open_tab(s, tab)).checked(active).child(
            row()
                .items_center()
                .gap(7.0)
                .child(
                    text(tab.label())
                        .font(ty::LABEL_STRONG)
                        .color(if active { p.text } else { p.muted }),
                )
                .children(live.then(|| el().size(6.0, 6.0).radius(3.0).fill(p.good))),
        )
    }));

    let mut search = row()
        .key("search")
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .radius(9.0)
        .fill(Color::srgba(0xFFFFFF0F))
        .child(ui_icon_el(&icons::SEARCH, 14.0, p.muted));
    if !c.compact() {
        search = search
            .w(210.0)
            .child(text("Find a champion").font(ty::LABEL).color(p.muted).grow(1.0))
            .child(text("/").font(ty::LABEL).color(p.faint));
    }
    let search = pressable(search, p, |s: &mut State| open_picker(s, PickerMode::Champion))
        .label("Find a champion");

    let filter = |key: &str, label: String, menu: Menu| {
        pressable(
            row().key(key).h(32.0).px(10.0).gap(5.0).items_center().radius(9.0),
            p,
            move |s: &mut State| s.menu = Some(menu),
        )
        .expanded(s.menu == Some(menu))
        .child(text(label).font(ty::LABEL_STRONG).color(p.text))
        .child(ui_icon_el(&icons::CHEVRON_DOWN, 12.0, p.faint))
    };
    let patch = s
        .dd
        .as_ref()
        .map_or_else(|| "Patch".into(), |d| d.patch_label(s.scope));
    let account = match s.account.email() {
        Some(email) => pressable(el().key("open-account").size(32.0, 32.0).radius(16.0).center(), p, open_account)
            .label("Your Coachless account")
            .help(email)
            .child(avatar(email, 26.0, p)),
        None => pressable(row().key("open-account").h(32.0).px(10.0).items_center().radius(9.0), p, open_account)
            .child(text("Sign in").font(ty::LABEL_STRONG).color(p.text)),
    };

    row()
        .key("titlebar")
        .pin(Some(0.0), Some(0.0), Some(0.0), None)
        .h(TITLEBAR_H)
        .pl(18.0)
        .pr(trailing.max(12.0))
        .gap(if c.compact() { 12.0 } else { 20.0 })
        .items_center()
        // Splash art shows through more strongly than table rows scrolling underneath.
        .fill(p.bg.alpha(if matches!(s.tab, Tab::Home | Tab::TierList) { 0.7 } else { 0.55 }))
        .backdrop_blur(24.0)
        .window_drag()
        .child(
            row()
                .items_center()
                .gap(9.0)
                .child(
                    el().size(20.0, 20.0)
                        .child(ui_icon_el(&icons::MARK, 20.0, p.text))
                        .child(ui_icon_el(&icons::MARK_FACET, 20.0, p.tint).absolute(0.0, 0.0)),
                )
                .children((!c.compact()).then(|| text("Coachless").font(ty::HEADING).color(p.text))),
        )
        .child(nav)
        .child(el().grow(1.0))
        .child(
            row()
                .items_center()
                .gap(4.0)
                // Home has its own, larger search.
                .children((s.tab != Tab::Home).then_some(search))
                .child(filter("patch-menu", patch, Menu::Patch))
                .child(filter("rank-menu", s.rank.label().into(), Menu::Rank))
                .child(account),
        )
}

pub fn menu(c: &Ctx, which: Menu) -> El {
    let (anchor, w, body) = match which {
        Menu::Patch => ("patch-menu", 268.0, patch_menu(c)),
        Menu::Rank => ("rank-menu", 180.0, rank_menu(c)),
    };
    body.key("menu")
        .role("menu")
        .w(w)
        .padding(6.0)
        .gap(1.0)
        .radius(14.0)
        .continuous_corners()
        .fill(Color::srgba(0x1D1F22F2))
        .backdrop_blur(30.0)
        .border_gradient(1.0, Color::srgba(0xFFFFFF24), Color::srgba(0xFFFFFF0C))
        .shadow(12.0, 40.0, Color::srgba(0x000000A0))
        .anchored(anchor, Side::Bottom, Align::End, 8.0)
        .focus_return(anchor)
        // Grows out of the button that opened it.
        .transition(Transition::scale_anchor(0.96, Vec2 { x: 1.0, y: 0.0 }).springs(motion::pair::SNAP))
        .modal(true, |s: &mut State| s.menu = None)
}

fn menu_row(c: &Ctx, key: String, label: &str, detail: Option<String>, on: bool, press: impl Fn(&mut State) + 'static) -> El {
    let p = &c.p;
    pressable(
        row().key(key).w_full().h(34.0).px(10.0).gap(10.0).items_center().radius(9.0),
        p,
        press,
    )
    .press_scale(1.0)
    .role("menuitem")
    .child(
        text(label)
            .font(if on { ty::LABEL_STRONG } else { ty::LABEL })
            .color(if on { p.text } else { p.muted })
            .grow(1.0),
    )
    .children(detail.map(|d| text(d).font(ty::NUM_SMALL).color(p.faint)))
    .child(ui_icon_el(&icons::CHECK, 14.0, if on { p.text } else { Color::TRANSPARENT }))
}

fn rank_menu(c: &Ctx) -> El {
    col().children(RankBracket::ALL_OPTS.map(|rank| {
        menu_row(c, format!("rank-{}", rank.label()), rank.label(), None, c.s.rank == rank, move |s| {
            s.menu = None;
            change_filters(s, |s| s.rank = rank);
        })
    }))
}

fn patch_menu(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let Some(dd) = &s.dd else {
        return col().child(el().padding(10.0).child(text("Patches are still loading.").font(ty::LABEL).color(p.muted)));
    };
    let pro = s.account.has_pro();
    let combine = segments([0, 1, 2].map(|extra| {
        let label = ["1 patch", "2", "3"][extra as usize];
        segment("combine", &format!("combine-{extra}"), None, Some(label), s.scope.extra == extra, p, move |s: &mut State| {
            if extra > 0 && !s.account.has_pro() {
                open_account(s);
            } else {
                change_filters(s, |s| s.scope.extra = extra);
            }
        })
        .grow(1.0)
    }))
    .w_full();
    col()
        .children(dd.patches.iter().take(PATCHES_SHOWN).enumerate().map(|(index, patch)| {
            let matches = format!("{:.1}M games", patch.matches as f64 / 1e6);
            menu_row(c, format!("patch-{index}"), &patch.label, Some(matches), s.scope.index == index, move |s| {
                s.menu = None;
                change_filters(s, |s| s.scope.index = index);
            })
        }))
        .child(el().w_full().h(1.0).my(6.0).fill(p.line))
        .child(
            col()
                .w_full()
                .px(4.0)
                .pb(4.0)
                .gap(8.0)
                .child(
                    row()
                        .w_full()
                        .px(6.0)
                        .items_center()
                        .justify_between()
                        .child(text("Combine patches").font(ty::LABEL).color(p.muted))
                        .children((!pro).then(|| text("Pro").font(ty::LABEL_STRONG).color(p.tint))),
                )
                .child(combine),
        )
}

pub fn toast(c: &Ctx, toast: &Toast) -> El {
    let p = &c.p;
    let (icon, color) = if toast.good { (&icons::CHECK, p.good) } else { (&icons::ALERT, p.bad) };
    let card = row()
        .key("toast")
        .role("status")
        .max_w(520.0)
        .px(16.0)
        .py(12.0)
        .gap(10.0)
        .items_center()
        .radius(14.0)
        .continuous_corners()
        .fill(Color::srgba(0x26282CF5))
        .border_gradient(1.0, Color::srgba(0xFFFFFF26), Color::srgba(0xFFFFFF0C))
        .shadow(10.0, 36.0, Color::srgba(0x00000090))
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State| s.toast = None)
        .child(ui_icon_el(icon, 16.0, color))
        .child(text(&toast.message).font(ty::BODY).color(p.text).wrap().shrink());
    // Leaves through the same edge it came from.
    row()
        .key("toast-layer")
        .pin(Some(0.0), None, Some(0.0), Some(24.0))
        .justify_center()
        .transition(Transition::offset(0.0, 24.0).combined(Transition::opacity()))
        .child(card)
}

/// Opens the account dialog from a locked feature.
pub fn unlock_button(c: &Ctx, key: &str) -> El {
    let label = if c.s.account.email().is_some() { "View account" } else { "Sign in" };
    button(key, Some(&icons::KEY), label, &c.p, open_account)
}
