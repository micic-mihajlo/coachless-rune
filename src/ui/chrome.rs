//! What stays put around every page: the sidebar, the strip that moves the window, the filters, and
//! toasts.

use std::f32::consts::PI;

use rune::tok::motion;
use rune::{Color, Cursor, El, HelpKey, Icon, ScrollSpec, Side, Transition, Tx, col, el, row, text};

use super::account::{avatar, visit};
use super::explore::{self, Topic};
use super::parts::Ctx;
use super::picker::dialog;
use super::theme::{
    CONTROL_H, accent_button, badge, button, heading, icon_button, pressable, segment, segments, selection_pill, ty,
};
use super::{PickerMode, State, Tab, Toast, close_filters, open_account, open_filters, open_picker, open_tab, proplay};
use crate::assets::{icons, ui_icon_el};
use crate::coachless::{PatchScope, RankBracket, RankTier};

/// The strip along the top that moves the window. On Windows it also holds the window's buttons.
pub const TITLEBAR_H: f32 = 40.0;
/// Patches in the filters. Older ones describe a different game.
const PATCHES_SHOWN: usize = 8;

const SIDEBAR_W: f32 = 268.0;
const RAIL_W: f32 = 90.0;
const INSET: f32 = 12.0;
/// The narrowest window with room for the sidebar's labels.
const LABELS_FROM: f32 = 1240.0;
/// The shortest windows with room for every link at its full height, and at a tighter one.
const TALL: f32 = 800.0;
const SHORT: f32 = 720.0;

/// Whether the sidebar is down to its icons, because the player folded it or the window is narrow.
fn rail(s: &State, window_w: f32) -> bool {
    s.folded || window_w < LABELS_FROM
}

/// What the sidebar takes of the window's width.
pub fn sidebar_w(s: &State, window_w: f32) -> f32 {
    if rail(s, window_w) { RAIL_W } else { SIDEBAR_W }
}

/// Somewhere the sidebar goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    Home,
    ChampSelect,
    Champions,
    Builds,
    Items,
    Runes,
    Abilities,
    Spells,
    Review,
    Saved,
    Worlds,
    Challenge,
}

impl Place {
    /// Top to bottom, starting with the logo. Ctrl with a number opens the first nine.
    pub const ALL: [Place; 12] = [
        Place::Home,
        Place::ChampSelect,
        Place::Champions,
        Place::Builds,
        Place::Items,
        Place::Runes,
        Place::Abilities,
        Place::Spells,
        Place::Review,
        Place::Saved,
        Place::Worlds,
        Place::Challenge,
    ];

    const GROUPS: [&[Place]; 4] = [
        &[Place::ChampSelect],
        &[Place::Champions, Place::Builds, Place::Items, Place::Runes, Place::Abilities, Place::Spells],
        &[Place::Review, Place::Saved],
        &[Place::Worlds, Place::Challenge],
    ];

