//! Home: search, recent champions, the draft in progress, and what is working on this patch.

use std::f32::consts::FRAC_PI_2;

use rune::{Color, El, col, el, row, text};

use super::chrome::TITLEBAR_H;
use super::parts::Ctx;
use super::theme::{empty_state, heading, panel, pressable, quiet_button, ty};
use super::{PickerMode, State, Tab, TierSort, open_build_for, open_picker, open_tab};
use crate::assets::{icons, role_icon_el, ui_icon_el};
use crate::coachless::{Role, TierEntry};
use crate::lcu::DraftSlot;

/// Lane picks are for everyone, so they need more than a handful of specialists.
const MIN_LANE_PICK_RATE: f64 = 2.0;
const RARE_PICK_RATE: f64 = 2.5;
const MIN_RARE_GAMES: i64 = 10_000;
const LIST_ROWS: usize = 5;
const GAP: f32 = 14.0;
/// Content this wide has room for a third list.
const THREE_LISTS: f32 = 1400.0;

pub fn view(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let body = col()
        .w_full()
        .pt(TITLEBAR_H + if c.h < 760.0 { 30.0 } else { 48.0 })
        .pb(48.0)
        .gap(34.0)
        .children(s.lcu.in_champ_select.then(|| live_draft(c)))
        .child(search(c).key("home-search-block"));
    let content = if !s.tier_list.is_empty() {
        patch(c)
    } else if let Some(error) = c.list_error() {
        empty_state("Couldn't load this patch", error, Some(c.retry_list()), p)
    } else if c.list_loading() {
        empty_state("Loading this patch", "Fetching win rates for every champion and role.", None, p)
    } else {
        empty_state("Not enough games yet", "Try an older patch or more ranks.", None, p)
    };
    c.page(body.child(content))
}

/// The way back to a draft in progress.
fn live_draft(c: &Ctx) -> El {
    let (lcu, p) = (&c.s.lcu, &c.p);
    let role = lcu.local_role.map(|r| r.label().to_lowercase());
    let detail = match (&lcu.local_champion, role) {
        (Some(name), Some(role)) => format!("{name} {role}"),
        (Some(name), None) => name.clone(),
        (None, Some(role)) => format!("Picking for {role}"),
        (None, None) => "See what to pick and what the enemy is playing".into(),
    };
    let team = |slots: &[DraftSlot]| {
        row().gap(4.0).children(slots.iter().filter(|slot| slot.champion_id > 0).filter_map(|slot| {
            let key = slot.champion_key.as_deref()?;
            Some(c.portrait(key, &slot.champion_name, 30.0).help(&slot.champion_name))
        }))
    };
    let picked = |slots: &[DraftSlot]| slots.iter().any(|slot| slot.champion_id > 0);
    pressable(
        row()
            .key("live-draft")
            .w_full()
            .px(20.0)
            .py(14.0)
            .gap(14.0)
            .items_center()
            .radius(18.0)
            .continuous_corners()
            .fill(p.panel)
            .border_gradient(1.0, Color::srgba(0xFFFFFF24), Color::srgba(0xFFFFFF0C)),
        p,
        |s: &mut State| open_tab(s, Tab::ChampSelect),
    )
    .press_scale(0.99)
    .label(format!("Open champ select. {detail}"))
    .child(el().size(8.0, 8.0).shrink_by(0.0).radius(4.0).fill(p.good))
    .child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(3.0)
            .child(heading("You're in champ select", p))
            .child(text(&detail).font(ty::BODY).color(p.muted).truncate().help_when_truncated(&detail)),
    )
    .child(team(&lcu.allies))
    .children(
        (picked(&lcu.allies) && picked(&lcu.enemies)).then(|| text("vs").font(ty::LABEL).color(p.faint)),
    )
    .child(team(&lcu.enemies))
    .child(ui_icon_el(&icons::CHEVRON_DOWN, 16.0, p.muted).rotate(-FRAC_PI_2))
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
            .child(
                text(&r.name)
                    .font(ty::SMALL)
                    .color(p.muted)
                    .max_w(72.0)
                    .truncate()
                    .help_when_truncated(&r.name),
            )
        })));
    }
    out
}

