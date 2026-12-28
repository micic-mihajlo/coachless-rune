//! Tier list: the three best picks up top, then every champion as a sortable table.

use std::cmp::Reverse;
use std::rc::Rc;

use rune::tok::motion;
use rune::{Align, Color, El, SurfaceFit, col, el, row, text, text_input};

use super::chrome::TITLEBAR_H;
use super::parts::Ctx;
use super::theme::{button, empty_state, games, palette, pressable, segment, segments, tier_mark, ty};
use super::{Load, State, TierSort, open_build_for, refresh, request_meta};
use crate::assets::{icons, ready_pixels, role_icon_el, ui_icon_el};
use crate::coachless::{Role, TierEntry, normalize_name};

const ROW_H: f32 = 50.0;
/// Win rates this far from 50% fill the bar.
const BAR_RANGE: f64 = 5.0;
const OFF_META_PICK_RATE: f64 = 2.5;
const COLUMNS: [(TierSort, &str, f32); 3] = [
    (TierSort::Pick, "Pick rate", 86.0),
    (TierSort::Ban, "Ban rate", 86.0),
    (TierSort::Games, "Games", 78.0),
];

pub fn view(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let rows: Rc<[usize]> = visible_rows(s).into();
    let search = row()
        .h(36.0)
        .w(200.0)
        .px(11.0)
        .gap(8.0)
        .items_center()
        .radius(11.0)
        .fill(Color::srgba(0xFFFFFF0D))
        .child(ui_icon_el(&icons::SEARCH, 14.0, p.faint))
        .child(
            text_input(&s.tl_search, ty::LABEL)
                .key("tier-search")
                .label("Filter champions")
                .placeholder("Filter", p.faint)
                .color(p.text)
                .grow(1.0)
                .shrink()
                .on_edit(|s: &mut State| &mut s.tl_search),
        );
    let popularity = segments([(false, "Everyone"), (true, "Off-meta")].map(|(off, label)| {
        segment("popularity", &format!("pop-{off}"), None, Some(label), s.off_meta_only == off, p, move |s: &mut State| {
            s.off_meta_only = off;
        })
    }));
    let header = row()
        .w_full()
        .flex_wrap()
        .items_end()
        .justify_between()
        .gap(16.0)
        .child(
            col()
                .gap(4.0)
                .child(text("Tier list").font(ty::TITLE).color(p.text))
                .child(
                    text(format!("{} picks with enough games to trust.", rows.len()))
                        .font(ty::BODY)
                        .color(p.muted),
                ),
        )
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(c.role_control("tier-role", &Role::ALL_WITH_ANY, s.tl_role, |s, r| {
                    s.tl_role = r;
                    refresh(s);
                }))
                .child(popularity)
                .child(search),
        );
    let mut body = col()
        .w_full()
        .pt(TITLEBAR_H + 26.0)
        .pb(36.0)
        .gap(22.0)
        .child(header);
    let loading = s.list_load == Load::Loading || (s.dd.is_none() && s.build_error.is_none());
    let error = s.list_error.as_ref().or(s.build_error.as_ref().filter(|_| s.dd.is_none()));
    if let Some(error) = error {
        let retry = button("retry", Some(&icons::REFRESH), "Try again", p, |s: &mut State| {
            if s.dd.is_some() { refresh(s) } else { request_meta(s) }
        });
        body = body.child(empty_state("Couldn't load the tier list", error, Some(retry), p));
    } else if s.tier_list.is_empty() && loading {
        body = body.child(empty_state("Loading the tier list", "Fetching win rates for every champion and role.", None, p));
    } else if rows.is_empty() {
        body = body.child(empty_state("No champions match", "Clear the filter or choose another role.", None, p));
    } else {
        let ranked = s.tl_sort == TierSort::Winrate && s.tl_search.text.trim().is_empty();
        if ranked && rows.len() >= 3 {
            body = body.child(
                el().w_full()
                    .equal_columns(3)
                    .gap(14.0)
                    .children(rows.iter().take(3).map(|&i| feature(c, &s.tier_list[i]))),
            );
        }
        body = body.child(table(c, rows)).opacity(if loading { 0.5 } else { 1.0 });
    }
    c.page(body)
}

