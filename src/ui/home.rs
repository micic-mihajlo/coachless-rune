//! Home: search, recent champions, and what is working on the current patch.

use rune::{Color, El, col, el, row, text};

use super::chrome::TITLEBAR_H;
use super::parts::Ctx;
use super::theme::{button, empty_state, heading, panel, pressable, ty};
use super::{Load, PickerMode, State, Tab, open_build_for, open_picker, open_tab, refresh, request_meta};
use crate::assets::{icons, role_icon_el, ui_icon_el};
use crate::coachless::{Role, TierEntry};

/// Lane picks are for everyone, so they need more than a handful of specialists.
const MIN_LANE_PICK_RATE: f64 = 2.0;
const RARE_PICK_RATE: f64 = 2.5;
const MIN_RARE_GAMES: i64 = 10_000;
const LIST_ROWS: usize = 5;

pub fn view(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let body = col()
        .w_full()
        .pt(TITLEBAR_H + if c.h < 760.0 { 34.0 } else { 52.0 })
        .pb(48.0)
        .gap(34.0)
        .child(search(c).key("home-search-block"));
    let error = s.list_error.as_ref().or(s.build_error.as_ref().filter(|_| s.dd.is_none()));
    let content = if let Some(error) = error {
        let retry = button("retry", Some(&icons::REFRESH), "Try again", p, |s: &mut State| {
            if s.dd.is_some() { refresh(s) } else { request_meta(s) }
        });
        empty_state("Couldn't load this patch", error, Some(retry), p)
    } else if s.tier_list.is_empty() {
        empty_state("Loading this patch", "Fetching win rates for every champion and role.", None, p)
    } else {
        patch(c)
    };
    c.page(body.child(content))
}

fn search(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let field = pressable(
        row()
            .key("home-search")
            .w_full()
            .max_w(560.0)
            .h(56.0)
            .px(18.0)
            .gap(12.0)
            .items_center()
            .radius(16.0)
            .continuous_corners()
            .fill(p.panel)
            .border_gradient(1.0, Color::srgba(0xFFFFFF24), Color::srgba(0xFFFFFF0C)),
        p,
        |s: &mut State| open_picker(s, PickerMode::Champion),
    )
    .press_scale(0.985)
    .label("Find a champion")
    .child(ui_icon_el(&icons::SEARCH, 18.0, p.muted))
    .child(text("Find a champion").font(ty::HEADING).color(p.muted).grow(1.0))
    .child(text("/").font(ty::HEADING).color(p.faint));

    let mut out = col()
        .w_full()
        .items_center()
        .gap(20.0)
        .child(text("Who are you playing?").font(ty::TITLE).color(p.text))
        .child(field);
    if !s.recent.is_empty() {
        out = out.child(row().gap(4.0).children(s.recent.iter().map(|r| {
            let (name, key, role) = (r.name.clone(), r.key.clone(), r.role());
            pressable(
                col()
                    .key(format!("recent-{}", r.key))
                    .w(76.0)
                    .py(8.0)
                    .gap(7.0)
                    .items_center()
                    .radius(14.0),
                p,
                move |s: &mut State| open_build_for(s, &name, &key, role),
            )
            .label(format!("{}, {}", r.name, role.label()))
            .child(c.portrait(&r.key, &r.name, 44.0))
            .child(text(&r.name).font(ty::SMALL).color(p.muted).truncate())
        })));
    }
    out
}

fn patch(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let label = s.dd.as_ref().map(|d| d.patch_label(s.scope)).unwrap_or_default();
    let lanes = lane_picks(&s.tier_list);
    let cards = el()
        .w_full()
        .equal_columns(lanes.len().max(1))
        .gap(14.0)
        .children(lanes.into_iter().map(|e| lane_card(c, e)));
    let rare = list(
        c,
        "Winning, but rarely picked",
        ("Spin the roulette", Tab::Roulette),
        rare_picks(&s.tier_list),
        |e| format!("{:.1}%", e.winrate),
    );
    let banned = list(
        c,
        "Banned the most",
        ("See the tier list", Tab::TierList),
        most_banned(&s.tier_list),
        |e| format!("{:.1}%", e.ban_rate),
    );
    col()
        .key("patch")
        .w_full()
        .gap(16.0)
        .opacity(if s.list_load == Load::Loading { 0.5 } else { 1.0 })
        .child(
            row()
                .w_full()
                .items_baseline()
                .justify_between()
                .child(heading("Strongest in each lane", p))
                .child(text(format!("{}, patch {label}", s.rank.label())).font(ty::LABEL).color(p.muted)),
        )
        .child(cards)
        .child(el().w_full().equal_columns(2).gap(14.0).items_start().child(rare).child(banned))
}

fn open(e: &TierEntry) -> impl Fn(&mut State) + 'static {
    let (name, key, role) = (e.champion.clone(), e.champion_key.clone(), e.role);
    move |s| open_build_for(s, &name, &key, role)
}