    fn label(self) -> &'static str {
        match self {
            Place::Home => "Home",
            Place::ChampSelect => "Champ select",
            Place::Champions => "Champions",
            Place::Builds => "Builds",
            Place::Items => "Items",
            Place::Runes => "Runes",
            Place::Abilities => "Abilities",
            Place::Spells => "Spells",
            Place::Review => "Review",
            Place::Saved => "My builds",
            Place::Worlds => "Worlds",
            Place::Challenge => "100 Game Challenge",
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Place::Home => &icons::MARK,
            Place::ChampSelect => &icons::USERS,
            Place::Champions => &icons::SWORDS,
            Place::Builds => &icons::BUILDS,
            Place::Items => &icons::ITEMS,
            Place::Runes => &icons::RUNES,
            Place::Abilities => &icons::ABILITIES,
            Place::Spells => &icons::SPELLS,
            Place::Review => &icons::CHART,
            Place::Saved => &icons::BOOKMARK,
            Place::Worlds => &icons::GLOBE,
            Place::Challenge => &icons::TROPHY,
        }
    }

    /// The place the open page belongs to.
    pub fn current(s: &State) -> Place {
        match s.tab {
            Tab::Home => Place::Home,
            Tab::Builds => Place::Builds,
            Tab::TierList | Tab::Roulette => Place::Champions,
            Tab::ChampSelect => Place::ChampSelect,
            Tab::Stats => match explore::topic(s) {
                Topic::Items => Place::Items,
                Topic::Runes => Place::Runes,
                Topic::Spells => Place::Spells,
                Topic::Abilities => Place::Abilities,
            },
            Tab::Review => Place::Review,
            Tab::ProPlay if proplay::on_ladder(s) => Place::Challenge,
            Tab::ProPlay => Place::Worlds,
            Tab::Saved => Place::Saved,
        }
    }

    pub fn open(self, s: &mut State, tx: &mut Tx) {
        match self {
            Place::Home => open_tab(s, Tab::Home),
            Place::ChampSelect => open_tab(s, Tab::ChampSelect),
            Place::Champions => open_tab(s, Tab::TierList),
            Place::Builds => open_tab(s, Tab::Builds),
            Place::Items => explore::show(s, Topic::Items),
            Place::Runes => explore::show(s, Topic::Runes),
            Place::Abilities => explore::show(s, Topic::Abilities),
            Place::Spells => explore::show(s, Topic::Spells),
            Place::Review => open_tab(s, Tab::Review),
            Place::Saved => open_tab(s, Tab::Saved),
            Place::Worlds => proplay::show(s, false, tx),
            Place::Challenge => proplay::show(s, true, tx),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Sidebar
// ---------------------------------------------------------------------------------------------

/// `leading` is what macOS's window buttons take of the top left corner, where the logo would be.
pub fn sidebar(c: &Ctx, window_w: f32, leading: f32) -> El {
    let (s, p) = (c.s, &c.p);
    let rail = rail(s, window_w);
    let side_pad = if rail { 8.0 } else { 12.0 };

    let logo = pressable(row().key("nav-Home").h(46.0).px(6.0).gap(8.0).items_center().radius(12.0), p, |s: &mut State, tx: &mut Tx| {
        Place::Home.open(s, tx);
    })
    .label("Coachless. Home")
    .help("Home")
    .help_keys(shortcut(1))
    .help_side(if rail { Side::Right } else { Side::Bottom })
    .hover(Color::TRANSPARENT)
    .hover_brightness(0.85)
    .child(ui_icon_el(&icons::MARK, 32.0, p.text))
    .children((!rail).then(|| text("Coachless").font(ty::WORDMARK).color(p.text)));
    // There is only something to unfold into while the window has room for it.
    let fold = (window_w >= LABELS_FROM).then(|| {
        let label = if rail { "Expand the sidebar" } else { "Collapse the sidebar" };
        icon_button("fold", &icons::SIDEBAR, label, p, |s: &mut State| s.folded = !s.folded)
            .rotate(if rail { PI } else { 0.0 })
    });
    let head = if rail { col().gap(2.0) } else { row().justify_between() }
        .w_full()
        .items_center()
        .window_drag()
        .child(logo)
        .children(fold);

    let mut search = row().key("search").h(42.0).shrink_by(0.0).gap(10.0).items_center().radius(12.0).fill(p.raised);
    search = if rail { search.w(44.0).justify_center() } else { search.w_full().px(14.0) };
    let search = pressable(search, p, |s: &mut State| open_picker(s, PickerMode::Champion))
        .label("Find a champion")
        .help("Find a champion")
        .help_keys(["/"])
        .help_side(Side::Right)
        .child(ui_icon_el(&icons::SEARCH, 18.0, p.muted))
        .children((!rail).then(|| text("Search").font(ty::BODY).color(p.muted).grow(1.0)))
        .children((!rail).then(|| text("/").font(ty::BODY).color(p.faint)));

    let groups = Place::GROUPS.iter().enumerate().map(|(i, places)| {
        let mut group = col().w_full().gap(1.0).items_center();
        if i > 0 {
            group = group.pt(11.0).border_sides([1.0, 0.0, 0.0, 0.0], p.raised);
        }
        group.children(places.iter().map(|&place| nav_item(c, place, rail)))
    });
    let links = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(side_pad)
        .pt(if leading > 0.0 { 30.0 } else { 10.0 })
        .pb(12.0)
        .gap(11.0)
        .items_center()
        .scroll(ScrollSpec { stick_bottom: false })
        .child(head)
        .child(search)
        .children(groups);

    let account = match s.account.email() {
        Some(email) => pressable(foot_row(rail).key("open-account"), p, open_account)
            .label("Your Coachless account")
            .help(email)
            .child(avatar(email, 24.0, p))
            .children((!rail).then(|| text(email).font(ty::BODY).color(p.muted).truncate().shrink())),
        None => pressable(foot_row(rail).key("open-account"), p, open_account)
            .hover_group()
            .label("Sign in")
            .help_side(Side::Right)
            .child(ui_icon_el(&icons::PERSON, 20.0, p.muted).group_color(p.text))
            .children((!rail).then(|| text("Sign in").font(ty::BODY).color(p.muted).group_color(p.text))),
    };
    // Matchups, skill orders and combined patches come with it, so the way there is always in sight.
    let premium = (!s.account.has_pro()).then(|| {
        let press = |s: &mut State, tx: &mut Tx| visit(s, tx, "/premium");
        if rail {
            pressable(el().key("premium").size(44.0, 36.0).radius(12.0).center().fill(p.teal).border(1.0, p.good), p, press)
                .label("Get Premium")
                .help("Get Premium")
                .help_side(Side::Right)
                .child(ui_icon_el(&icons::MARK, 16.0, p.good))
        } else {
            accent_button("premium", Some(&icons::MARK), "Get Premium", p, press).w_full().h(36.0)
        }
    });
    let foot = col()
        .w_full()
        .shrink_by(0.0)
        .padding(if rail { 8.0 } else { 10.0 })
        .gap(6.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], p.raised)
        .children(premium)
        .child(account);

    el().key("sidebar")
        .role("navigation")
        .pin(Some(0.0), Some(0.0), None, Some(0.0))
        .w(sidebar_w(s, window_w))
        .pl(INSET)
        .py(INSET)
        .child(
            col()
                .w_full()
                .h_full()
                .radius(18.0)
                .clip_rounded(18.0)
                .fill(p.panel)
                .border(1.0, p.raised)
                .child(links)
                .child(foot),
        )
}

fn foot_row(rail: bool) -> El {
    let row = row().h(42.0).gap(12.0).items_center().radius(12.0);
    if rail { row.w(44.0).justify_center() } else { row.w_full().px(8.0) }
}

/// The keys that open the link at `place` in the sidebar, counting from one.
fn shortcut(place: usize) -> [HelpKey; 2] {
    let held = if cfg!(target_os = "macos") { HelpKey::cmd() } else { HelpKey::text("Ctrl") };
    [held, HelpKey::text(place.to_string())]
}

fn nav_item(c: &Ctx, place: Place, rail: bool) -> El {
    let (s, p) = (c.s, &c.p);
    let label = place.label();
    let active = Place::current(s) == place;
    let live = place == Place::ChampSelect && s.lcu.in_champ_select;
    let color = if active { p.text } else { p.faint };
    let mut item = row()
        .key(format!("nav-{label}"))
        .h(match c.h {
            h if h < SHORT => 29.0,
            h if h < TALL => 32.0,
            _ => 36.0,
        })
        .shrink_by(0.0)
        .gap(10.0)
        .items_center()
        .radius(8.0);
    item = if rail { item.w(44.0).justify_center() } else { item.w_full().px(10.0) };
    if active {
        item = item.child(selection_pill("nav", 8.0, p));
    }
    let number = Place::ALL.iter().position(|&other| other == place).filter(|i| *i < 9);
    let item = pressable(item, p, move |s: &mut State, tx: &mut Tx| place.open(s, tx))
        .hover_group()
        .press_scale(0.985)
        .checked(active)
        .label(if live { "Champ select, in progress" } else { label })
        .help(label)
        .help_side(Side::Right)
        .child(ui_icon_el(place.icon(), 18.0, if live { p.good } else { color }).group_color(p.text));
    let item = match number {
        Some(i) => item.help_keys(shortcut(i + 1)),
        None => item,
    };
    if rail {
        return item;
    }
    item.child(text(label).font(ty::NAV).color(color).group_color(p.text).truncate().grow(1.0).shrink())
        .children(live.then(|| badge("Live", p)))
}

/// The strip above the page that moves the window.
pub fn strip(side: f32) -> El {
    el().key("titlebar").pin(Some(side), Some(0.0), Some(0.0), None).h(TITLEBAR_H).window_drag()
}

// ---------------------------------------------------------------------------------------------
// Filters
// ---------------------------------------------------------------------------------------------

/// Rank and patch, on every page they apply to. Opens the [`filters`].
pub fn filters_button(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let patch = s.dd.as_ref().map_or_else(|| "Patch".into(), |d| d.patch_label(s.scope));
    let rank = s.rank.label();
    let rule = || el().size(1.0, 18.0).shrink_by(0.0).fill(p.outline);
    let lowest = RankTier::ALL.into_iter().find(|&tier| s.rank.includes(tier));
    pressable(
        row()
            .key("filters")
            .h(CONTROL_H)
            .px(14.0)
            .gap(12.0)
            .items_center()
            .shrink_by(0.0)
            .radius(12.0)
            .fill(p.panel)
            .border(1.0, p.line),
        p,
        open_filters,
    )
    .label(format!("Filters: {rank}, patch {patch}"))
    .expanded(s.filters.is_some())
    .child(ui_icon_el(&icons::FILTERS, 16.0, p.text))
    .child(rule())
    .child(
        row()
            .gap(8.0)
            .items_center()
            .children(lowest.map(|tier| c.crest(tier, 18.0)))
            .child(text(rank).font(ty::LABEL_STRONG).color(p.text)),
    )
    .child(rule())
    .child(text(patch).font(ty::LABEL_STRONG).color(p.text))
}

/// Every choice waits for the dialog to close, so changing several asks Coachless once.
pub fn filters(c: &Ctx, rank: RankBracket, scope: PatchScope) -> El {
    let p = &c.p;
    let header = row()
        .w_full()
        .h(56.0)
        .shrink_by(0.0)
        .pl(24.0)
        .pr(12.0)
        .items_center()
        .justify_between()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.line)
        .child(heading("Filters", p))
        .child(icon_button("close-filters", &icons::CLOSE, "Close", p, close_filters));
    let ranks = RankTier::ALL.map(|tier| {
        let on = rank.includes(tier);
        pressable(
            row().key(format!("tier-{}", tier.label())).w_full().h(34.0).px(8.0).gap(12.0).items_center().radius(8.0),
            p,
            move |s: &mut State| {
                if let Some((rank, _)) = &mut s.filters {
                    *rank = rank.toggled(tier);
                }
            },
        )
        .press_scale(1.0)
        .role("checkbox")
        .checked(on)
        .child(checkbox(c, on))
        .child(c.crest(tier, 20.0))
        .child(text(tier.label()).font(ty::BODY).color(if on { p.text } else { p.muted }))
    });
    let body = col()
        .w_full()
        .px(24.0)
        .py(20.0)
        .gap(14.0)
        .child(heading("Patch", p))
        .child(patch_bars(c, scope))
        .child(combine(c, scope))
        .child(el().w_full().h(1.0).fill(p.line).my(4.0))
        .child(heading("Ranks", p))
        // Their padding hangs outside, so the boxes line up with the headings.
        .child(col().w_full().mx(-8.0).children(ranks));
    let footer = row()
        .w_full()
        .h(68.0)
        .shrink_by(0.0)
        .px(24.0)
        .items_center()
        .justify_end()
        .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
        .child(button("apply-filters", None, "Done", p, close_filters));
    dialog("filters-dialog", 400.0, p, close_filters, col().child(header).child(body).child(footer))
}