fn visible_rows(s: &State) -> Vec<usize> {
    let query = normalize_name(&s.tl_search.text);
    let mut rows: Vec<usize> = s
        .tier_list
        .iter()
        .enumerate()
        .filter(|(_, e)| !s.off_meta_only || e.pick_rate <= OFF_META_PICK_RATE)
        .filter(|(_, e)| query.is_empty() || normalize_name(&e.champion).contains(&query))
        .map(|(i, _)| i)
        .collect();
    let by = |value: fn(&TierEntry) -> f64| {
        move |a: &usize, b: &usize| value(&s.tier_list[*b]).total_cmp(&value(&s.tier_list[*a]))
    };
    match s.tl_sort {
        TierSort::Winrate => rows.sort_by(by(|e| e.winrate)),
        TierSort::Pick => rows.sort_by(by(|e| e.pick_rate)),
        TierSort::Ban => rows.sort_by(by(|e| e.ban_rate)),
        TierSort::Games => rows.sort_by_key(|&i| Reverse(s.tier_list[i].games)),
    }
    rows
}

fn open(e: &TierEntry) -> impl Fn(&mut State) + 'static {
    let (name, key, role) = (e.champion.clone(), e.champion_key.clone(), e.role);
    move |s| open_build_for(s, &name, &key, role)
}

fn feature(c: &Ctx, e: &TierEntry) -> El {
    let p = &c.p;
    let mut art = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    if let Some(px) = ready_pixels(&c.s.assets.champion_centered_splash(&e.champion_key)) {
        art = art.pixels_fit(px, SurfaceFit::Fill).surface_anchor(Align::Center, Align::Start);
    }
    pressable(
        el().key(format!("feature-{}-{}", e.champion_key, e.role.label()))
            .w_full()
            .h(if c.h < 760.0 { 132.0 } else { 164.0 })
            .radius(18.0)
            .continuous_corners()
            .clip_rounded(18.0)
            .fill(p.panel),
        p,
        open(e),
    )
    .press_scale(0.985)
    .child(art)
    .child(
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .gradient(p.bg.alpha(0.0), p.bg.alpha(0.9)),
    )
    .child(
        row()
            .w_full()
            .h_full()
            .padding(16.0)
            .items_end()
            .justify_between()
            .child(
                col()
                    .gap(4.0)
                    .shrink()
                    .child(text(&e.champion).font(ty::HEADING).color(p.text).truncate())
                    .child(
                        row()
                            .gap(6.0)
                            .items_center()
                            .child(role_icon_el(e.role, 13.0, p.text.alpha(0.8)))
                            .child(text(e.role.label()).font(ty::LABEL).color(p.text.alpha(0.8))),
                    ),
            )
            .child(text(format!("{:.1}%", e.winrate)).font(ty::TITLE).color(p.text)),
    )
}

fn table(c: &Ctx, rows: Rc<[usize]>) -> El {
    let (s, p) = (c.s, &c.p);
    let sort = |by: TierSort, label: &str| {
        let on = s.tl_sort == by;
        pressable(
            row().key(format!("sort-{label}")).h(28.0).px(6.0).gap(4.0).items_center().radius(7.0),
            p,
            move |s: &mut State| s.tl_sort = by,
        )
        .child(text(label).font(if on { ty::LABEL_STRONG } else { ty::LABEL }).color(if on { p.text } else { p.muted }))
        .children(on.then(|| ui_icon_el(&icons::CHEVRON_DOWN, 11.0, p.text)))
    };
    let head = row()
        .w_full()
        .h(36.0)
        .px(14.0)
        .items_center()
        .child(el().w(40.0))
        .child(el().grow(1.0).child(text("Champion").font(ty::LABEL).color(p.muted)))
        .child(el().w(110.0).child(text("Role").font(ty::LABEL).color(p.muted)))
        .child(el().w(64.0).child(text("Tier").font(ty::LABEL).color(p.muted)))
        // Pulled left by the button's own padding, so its label sits over the numbers.
        .child(el().w(196.0).child(sort(TierSort::Winrate, "Win rate").offset(-6.0, 0.0)))
        .children(COLUMNS.map(|(by, label, w)| row().w(w).justify_end().child(sort(by, label))));
    let keys = rows.clone();
    let list = col().key("tier-rows").w_full().virtual_rows(
        rows.len(),
        ROW_H,
        move |s: &State, i| {
            let e = &s.tier_list[keys[i]];
            format!("{}-{}", e.champion_key, e.role.label()).into()
        },
        move |s: &State, i| table_row(s, &s.tier_list[rows[i]], i),
    );
    col().w_full().child(head).child(list)
}