fn lane_card(c: &Ctx, e: &TierEntry) -> El {
    let p = &c.p;
    let w = (c.content_w() - 14.0 * 4.0) / 5.0;
    let h = (w * 1.3).min(if c.h < 760.0 { 220.0 } else { 280.0 });
    let label = col()
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .px(14.0)
        .pt(48.0)
        .pb(13.0)
        .gap(3.0)
        .gradient(p.bg.alpha(0.0), p.bg.alpha(0.93))
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(role_icon_el(e.role, 13.0, p.muted))
                .child(text(e.role.label()).font(ty::LABEL).color(p.muted)),
        )
        .child(
            row()
                .w_full()
                .items_baseline()
                .justify_between()
                .gap(8.0)
                .child(text(&e.champion).font(ty::HEADING).color(p.text).truncate().shrink())
                .child(text(format!("{:.1}%", e.winrate)).font(ty::NUM).color(p.text)),
        );
    let art = c
        .loading_art(&e.champion_key, "", w, h, 18.0)
        .key(format!("lane-{}", e.role.label()))
        .child(label);
    pressable(art, p, open(e))
        .press_scale(0.985)
        .hover_brightness(1.1)
        .label(format!("{} {}, {:.1}% win rate", e.champion, e.role.label(), e.winrate))
}

fn list(
    c: &Ctx,
    title: &str,
    (more, tab): (&str, Tab),
    entries: Vec<&TierEntry>,
    value: fn(&TierEntry) -> String,
) -> El {
    let p = &c.p;
    panel(p)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(heading(title, p))
                .child(
                    pressable(
                        row().key(format!("more-{}", tab.label())).h(28.0).px(9.0).items_center().radius(8.0),
                        p,
                        move |s: &mut State| open_tab(s, tab),
                    )
                    .child(text(more).font(ty::LABEL_STRONG).color(p.muted)),
                ),
        )
        .child(col().w_full().children(entries.into_iter().map(|e| {
            pressable(
                row()
                    .key(format!("{}-{}-{}", tab.label(), e.champion_key, e.role.label()))
                    .w_full()
                    .h(46.0)
                    .px(8.0)
                    .gap(12.0)
                    .items_center()
                    .radius(11.0),
                p,
                open(e),
            )
            .press_scale(1.0)
            .child(c.portrait(&e.champion_key, &e.champion, 32.0))
            .child(text(&e.champion).font(ty::BODY_STRONG).color(p.text).truncate().shrink())
            .child(role_icon_el(e.role, 13.0, p.faint).help(e.role.label()))
            .child(el().grow(1.0))
            .child(text(value(e)).font(ty::NUM).color(p.text))
        })))
}

// The tier list arrives sorted by win rate, so the first match in each case is the best one.

fn lane_picks(list: &[TierEntry]) -> Vec<&TierEntry> {
    Role::ALL_PLAYABLE
        .iter()
        .filter_map(|&role| list.iter().find(|e| e.role == role && e.pick_rate >= MIN_LANE_PICK_RATE))
        .collect()
}

fn rare_picks(list: &[TierEntry]) -> Vec<&TierEntry> {
    list.iter()
        .filter(|e| e.pick_rate <= RARE_PICK_RATE && e.games >= MIN_RARE_GAMES && e.winrate > 50.0)
        .take(LIST_ROWS)
        .collect()
}

/// One row per champion, in the role they are played most.
fn most_banned(list: &[TierEntry]) -> Vec<&TierEntry> {
    let mut by_games: Vec<&TierEntry> = list.iter().collect();
    by_games.sort_by_key(|e| std::cmp::Reverse(e.games));
    let mut out: Vec<&TierEntry> = Vec::new();
    for e in by_games {
        if out.iter().all(|o| o.champion_key != e.champion_key) {
            out.push(e);
        }
    }
    out.sort_by(|a, b| b.ban_rate.total_cmp(&a.ban_rate));
    out.truncate(LIST_ROWS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes;

    #[test]
    fn home_lists_follow_their_own_rules() {
        let mut s = State::default();
        scenes::tier_list(&mut s);
        let lanes = lane_picks(&s.tier_list);
        assert_eq!(lanes.iter().map(|e| e.role).collect::<Vec<_>>(), Role::ALL_PLAYABLE);
        for pick in lanes {
            assert!(s.tier_list.iter().all(|e| e.role != pick.role
                || e.pick_rate < MIN_LANE_PICK_RATE
                || e.winrate <= pick.winrate));
        }
        let banned = most_banned(&s.tier_list);
        assert_eq!(banned.len(), LIST_ROWS);
        assert!(banned.is_sorted_by(|a, b| a.ban_rate >= b.ban_rate));
        for (i, e) in banned.iter().enumerate() {
            assert!(banned[i + 1..].iter().all(|o| o.champion_key != e.champion_key));
        }
    }
}