fn patch(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let label = s.dd.as_ref().map(|d| d.patch_label(s.scope)).unwrap_or_default();
    let lanes = lane_picks(&s.tier_list);
    let winrate = |e: &TierEntry| format!("{:.1}%", e.winrate);
    let mut lists = vec![
        list(
            c,
            "rare",
            "Winning, but rarely picked",
            ("Spin the roulette", |s| open_tab(s, Tab::Roulette)),
            rare_picks(&s.tier_list),
            winrate,
        ),
        list(
            c,
            "banned",
            "Banned the most",
            ("See all bans", |s| open_sorted(s, TierSort::Ban)),
            most_banned(&s.tier_list),
            |e| format!("{:.1}%", e.ban_rate),
        ),
    ];
    if c.content_w() >= THREE_LISTS {
        lists.push(list(
            c,
            "picked",
            "Picked the most",
            ("See all picks", |s| open_sorted(s, TierSort::Pick)),
            most_picked(&s.tier_list),
            |e| format!("{:.1}%", e.pick_rate),
        ));
    }
    let mut out = col().key("patch").w_full().gap(GAP);
    if !lanes.is_empty() {
        out = out
            .child(
                row()
                    .w_full()
                    .items_baseline()
                    .justify_between()
                    .child(heading("Strongest in each lane", p))
                    .child(text(format!("{}, patch {label}", s.rank.label())).font(ty::LABEL).color(p.muted)),
            )
            .child(
                el().w_full()
                    .equal_columns(Role::ALL_PLAYABLE.len())
                    .gap(GAP)
                    .children(lanes.into_iter().map(|e| lane_card(c, e))),
            );
    }
    out.child(el().w_full().equal_columns(lists.len()).gap(GAP).children(lists))
}

/// Opens the tier list on the column the player was just reading.
fn open_sorted(s: &mut State, sort: TierSort) {
    s.tl_sort = sort;
    open_tab(s, Tab::TierList);
}

fn open(e: &TierEntry) -> impl Fn(&mut State) + 'static {
    let (name, key, role) = (e.champion.clone(), e.champion_key.clone(), e.role);
    move |s| open_build_for(s, &name, &key, role)
}

fn lane_card(c: &Ctx, e: &TierEntry) -> El {
    let p = &c.p;
    let columns = Role::ALL_PLAYABLE.len() as f32;
    let w = (c.content_w() - GAP * (columns - 1.0)) / columns;
    // Taller windows show more of the art: a wide, short crop would cut faces off.
    let h = (w * 1.3).min((c.h * 0.34).clamp(220.0, 390.0).max(w * 0.95));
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
                .child(
                    text(&e.champion)
                        .font(ty::HEADING)
                        .color(p.text)
                        .truncate()
                        .help_when_truncated(&e.champion),
                )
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
    id: &str,
    title: &str,
    (more, go): (&str, fn(&mut State)),
    entries: Vec<&TierEntry>,
    value: fn(&TierEntry) -> String,
) -> El {
    let p = &c.p;
    // The panel's padding plus a row's own lines the art and numbers up with the title.
    let out = panel(p).min_w(0.0).padding(12.0).gap(6.0).child(
        row()
            .w_full()
            .h(36.0)
            .pl(8.0)
            .gap(12.0)
            .items_center()
            .child(heading(title, p).grow(1.0).truncate().help_when_truncated(title))
            .child(quiet_button(&format!("more-{id}"), None, more, p, go)),
    );
    if entries.is_empty() {
        return out.child(
            el().px(8.0)
                .pb(8.0)
                .child(text("Too few games at these ranks to tell.").font(ty::BODY).color(p.muted)),
        );
    }
    out.child(col().w_full().children(entries.into_iter().map(|e| {
        pressable(
            row()
                .key(format!("{id}-{}-{}", e.champion_key, e.role.label()))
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
        .label(format!("{} {}, {}", e.champion, e.role.label(), value(e)))
        .child(c.portrait(&e.champion_key, &e.champion, 32.0))
        .child(
            text(&e.champion)
                .font(ty::BODY_STRONG)
                .color(p.text)
                .truncate()
                .help_when_truncated(&e.champion),
        )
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

fn most_picked(list: &[TierEntry]) -> Vec<&TierEntry> {
    let mut out: Vec<&TierEntry> = list.iter().collect();
    out.sort_by(|a, b| b.pick_rate.total_cmp(&a.pick_rate));
    out.truncate(LIST_ROWS);
    out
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