pub fn checkbox(c: &Ctx, on: bool) -> El {
    let p = &c.p;
    el().size(18.0, 18.0)
        .shrink_by(0.0)
        .radius(4.0)
        .center()
        .fill(if on { p.good } else { Color::TRANSPARENT })
        .border(1.5, if on { p.good } else { p.muted })
        .children(on.then(|| ui_icon_el(&icons::CHECK, 13.0, p.ink)))
}

/// Recent patches, oldest first, each as tall as the number of games it has.
fn patch_bars(c: &Ctx, scope: PatchScope) -> El {
    const H: f32 = 52.0;
    let p = &c.p;
    let Some(dd) = &c.s.dd else {
        return text("Patches are still loading.").font(ty::BODY).color(p.muted);
    };
    let recent: Vec<_> = dd.patches.iter().enumerate().take(PATCHES_SHOWN).collect();
    let most = recent.iter().map(|(_, patch)| patch.matches).max().unwrap_or(1).max(1) as f32;
    row().w_full().gap(4.0).children(recent.into_iter().rev().map(|(index, patch)| {
        let on = (scope.index..=scope.index + scope.extra as usize).contains(&index);
        pressable(
            col().key(format!("patch-{index}")).grow(1.0).min_w(0.0).gap(6.0).items_center().radius(4.0),
            p,
            move |s: &mut State| {
                if let Some((_, scope)) = &mut s.filters {
                    scope.index = index;
                }
            },
        )
        .hover_group()
        .hover(Color::TRANSPARENT)
        .press_scale(1.0)
        .role("radio")
        .checked(on)
        .label(format!("Patch {}, {:.1}M games", patch.label, patch.matches as f64 / 1e6))
        .help(format!("{:.1}M games", patch.matches as f64 / 1e6))
        .child(
            col().w_full().h(H).justify_end().child(
                el().w_full()
                    .h((H * patch.matches as f32 / most).max(3.0))
                    .corners([3.0, 3.0, 0.0, 0.0])
                    .fill(if on { p.good } else { p.faint })
                    .group_opacity(if on { 1.0 } else { 0.7 }, 1.0),
            ),
        )
        .child(text(&patch.label).font(ty::NUM_TINY).color(if on { p.text } else { p.faint }))
    }))
}

