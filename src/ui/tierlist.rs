//! Champions: every pick on the patch as a sortable table, the way the site ranks them.

use std::cmp::Reverse;
use std::rc::Rc;

use rune::{El, col, el, row, text, text_input};

use super::account::link;
use super::chrome::filters_button;
use super::parts::{Ctx, PAGE_TOP};
use super::theme::{
    CONTROL_H, STEP, button, empty_state, games, list_row, page_head, palette, pressable, rate_color, rate_signal,
    segment, segments, sort_mark, stacked, sticky_labels, table_body, tier_mark, ty, winrate_color, winrate_signal,
};
use super::{Section, State, Tab, TierSort, open_build_for, open_tab, refresh};
use crate::assets::{icons, role_icon_el, ui_icon_el};
use crate::coachless::{Role, TierEntry, normalize_name, tier_place};

const ROW_H: f32 = 57.0;
const ROW_PAD: f32 = 16.0;
const OFF_META_PICK_RATE: f64 = 2.5;
const PLACE_W: f32 = 34.0;
const ACTION_W: f32 = 44.0;
/// Space between a right-aligned number and the edge of its column, which is also the padding
/// inside a header button, so headings end exactly where their numbers do.
const NUM_PAD: f32 = 6.0;

/// Column widths, shared by the header and every row. The champion takes what is left.
#[derive(Clone, Copy)]
struct Columns {
    role: f32,
    tier: f32,
    rate: f32,
}

impl Columns {
    /// Everything widens together, so numbers stay near the names on a wide window.
    fn new(content_w: f32) -> Self {
        let scale = ((content_w - 2.0 * ROW_PAD) / 904.0).max(1.0);
        Self { role: 72.0 * scale, tier: 78.0 * scale, rate: 108.0 * scale }
    }
}

