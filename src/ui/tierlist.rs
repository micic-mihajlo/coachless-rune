//! Tier list: the three best picks up top, then every champion as a sortable table.

use std::cmp::Reverse;
use std::rc::Rc;

use rune::tok::motion;
use rune::{Align, Color, El, SurfaceFit, col, el, row, text, text_input};

use super::chrome::TITLEBAR_H;
use super::parts::Ctx;
use super::theme::{Palette, button, empty_state, games, palette, pressable, segment, segments, tier_mark, ty};
use super::{Section, State, Tab, TierSort, open_build_for, open_tab, refresh};
use crate::assets::{icons, ready_pixels, role_icon_el, ui_icon_el};
use crate::coachless::{Role, TierEntry, normalize_name};

const ROW_H: f32 = 50.0;
const ROW_PAD: f32 = 14.0;
/// Win rates this far from 50% fill the bar.
const BAR_RANGE: f64 = 5.0;
const OFF_META_PICK_RATE: f64 = 2.5;
const RANK_W: f32 = 40.0;
const ACTION_W: f32 = 48.0;
/// Space between a right-aligned number and the edge of its column, which is also the padding
/// inside a header button, so headings end exactly where their numbers do.
const NUM_PAD: f32 = 6.0;

/// Column widths, shared by the header and every row. The champion takes what is left.
#[derive(Clone, Copy)]
struct Columns {
    role: f32,
    tier: f32,
    rate: f32,
    bar: f32,
}

impl Columns {
    /// Everything widens together, so numbers stay near the names on a wide window.
    fn new(content_w: f32) -> Self {
        let scale = ((content_w - 2.0 * ROW_PAD) / 904.0).max(1.0);
        Self { role: 106.0 * scale, tier: 56.0 * scale, rate: 84.0 * scale, bar: 124.0 * scale }
    }
}

pub fn view(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let rows: Rc<[usize]> = visible_rows(s).into();
    let loaded = covers_role(s);
    let content = match c.list_error() {
        Some(error) if !loaded => empty_state("Couldn't load the tier list", error, Some(c.retry_list()), p),
        _ if !loaded && c.list_loading() => {
            empty_state("Loading the tier list", "Fetching win rates for every champion and role.", None, p)
        }
        _ if !loaded => empty_state("Not enough games yet", "Try an older patch or more ranks.", None, p),
        _ if rows.is_empty() => {
            empty_state("No champions match", "Clear the filter or choose another role.", None, p)
        }
        _ => list(c, rows.clone()),
    };
    let summary = if loaded {
        let picks = if rows.len() == 1 { "pick" } else { "picks" };
        format!("{} {picks} with enough games to trust.", rows.len())
    } else {
        "Every champion, ranked by how often they win.".into()
    };
    let title = row()
        .w_full()
        .items_end()
        .justify_between()
        .gap(20.0)
        .child(
            col()
                .gap(4.0)
                .child(text("Tier list").font(ty::TITLE).color(p.text))
                .child(text(summary).font(ty::BODY).color(p.muted)),
        )
        .child(button("open-roulette", Some(&icons::SHUFFLE), "Roulette", p, |s: &mut State| {
            open_tab(s, Tab::Roulette);
        }));
    c.page(
        col()
            .w_full()
            .pt(TITLEBAR_H + 26.0)
            .pb(36.0)
            .gap(20.0)
            .child(title)
            .child(filters(c))
            .child(content),
    )
}

fn filters(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let popularity = segments([(false, "Everyone"), (true, "Off-meta")].map(|(off, label)| {
        segment("popularity", &format!("pop-{off}"), None, Some(label), s.off_meta_only == off, p, move |s: &mut State| {
            s.off_meta_only = off;
        })
    }));
    let search = row()
        .h(36.0)
        .w(220.0)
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
                .placeholder("Filter champions", p.faint)
                .color(p.text)
                .grow(1.0)
                .shrink()
                .on_edit(|s: &mut State| &mut s.tl_search),
        );
    row()
        .w_full()
        .items_center()
        .gap(10.0)
        .child(c.role_control("tier-role", &Role::ALL_WITH_ANY, s.tl_role, set_role_filter))
        .child(popularity)
        .child(el().grow(1.0))
        .child(search)
}