fn table_row(s: &State, e: &TierEntry, index: usize) -> El {
    let p = palette(None);
    let c = Ctx { s, p, w: 0.0, h: 0.0 };
    pressable(
        row().w_full().h(ROW_H).px(14.0).items_center().radius(12.0),
        &p,
        open(e),
    )
    .press_scale(1.0)
    .child(el().w(40.0).child(text((index + 1).to_string()).font(ty::NUM_SMALL).color(p.faint)))
    .child(
        row()
            .grow(1.0)
            .shrink()
            .gap(12.0)
            .items_center()
            .child(c.portrait(&e.champion_key, &e.champion, 34.0))
            .child(text(&e.champion).font(ty::BODY_STRONG).color(p.text).truncate()),
    )
    .child(
        row()
            .w(110.0)
            .gap(7.0)
            .items_center()
            .child(role_icon_el(e.role, 14.0, p.faint))
            .child(text(e.role.label()).font(ty::LABEL).color(p.muted)),
    )
    .child(row().w(64.0).child(tier_mark(&e.tier, &p)))
    .child(
        row()
            .w(196.0)
            .gap(12.0)
            .items_center()
            .child(el().w(50.0).child(text(format!("{:.1}%", e.winrate)).font(ty::NUM).color(p.text)))
            .child(balance(e.winrate, &p)),
    )
    .children(
        [
            (format!("{:.1}%", e.pick_rate), COLUMNS[0].2),
            (format!("{:.1}%", e.ban_rate), COLUMNS[1].2),
            (games(e.games), COLUMNS[2].2),
        ]
        .map(|(value, w)| {
            row()
                .w(w)
                .pr(6.0)
                .justify_end()
                .child(text(value).font(ty::NUM_SMALL).color(p.muted))
        }),
    )
}

/// A bar growing right from 50% when winning and left when losing.
fn balance(winrate: f64, p: &super::theme::Palette) -> El {
    const HALF: f32 = 52.0;
    let share = ((winrate - 50.0) / BAR_RANGE).clamp(-1.0, 1.0) as f32;
    let len = (HALF * share.abs()).max(2.0);
    let (x, color) = if share >= 0.0 { (HALF, p.good) } else { (HALF - len, p.bad) };
    el().size(HALF * 2.0, 6.0)
        .radius(3.0)
        .fill(Color::srgba(0xFFFFFF0B))
        .child(el().absolute(x, 0.0).size(len, 6.0).radius(3.0).fill(color))
        .child(el().absolute(HALF - 0.5, -3.0).size(1.0, 12.0).fill(Color::srgba(0xFFFFFF40)))
        .motion(motion::SETTLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes;
    use rune::TextEdit;

    fn names(s: &State) -> Vec<&str> {
        visible_rows(s).iter().map(|&i| s.tier_list[i].champion.as_str()).collect()
    }

    #[test]
    fn filters_ignore_punctuation_and_sorting_applies_to_the_result() {
        let mut s = State::default();
        scenes::tier_list(&mut s);
        s.tl_search = TextEdit::new("kogm");
        assert!(!names(&s).is_empty());
        assert!(names(&s).iter().all(|n| *n == "Kog'Maw"));

        s.tl_search = TextEdit::new("");
        s.off_meta_only = true;
        s.tl_sort = TierSort::Games;
        let rows = visible_rows(&s);
        assert!(rows.iter().all(|&i| s.tier_list[i].pick_rate <= OFF_META_PICK_RATE));
        assert!(rows.is_sorted_by(|&a, &b| s.tier_list[a].games >= s.tier_list[b].games));
    }
}