pub fn view(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let rows: Rc<[usize]> = visible_rows(s).into();
    let loaded = covers_role(s);
    let content = match c.list_error() {
        Some(error) if !loaded => empty_state("Couldn't load the tier list", error, Some(c.retry_list()), p),
        _ if !loaded && c.list_loading() => {
            c.loading("Loading the tier list", "Fetching win rates for every champion and role.")
        }
        _ if !loaded => empty_state("Not enough games yet", "Try an older patch or more ranks.", None, p),
        _ if rows.is_empty() => {
            empty_state("No champions match", "Clear the filter or choose another role.", None, p)
        }
        _ => table(c, rows),
    };
    let patch = s.dd.as_ref().map(|d| d.patch_label(s.scope)).unwrap_or_default();
    let about = format!(
        "Win, pick and ban rates of every champion on patch {patch}, from {} ranked games.",
        s.rank.label()
    );
    let title = row()
        .w_full()
        .items_end()
        .justify_between()
        .gap(20.0)
        .child(page_head("Champion tier list", &about, p))
        .child(button("open-roulette", Some(&icons::SHUFFLE), "Roulette", p, |s: &mut State| {
            open_tab(s, Tab::Roulette);
        }));
    c.page(
        col()
            .w_full()
            .pt(PAGE_TOP)
            .pb(48.0)
            .gap(20.0)
            .child(title)
            .child(filters(c))
            .child(content)
            .child(row().w_full().justify_center().child(link("wpa-link", "How Coachless measures winning", "/wpa", p))),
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
        .h(CONTROL_H)
        .w(210.0)
        .shrink()
        .px(14.0)
        .gap(10.0)
        .items_center()
        .radius(12.0)
        .fill(p.panel)
        .border(1.0, p.line)
        .child(ui_icon_el(&icons::SEARCH, 15.0, p.muted))
        .child(
            text_input(&s.tl_search, ty::LABEL)
                .key("tier-search")
                .label("Find a champion")
                .placeholder("Find a champion", p.faint)
                .color(p.text)
                .grow(1.0)
                .shrink()
                .on_edit(|s: &mut State| &mut s.tl_search),
        );
    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(c.role_control("tier-role", &Role::ALL_WITH_ANY, s.tl_role, set_role_filter))
        .child(popularity)
        .child(search)
        .child(el().grow(1.0))
        .child(filters_button(c))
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
        TierSort::Tier => {
            rows.sort_by(by(|e| e.winrate));
            rows.sort_by_key(|&i| tier_place(&s.tier_list[i].tier));
        }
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

fn table(c: &Ctx, rows: Rc<[usize]>) -> El {
    let (s, p) = (c.s, &c.p);
    let columns = Columns::new(c.content_w());
    let label = |name: &str| text(name).font(ty::SMALL).color(p.muted);
    let sort = |by: TierSort, name: &str| {
        let on = s.tl_sort == by;
        pressable(
            row().key(format!("sort-{name}")).h(28.0).px(NUM_PAD).gap(5.0).items_center().radius(8.0),
            p,
            move |s: &mut State| s.tl_sort = by,
        )
        .checked(on)
        .label(format!("Sort by {}", name.to_lowercase()))
        // Before the label, so the label doesn't move off its numbers when chosen.
        .children(on.then(|| sort_mark(p)))
        .child(text(name).font(ty::SMALL).color(if on { p.text } else { p.muted }))
    };
    let rate = |by: TierSort, name: &str| row().w(columns.rate).justify_end().child(sort(by, name));
    let head = row()
        .w_full()
        .h(44.0)
        .px(ROW_PAD)
        .items_center()
        .child(row().w(PLACE_W).child(label("#")))
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .gap(10.0)
                .items_center()
                .child(label("Champion"))
                .child(sort(TierSort::Games, "Games")),
        )
        .child(el().w(columns.role).child(label("Role")))
        // Lines the label up with the letters under it.
        .child(el().w(columns.tier).child(sort(TierSort::Tier, "Tier").ml(-NUM_PAD)))
        .child(rate(TierSort::Winrate, "Win rate"))
        .child(rate(TierSort::Pick, "Pick rate"))
        .child(rate(TierSort::Ban, "Ban rate"))
        .child(el().w(ACTION_W));
    let keys = rows.clone();
    let list = col().key("tier-rows").role("list").w_full().focus_group().virtual_rows(
        rows.len(),
        ROW_H,
        move |s: &State, i| {
            let e = &s.tier_list[keys[i]];
            format!("{}-{}", e.champion_key, e.role.label()).into()
        },
        move |s: &State, i| table_row(s, &s.tier_list[rows[i]], columns, i, i + 1 == rows.len()),
    );
    col().w_full().child(sticky_labels(head, p)).child(table_body(p).child(list))
}

fn table_row(s: &State, e: &TierEntry, columns: Columns, place: usize, last: bool) -> El {
    let p = palette();
    let c = Ctx::new(s, 0.0, 0.0);
    let number = |stat: El| row().w(columns.rate).pr(NUM_PAD).justify_end().child(stat);
    let rate = |percent: f64| {
        stacked(
            text(format!("{percent:.1}%")).font(ty::NUM).color(rate_color(percent, &p)),
            rate_signal(percent, STEP, &p),
        )
    };
    let matchups = pressable(
        el().key(format!("matchups-{}-{}", e.champion_key, e.role.label()))
            .size(32.0, 32.0)
            .radius(8.0)
            .center(),
        &p,
        open(e, Section::Matchups),
    )
    // The row draws the keyboard's place.
    .no_focus_ring()
    .label(format!("{} {} matchups", e.champion, e.role.label()))
    .help("Matchups")
    .child(ui_icon_el(&icons::SWORDS, 15.0, p.faint).group_color(p.text));
    let line = row().w_full().h(ROW_H).px(ROW_PAD).items_center();
    let line = if last {
        line.corners([0.0, 0.0, 17.0, 17.0])
    } else {
        line.border_sides([0.0, 0.0, 1.0, 0.0], p.line)
    };
    list_row(line, &p, open(e, Section::Build))
        .hover_group()
        .label(describe(e))
        .child(row().w(PLACE_W).child(text((place + 1).to_string()).font(ty::NUM_SMALL).color(p.faint)))
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .pr(12.0)
                .gap(12.0)
                .items_center()
                .child(c.portrait(&e.champion_key, &e.champion, 38.0))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(&e.champion)
                                .font(ty::BODY_STRONG)
                                .color(p.text)
                                .truncate()
                                .help_when_truncated(&e.champion),
                        )
                        .child(text(format!("{} games", games(e.games))).font(ty::NUM_TINY).color(p.faint)),
                ),
        )
        .child(row().w(columns.role).child(role_icon_el(e.role, 19.0, p.muted).help(e.role.label())))
        .child(row().w(columns.tier).child(tier_mark(&e.tier, &p)))
        .child(number(stacked(
            text(format!("{:.1}%", e.winrate)).font(ty::NUM).color(winrate_color(e.winrate, &p)),
            winrate_signal(e.winrate, STEP, &p),
        )))
        .child(number(rate(e.pick_rate)))
        .child(number(rate(e.ban_rate)))
        .child(row().w(ACTION_W).justify_end().child(matchups))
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
    fn the_list_opens_in_tier_order_with_the_best_win_rates_first() {
        let mut s = State::default();
        scenes::tier_list(&mut s);
        let rows: Vec<_> = visible_rows(&s)
            .into_iter()
            .map(|i| (tier_place(&s.tier_list[i].tier), -s.tier_list[i].winrate))
            .collect();
        assert!(rows.is_sorted());
        assert!(rows.first().unwrap().0 < rows.last().unwrap().0);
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