fn list(c: &Ctx, rows: Rc<[usize]>) -> El {
    let s = c.s;
    let mut out = col().w_full().gap(18.0);
    let ranked = s.tl_sort == TierSort::Winrate && s.tl_search.text.trim().is_empty();
    if ranked && rows.len() >= 3 {
        out = out.child(
            el().w_full()
                .equal_columns(3)
                .gap(14.0)
                .children(rows.iter().take(3).map(|&i| feature(c, &s.tier_list[i]))),
        );
    }
    out.child(table(c, rows))
}

/// Whether the loaded list can answer for the chosen role. A list loaded for every role answers
/// for each of them, so switching between roles needs no request.
fn covers_role(s: &State) -> bool {
    let has = |role: Role| s.tier_list.iter().any(|e| e.role == role);
    match s.tl_role {
        // Some ranks have too few games for one of the lanes, so any two mean it wasn't filtered.
        Role::All => Role::ALL_PLAYABLE.into_iter().filter(|&r| has(r)).count() > 1,
        role => has(role),
    }
}

fn set_role_filter(s: &mut State, role: Role) {
    s.tl_role = role;
    if !covers_role(s) {
        refresh(s);
    }
}

fn visible_rows(s: &State) -> Vec<usize> {
    let query = normalize_name(&s.tl_search.text);
    let mut rows: Vec<usize> = s
        .tier_list
        .iter()
        .enumerate()
        .filter(|(_, e)| s.tl_role == Role::All || e.role == s.tl_role)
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

/// Opens a champion on one part of its page. The part is set first, so only its data loads.
fn open(e: &TierEntry, section: Section) -> impl Fn(&mut State) + 'static {
    let (name, key, role) = (e.champion.clone(), e.champion_key.clone(), e.role);
    move |s| {
        s.section = section;
        open_build_for(s, &name, &key, role);
    }
}

fn describe(e: &TierEntry) -> String {
    format!("{} {}, {:.1}% win rate", e.champion, e.role.label(), e.winrate)
}