fn combine(c: &Ctx, scope: PatchScope) -> El {
    let p = &c.p;
    let pro = c.s.account.has_pro();
    let choices = segments([0, 1, 2].map(|extra| {
        let label = ["1 patch", "Last 2", "Last 3"][extra as usize];
        segment("combine", &format!("combine-{extra}"), None, Some(label), scope.extra == extra, p, move |s: &mut State| {
            if extra > 0 && !s.account.has_pro() {
                s.filters = None;
                open_account(s);
            } else if let Some((_, scope)) = &mut s.filters {
                scope.extra = extra;
            }
        })
        .grow(1.0)
    }))
    .w_full();
    col().w_full().gap(8.0).child(choices).children((!pro).then(|| {
        text("Combining patches comes with Coachless Premium.").font(ty::SMALL).color(p.faint)
    }))
}

// ---------------------------------------------------------------------------------------------
// Toasts
// ---------------------------------------------------------------------------------------------

pub fn toast(c: &Ctx, toast: &Toast) -> El {
    let p = &c.p;
    let color = if toast.good { p.good } else { p.bad };
    let card = row()
        .key("toast")
        .role("status")
        .max_w(400.0)
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.panel)
        .border(1.0, p.outline)
        .shadow(12.0, 40.0, Color::srgba(0x000000A0))
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State| s.toast = None)
        .child(text(&toast.message).font(ty::BODY).color(p.text).wrap().shrink().pl(16.0).pr(14.0).py(14.0))
        // The bar down the edge says how it went before the words do.
        .child(el().w(6.0).shrink_by(0.0).self_stretch().fill(color));
    // Leaves through the same edge it came from.
    row()
        .key("toast-layer")
        .pin(None, Some(TITLEBAR_H + 12.0), Some(24.0), None)
        .transition(Transition::offset(24.0, 0.0).combined(Transition::opacity()).springs(motion::pair::SETTLE))
        .child(card)
}

/// Opens the account dialog from a locked feature.
pub fn unlock_button(c: &Ctx, key: &str) -> El {
    let label = if c.s.account.email().is_some() { "View account" } else { "Unlock with Premium" };
    accent_button(key, Some(&icons::MARK), label, &c.p, open_account)
}