fn feature(c: &Ctx, e: &TierEntry) -> El {
    let p = &c.p;
    let mut art = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    if let Some(px) = ready_pixels(&c.s.assets.champion_centered_splash(&e.champion_key)) {
        art = art.pixels_fit(px, SurfaceFit::Fill).surface_anchor(Align::Center, Align::Start);
    }
    // Splashes are 16:9. Showing at least the top 60% keeps every face in the card.
    let h = (c.content_w() * 0.115).max(if c.h < 760.0 { 132.0 } else { 150.0 });
    pressable(
        el().key(format!("feature-{}-{}", e.champion_key, e.role.label()))
            .w_full()
            .min_w(0.0)
            .h(h)
            .radius(18.0)
            .continuous_corners()
            .clip_rounded(18.0)
            .fill(p.panel),
        p,
        open(e, Section::Build),
    )
    .press_scale(0.985)
    .label(describe(e))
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
            .gap(12.0)
            .items_end()
            .justify_between()
            .child(
                col()
                    .gap(4.0)
                    .shrink()
                    .child(
                        text(&e.champion)
                            .font(ty::HEADING)
                            .color(p.text)
                            .truncate()
                            .help_when_truncated(&e.champion),
                    )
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
    let columns = Columns::new(c.content_w());
    let label = |name: &str| text(name).font(ty::LABEL).color(p.muted);
    let sort = |by: TierSort, name: &str| {
        let on = s.tl_sort == by;
        row().w(columns.rate).justify_end().child(
            pressable(
                row().key(format!("sort-{name}")).h(28.0).px(NUM_PAD).gap(4.0).items_center().radius(7.0),
                p,
                move |s: &mut State| s.tl_sort = by,
            )
            .checked(on)
            .label(format!("Sort by {}", name.to_lowercase()))
            // Before the label, so the label doesn't move off its numbers when chosen.
            .children(on.then(|| ui_icon_el(&icons::CHEVRON_DOWN, 11.0, p.text)))
            .child(
                text(name)
                    .font(if on { ty::LABEL_STRONG } else { ty::LABEL })
                    .color(if on { p.text } else { p.muted }),
            ),
        )
    };
    let head = row()
        .w_full()
        .h(36.0)
        .px(ROW_PAD)
        .items_center()
        .child(el().w(RANK_W))
        .child(el().grow(1.0).min_w(0.0).child(label("Champion")))
        .child(el().w(columns.role).child(label("Role")))
        .child(el().w(columns.tier).child(label("Tier")))
        .child(sort(TierSort::Winrate, "Win rate"))
        .child(el().w(columns.bar))
        .child(sort(TierSort::Pick, "Pick rate"))
        .child(sort(TierSort::Ban, "Ban rate"))
        .child(sort(TierSort::Games, "Games"))
        .child(el().w(ACTION_W));
    let keys = rows.clone();
    let list = col().key("tier-rows").w_full().virtual_rows(
        rows.len(),
        ROW_H,
        move |s: &State, i| {
            let e = &s.tier_list[keys[i]];
            format!("{}-{}", e.champion_key, e.role.label()).into()
        },
        move |s: &State, i| table_row(s, &s.tier_list[rows[i]], i, columns),
    );
    col().w_full().child(head).child(list)
}

fn table_row(s: &State, e: &TierEntry, index: usize, columns: Columns) -> El {
    let p = palette(None);
    let c = Ctx { s, p, w: 0.0, h: 0.0 };
    let number = |value: String, main: bool| {
        row().w(columns.rate).pr(NUM_PAD).justify_end().child(
            text(value)
                .font(if main { ty::NUM } else { ty::NUM_SMALL })
                .color(if main { p.text } else { p.muted }),
        )
    };
    let matchups = pressable(
        el().key(format!("matchups-{}-{}", e.champion_key, e.role.label()))
            .size(32.0, 32.0)
            .radius(9.0)
            .center(),
        &p,
        open(e, Section::Matchups),
    )
    .label(format!("{} {} matchups", e.champion, e.role.label()))
    .help("Matchups")
    .child(ui_icon_el(&icons::SWORDS, 15.0, p.faint).group_color(p.text));
    pressable(
        row().w_full().h(ROW_H).px(ROW_PAD).items_center().radius(12.0),
        &p,
        open(e, Section::Build),
    )
    .press_scale(1.0)
    .hover_group()
    .label(describe(e))
    .child(el().w(RANK_W).child(text((index + 1).to_string()).font(ty::NUM_SMALL).color(p.faint)))
    .child(
        row()
            .grow(1.0)
            .min_w(0.0)
            .pr(12.0)
            .gap(12.0)
            .items_center()
            .child(c.portrait(&e.champion_key, &e.champion, 34.0))
            .child(
                text(&e.champion)
                    .font(ty::BODY_STRONG)
                    .color(p.text)
                    .truncate()
                    .help_when_truncated(&e.champion),
            ),
    )
    .child(
        row()
            .w(columns.role)
            .gap(7.0)
            .items_center()
            .child(role_icon_el(e.role, 14.0, p.faint))
            .child(text(e.role.label()).font(ty::LABEL).color(p.muted)),
    )
    .child(row().w(columns.tier).child(tier_mark(&e.tier, &p)))
    .child(number(format!("{:.1}%", e.winrate), true))
    .child(row().w(columns.bar).pl(16.0).items_center().child(balance(e.winrate, columns.bar - 20.0, &p)))
    .child(number(format!("{:.1}%", e.pick_rate), false))
    .child(number(format!("{:.1}%", e.ban_rate), false))
    .child(number(games(e.games), false))
    .child(row().w(ACTION_W).justify_end().child(matchups))
}

/// A bar growing right from 50% when winning and left when losing.
fn balance(winrate: f64, w: f32, p: &Palette) -> El {
    let half = w / 2.0;
    let share = ((winrate - 50.0) / BAR_RANGE).clamp(-1.0, 1.0) as f32;
    let len = (half * share.abs()).max(2.0);
    let (x, color) = if share >= 0.0 { (half, p.good) } else { (half - len, p.bad) };
    el().size(w, 6.0)
        .radius(3.0)
        .fill(Color::srgba(0xFFFFFF0B))
        .child(el().absolute(x, 0.0).size(len, 6.0).radius(3.0).fill(color))
        .child(el().absolute(half - 0.5, -3.0).size(1.0, 12.0).fill(Color::srgba(0xFFFFFF40)))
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

    #[test]
    fn a_list_loaded_for_one_role_never_stands_in_for_another() {
        let mut s = State::default();
        scenes::tier_list(&mut s);
        set_role_filter(&mut s, Role::Jungle);
        assert!(covers_role(&s));
        assert!(visible_rows(&s).iter().all(|&i| s.tier_list[i].role == Role::Jungle));

        s.tier_list.retain(|e| e.role == Role::Jungle);
        for role in [Role::Top, Role::All] {
            s.tl_role = role;
            assert!(!covers_role(&s), "{role:?}");
        }
    }
}
