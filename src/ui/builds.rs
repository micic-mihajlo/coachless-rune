//! Builds: the champion hero, the parts of the champion page, and the build itself.

use rune::{Color, El, GridTrack, col, el, row, text};

use super::chrome::{TITLEBAR_H, unlock_button};
use super::parts::{Ctx, describe, ringed};
use super::theme::{
    button, empty_state, games, heading, icon_button, notice, panel, pressable, primary_button,
    selection_pill, ty, wpa, wpa_color,
};
use super::{
    Load, PickerMode, Section, State, Tab, compare, explore, import, matchups, open_account,
    open_picker, open_tab, request_builds, saved, select_build, set_matchup, set_role, set_section,
    toggle_compare,
};
use crate::assets::{icons, role_icon_el, ui_icon_el};
use crate::coachless::{
    BuildReport, Pro, RecommendedBuild, Role, RuneTree, SHARD_ROWS, Slot, Stat, shard_icon,
};

const SECTIONS: [(&str, Section); 6] = [
    ("Build", Section::Build),
    ("Matchups", Section::Matchups),
    ("Items", Section::Topic(explore::Topic::Items)),
    ("Runes", Section::Topic(explore::Topic::Runes)),
    ("Spells", Section::Topic(explore::Topic::Spells)),
    ("Skills", Section::Topic(explore::Topic::Abilities)),
];
const SKILLS: [&str; 4] = ["Q", "W", "E", "R"];
const ALTERNATIVES: usize = 4;
const SLOT_ROWS: usize = 7;

/// Shown once wherever WPA figures first appear.
pub(super) const WPA_HINT: &str =
    "WPA is how many percentage points a choice adds to your chance of winning.";

// Shared by the path and the comparison, so figures keep their columns when one replaces the other.
const LABEL_W: f32 = 92.0;
pub(super) const WPA_W: f32 = 46.0;
pub(super) const GAMES_W: f32 = 44.0;
/// Each row of the rune page spreads its three or four options across this width.
const RUNE_ICONS_W: f32 = 124.0;
const RUNE_GAMES_W: f32 = 38.0;
const PATH_ICON: f32 = 36.0;

/// Small windows get tighter spacing, so the whole build path is on the first screen.
fn short(c: &Ctx) -> bool {
    c.h < 760.0
}

/// Whether there is room for figures beside every alternative, and for five item columns.
fn roomy(c: &Ctx) -> bool {
    c.content_w() >= 1200.0
}

/// A track that shares the free width whatever its contents measure. `equal_columns` and
/// `GridTrack::fr` never go below their content, so one long name would widen its column.
pub(super) const fn share() -> GridTrack {
    GridTrack::new(0.0, 1.0)
}

/// A figure or caption against the right edge of its column.
pub(super) fn figure(content: El) -> El {
    row().w_full().justify_end().child(content)
}

pub(super) fn caption(c: &Ctx, label: &str) -> El {
    text(label).font(ty::SMALL).color(c.p.faint)
}

/// Sample size, blank when nothing was recorded.
pub(super) fn sample(c: &Ctx, n: i64) -> El {
    let label = if n > 0 { games(n) } else { String::new() };
    figure(text(label).font(ty::NUM_SMALL).color(c.p.faint))
}

pub fn view(c: &Ctx) -> El {
    let s = c.s;
    if s.champ_name.is_empty() {
        let find = primary_button("find", Some(&icons::SEARCH), "Find a champion", &c.p, |s: &mut State| {
            open_picker(s, PickerMode::Champion);
        });
        let body = "Pick a champion to see their build path, runes and skill order.";
        return c.page(
            col().h(c.h).pt(TITLEBAR_H).justify_center().child(empty_state("No champion open", body, Some(find), &c.p)),
        );
    }
    let body = match s.section {
        Section::Build => build_section(c),
        Section::Matchups => matchups::view(c),
        Section::Topic(topic) => explore::section(c, topic),
    };
    col()
        .w_full()
        .pb(48.0)
        .child(c.wash([0.72, 0.0], 0.15))
        .child(hero(c))
        .child(c.page(section_strip(c)))
        .child(
            col()
                .key(format!("section-{:?}", s.section))
                .w_full()
                .pt(if short(c) { 14.0 } else { 20.0 })
                .child(c.page(body)),
        )
}

fn build_section(c: &Ctx) -> El {
    let s = c.s;
    if let Some(error) = &s.build_error {
        let retry = button("retry", Some(&icons::REFRESH), "Try again", &c.p, request_builds);
        return empty_state("Couldn't load this build", error, Some(retry), &c.p);
    }
    match s.shown_report() {
        // The hero already holds the actions.
        Some(report) => build_body(c, report, None),
        None => empty_state("Loading builds", "Fetching live win probability data from Coachless.", None, &c.p),
    }
}

fn hero(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let h = (c.h * 0.34).clamp(216.0, 400.0);
    let title = s
        .dd
        .as_ref()
        .and_then(|d| d.resolve_champion(&s.champ_name).map(|(id, _)| d.champ_title(id)))
        .unwrap_or_default();
    let name = pressable(
        el().key("change-champion").radius(12.0),
        p,
        |s: &mut State| open_picker(s, PickerMode::Champion),
    )
    .press_scale(0.985)
    .hover(Color::TRANSPARENT)
    .label(format!("{}. Change champion", s.champ_name))
    .child(
        text(&s.champ_name)
            .font(if c.compact() { ty::HERO_SMALL } else { ty::HERO })
            .color(p.text),
    );
    // The result sits beside the name it belongs to, leaving the artwork clear.
    let identity = row()
        .items_end()
        .gap(if c.compact() { 32.0 } else { 44.0 })
        .child(
            col()
                .key("identity")
                .items_start()
                .gap(3.0)
                .child(name)
                .child(text(title).font(ty::BODY).color(p.muted)),
        )
        .children(s.shown_report().zip(s.build()).map(|(r, b)| score(c, r, b).key("score")));
    let controls = row()
        .gap(10.0)
        .items_center()
        .shrink()
        .child(c.role_control("role", &Role::ALL_PLAYABLE, s.role, set_role))
        .child(matchup_control(c));
    let content = col()
        .w_full()
        .h_full()
        .pt(TITLEBAR_H)
        .pb(16.0)
        .justify_end()
        .gap(18.0)
        .child(identity)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(20.0)
                .child(controls)
                .children(s.build().is_some().then(|| actions(c))),
        );
    el().key("hero")
        .w_full()
        .h(h)
        .child(c.splash(&s.champ_key, h + 150.0, 1.0))
        .child(c.page(content).h_full())
}

fn score(c: &Ctx, report: &BuildReport, b: &RecommendedBuild) -> El {
    let p = &c.p;
    // The splash can be bright right behind these.
    let shadow = p.bg.alpha(0.7);
    col()
        .gap(3.0)
        .opacity(if c.s.build_load == Load::Loading { 0.45 } else { 1.0 })
        .child(
            row()
                .items_baseline()
                .gap(8.0)
                .child(text(format!("{:.1}%", b.winrate)).font(ty::FIGURE).color(p.text).text_shadow(0.0, 1.0, 10.0, shadow))
                .child(text("win rate with this build").font(ty::BODY).color(p.text).text_shadow(0.0, 1.0, 6.0, shadow)),
        )
        .child(
            text(format!("{} tier, {} games in {}, patch {}", b.tier, games(b.games), report.rank, report.patch))
                .font(ty::BODY)
                .color(p.text.alpha(0.82))
                .text_shadow(0.0, 1.0, 6.0, shadow),
        )
}

fn matchup_control(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let set = !s.vs_name.is_empty();
    let mut chip = row()
        .key("matchup")
        .h(36.0)
        .pl(if set { 5.0 } else { 12.0 })
        .pr(12.0)
        .gap(8.0)
        .items_center()
        .shrink()
        .radius(11.0)
        .fill(Color::srgba(0xFFFFFF0D));
    if set {
        let label = format!("vs {}", s.vs_name);
        chip = chip.child(c.portrait(&s.vs_key, &s.vs_name, 26.0)).child(
            text(&label)
                .font(ty::LABEL_STRONG)
                .color(p.text)
                .truncate()
                .help_when_truncated(&label),
        );
    } else {
        chip = chip
            .child(ui_icon_el(&icons::SWORDS, 14.0, p.muted))
            .child(text("Add matchup").font(ty::LABEL_STRONG).color(p.muted));
    }
    row()
        .items_center()
        .gap(4.0)
        .shrink()
        .child(pressable(chip, p, |s: &mut State| open_picker(s, PickerMode::Matchup)))
        .children(set.then(|| {
            icon_button("clear-matchup", &icons::CLOSE, "Clear matchup", p, |s: &mut State| {
                set_matchup(s, "", "");
            })
        }))
}

/// What can be done with the build on screen.
fn actions(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    // While a new role or matchup loads, the build on screen is about to be replaced.
    let loading = s.build_load == Load::Loading;
    let (icon, label) =
        if s.comparing { (&icons::CLOSE, "Stop comparing") } else { (&icons::COLUMNS, "Compare") };
    row()
        .key("actions")
        .gap(8.0)
        .items_center()
        .child(button("save", None, "Save", p, saved::save_current).disabled(loading))
        .child(button("compare", Some(icon), label, p, |s: &mut State| {
            toggle_compare(s);
            // The comparison replaces the build, so show it from wherever this was pressed.
            set_section(s, Section::Build);
        }))
        .child(
            primary_button(
                "import",
                Some(&icons::DOWNLOAD),
                if s.importing { "Importing" } else { "Import to League" },
                p,
                import,
            )
            .disabled(s.importing || loading),
        )
}

fn section_strip(c: &Ctx) -> El {
    let p = &c.p;
    let tabs = row().gap(if c.compact() { 22.0 } else { 28.0 }).children(SECTIONS.map(|(label, section)| {
        let active = c.s.section == section;
        let mut tab = el().key(format!("tab-{label}")).h(44.0).radius(6.0).center();
        if active {
            tab = tab.child(el().pin(Some(0.0), None, Some(0.0), Some(0.0)).h(2.0).fill(p.text));
        }
        pressable(tab, p, move |s: &mut State| set_section(s, section))
            .press_scale(1.0)
            .hover(Color::TRANSPARENT)
            .press(Color::TRANSPARENT)
            .hover_brightness(1.3)
            .checked(active)
            .child(
                text(label)
                    .font(ty::BODY_STRONG)
                    .color(if active { p.text } else { p.muted }),
            )
    }));
    row()
        .key("sections")
        .w_full()
        .items_center()
        .justify_between()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.line)
        .child(tabs)
        .child(
            pressable(
                row().key("my-builds").h(30.0).px(10.0).items_center().radius(8.0),
                p,
                |s: &mut State| open_tab(s, Tab::Saved),
            )
            .child(text("My builds").font(ty::LABEL_STRONG).color(p.muted)),
        )
}

/// The build with its own actions, for champ select, which has no hero to hold them.
pub fn report_body(c: &Ctx, report: &BuildReport) -> El {
    build_body(c, report, c.s.build().is_some().then(|| actions(c)))
}

fn build_body(c: &Ctx, report: &BuildReport, actions: Option<El>) -> El {
    let (s, p) = (c.s, &c.p);
    let mut out = col()
        .key("report")
        .w_full()
        .gap(16.0)
        .opacity(if s.build_load == Load::Loading { 0.5 } else { 1.0 });
    if let Some(note) = &report.note {
        out = out.child(notice(note, None, p).key("note"));
    }
    let Some(build) = s.build() else {
        return out.child(no_builds(c, report));
    };
    if report.builds.len() > 1 || actions.is_some() {
        out = out.child(
            row()
                .key("toolbar")
                .w_full()
                .items_center()
                .justify_between()
                .gap(16.0)
                .child(build_choices(c, report))
                .children(actions),
        );
    }
    out = out.children(matchup_notice(c, report).map(|n| n.key("matchup-notice")));
    if let Some(pinned) = s.comparison() {
        return out.child(compare::view(c, report, build, pinned).key("compare-panel"));
    }
    if let Some(pinned) = s.pinned.as_ref().filter(|_| s.comparing) {
        let message = format!(
            "{}'s {} build is pinned. Open another champion, role or build to compare it with.",
            pinned.champion, pinned.build.keystone
        );
        out = out.child(notice(&message, None, p).key("pinned"));
    }
    let runes_w = if c.compact() { 356.0 } else { 408.0 };
    out.child(
        el().key("columns")
            .w_full()
            .grid_columns(&[share(), GridTrack::fixed(runes_w)])
            .gap(16.0)
            .child(path_panel(c, report, build))
            .child(runes_panel(c, build)),
    )
    .children((!report.slots.is_empty()).then(|| slots_section(c, report).key("slots")))
}

/// Coachless ignores the matchup when it recommends builds, so say which numbers are which, in one
/// quiet line rather than another card above the build.
fn matchup_notice(c: &Ctx, report: &BuildReport) -> Option<El> {
    let (vs, matchup) = (report.vs.as_ref()?, report.matchup.as_ref()?);
    let champion = &report.champion;
    let message = match matchup {
        Pro::Ready(()) => format!(
            "Coachless recommends one build for every opponent. Only the skill order and slot table \
             are against {vs}."
        ),
        Pro::Locked => format!(
            "Coachless recommends one build for every opponent. Numbers against {vs} need Pro, so \
             these cover everyone."
        ),
        Pro::Failed(why) => {
            format!("Couldn't load numbers against {vs}, so these are {champion} against everyone. {why}")
        }
    };
    let p = &c.p;
    let action = (*matchup == Pro::Locked).then(|| {
        let label = if c.s.account.email().is_some() { "View account" } else { "Sign in" };
        pressable(
            row().key("unlock-matchup").h(26.0).px(8.0).items_center().radius(7.0),
            p,
            open_account,
        )
        .child(text(label).font(ty::LABEL_STRONG).color(p.text))
    });
    Some(
        row()
            .w_full()
            .min_h(26.0)
            .gap(6.0)
            .items_center()
            .child(text(message).font(ty::LABEL).color(p.muted).wrap().shrink())
            .children(action),
    )
}

fn build_choices(c: &Ctx, report: &BuildReport) -> El {
    let (s, p) = (c.s, &c.p);
    let current = s.build_index.min(report.builds.len().saturating_sub(1));
    row().flex_wrap().gap(6.0).shrink().children(report.builds.iter().enumerate().map(|(i, b)| {
        let active = i == current;
        let mut chip = el().key(format!("build-{i}")).h(48.0).px(12.0).radius(14.0).center();
        if active {
            chip = chip.child(selection_pill("build", 14.0, p.raised));
        }
        pressable(chip, p, move |s: &mut State| select_build(s, i))
            .checked(active)
            .label(format!("{}, {} then {}", b.keystone, b.first_item, b.second_item))
            .child(
                row()
                    .items_center()
                    .gap(7.0)
                    .opacity(if active { 1.0 } else { 0.72 })
                    .child(c.rune(&b.keystone_icon, &b.keystone, 30.0))
                    .child(c.item(b.first_item_id, &b.first_item, 28.0))
                    .child(c.item(b.second_item_id, &b.second_item, 28.0))
                    .child(
                        text(format!("{:.1}%", b.winrate))
                            .font(ty::NUM)
                            .color(if active { p.text } else { p.muted }),
                    )
                    .children(b.most_popular.then(|| text("Most played").font(ty::SMALL).color(p.muted))),
            )
    }))
}

// ---------------------------------------------------------------------------------------------
// Build path, spells and skills
// ---------------------------------------------------------------------------------------------

fn path_grid(c: &Ctx) -> El {
    let (others, gap) = if roomy(c) { (306.0, 16.0) } else { (104.0, 12.0) };
    el().w_full()
        .grid_columns(&[
            GridTrack::fixed(LABEL_W),
            share(),
            GridTrack::fixed(WPA_W),
            GridTrack::fixed(GAMES_W),
            GridTrack::fixed(others),
        ])
        .gap(gap)
        .items_center()
}

/// One choice in the path: what it is for, the pick, its result, and quieter alternatives.
fn path_row(c: &Ctx, label: &str, lead: El, score: Option<f64>, n: i64, others: impl Iterator<Item = El>) -> El {
    let p = &c.p;
    path_grid(c)
        .child(text(label).font(ty::LABEL).color(p.muted))
        .child(lead)
        .child(figure(text(wpa(score)).font(ty::NUM).color(wpa_color(score, p))))
        .child(sample(c, n))
        .child(
            row()
                .w_full()
                .items_center()
                .gap(if roomy(c) { 10.0 } else { 5.0 })
                .opacity(0.72)
                .children(others),
        )
}

/// An alternative's icon, with its WPA where there is room. The rest is in its tooltip.
fn alternative(c: &Ctx, icon: El, score: Option<f64>) -> El {
    row().items_center().gap(5.0).child(icon).children(roomy(c).then(|| {
        row()
            .w(40.0)
            .justify_end()
            .child(text(wpa(score)).font(ty::NUM_SMALL).color(wpa_color(score, &c.p)))
    }))
}

/// A row under the path whose content is not a single pick.
fn path_extra(c: &Ctx, label: &str, content: El) -> El {
    el().w_full()
        .min_h(56.0)
        .py(10.0)
        .grid_columns(&[GridTrack::fixed(LABEL_W), share()])
        .gap(if roomy(c) { 16.0 } else { 12.0 })
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], c.p.line)
        .child(text(label).font(ty::LABEL).color(c.p.muted))
        .child(content)
}

fn path_panel(c: &Ctx, report: &BuildReport, b: &RecommendedBuild) -> El {
    let p = &c.p;
    let last = b.path.len().saturating_sub(1);
    let row_h = if short(c) { 44.0 } else { 50.0 };
    let small = if roomy(c) { 24.0 } else { 22.0 };
    let steps = b.path.iter().enumerate().filter_map(|(i, slot)| {
        let (lead, others) = slot.items.split_first()?;
        // A rail joins the icons in the order they are bought.
        let rail = el()
            .pin(
                Some(PATH_ICON / 2.0 - 1.0),
                Some(if i == 0 { row_h / 2.0 } else { 0.0 }),
                None,
                Some(if i == last { row_h / 2.0 } else { 0.0 }),
            )
            .w(2.0)
            .fill(Color::srgba(0xFFFFFF1C));
        let pick = row()
            .w_full()
            .min_w(0.0)
            .items_center()
            .gap(12.0)
            .child(
                el().size(PATH_ICON, row_h)
                    .center()
                    .child(rail)
                    .child(c.item_stat(lead, PATH_ICON)),
            )
            .child(
                text(&lead.name)
                    .font(ty::BODY_STRONG)
                    .color(p.text)
                    .truncate()
                    .help_when_truncated(&lead.name),
            );
        let others = others
            .iter()
            .take(ALTERNATIVES)
            .map(|stat| alternative(c, c.item_stat(stat, small), stat.wpa));
        Some(path_row(c, slot.slot.label(), pick, lead.wpa, lead.games, others).h(row_h))
    });
    let mut out = panel(p)
        .child(heading("Build path", p))
        .child(
            row()
                .w_full()
                .pt(4.0)
                .pb(if short(c) { 10.0 } else { 16.0 })
                .child(text(WPA_HINT).font(ty::LABEL).color(p.muted).wrap().shrink()),
        )
        .child(
            path_grid(c)
                .pb(4.0)
                .child(el())
                .child(el())
                .child(figure(caption(c, "WPA")))
                .child(figure(caption(c, "Games")))
                .child(caption(c, "Other options")),
        )
        .child(col().w_full().pb(12.0).children(steps));
    if !b.consumables.is_empty() || !b.early.is_empty() {
        let icons = b.consumables.iter().chain(&b.early).take(9).map(|stat| c.item_stat(stat, 28.0));
        out = out.child(path_extra(c, "Along the way", row().w_full().min_w(0.0).flex_wrap().gap(8.0).children(icons)));
    }
    if let Some((lead, others)) = report.spell_duos.split_first() {
        let pair = |keys: &[String], names: &[String], size: f32, gap: f32| {
            row()
                .gap(gap)
                .children(keys.iter().zip(names).map(|(key, name)| c.spell(key, name, size)))
        };
        let others = others
            .iter()
            .take(2)
            .map(|d| alternative(c, pair(&d.spell_keys, &d.spells, small, 3.0), d.wpa));
        out = out.child(
            path_row(
                c,
                "Spells",
                // The second spell starts where item names do.
                pair(&lead.spell_keys, &lead.spells, PATH_ICON, 12.0),
                lead.wpa,
                lead.games,
                others,
            )
            .h(60.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], p.line),
        );
    }
    out.child(path_extra(c, "Skill order", skills(c, &report.skills)))
}

fn skills(c: &Ctx, skills: &Pro<Vec<u8>>) -> El {
    let p = &c.p;
    let line = |message: &str, action: Option<El>| {
        row()
            .w_full()
            .min_w(0.0)
            .items_center()
            .justify_between()
            .gap(16.0)
            .child(text(message).font(ty::LABEL).color(p.faint).wrap().shrink())
            .children(action)
    };
    let order = match skills {
        Pro::Ready(order) => order,
        Pro::Locked => return line("Included with Coachless Pro.", Some(unlock_button(c, "unlock-skills"))),
        Pro::Failed(why) => return line(why, None),
    };
    let levels = (0..4_u8).map(|skill| {
        let on_color = if skill == 3 { p.tint } else { p.text };
        row()
            .w_full()
            .gap(3.0)
            .items_center()
            .child(el().w(18.0).child(text(SKILLS[usize::from(skill)]).font(ty::LABEL_STRONG).color(p.muted)))
            .children(order.iter().enumerate().map(move |(level, &taken)| {
                let on = taken == skill;
                el().grow(1.0)
                    .min_w(0.0)
                    .h(20.0)
                    .radius(5.0)
                    .center()
                    .fill(if on { on_color } else { Color::srgba(0xFFFFFF08) })
                    .children(on.then(|| text((level + 1).to_string()).font(ty::NUM_SMALL).color(p.ink)))
            }))
    });
    col()
        .w_full()
        .min_w(0.0)
        .gap(3.0)
        .child(
            row()
                .w_full()
                .pb(5.0)
                .child(text(max_order(order)).font(ty::BODY_STRONG).color(p.text)),
        )
        .children(levels)
}

/// `"Max W, then Q, then E"`, by which basic ability reaches rank five first.
fn max_order(order: &[u8]) -> String {
    let mut ranks = [0; 3];
    let mut done = Vec::new();
    for &skill in order {
        if let Some(r) = ranks.get_mut(usize::from(skill)) {
            *r += 1;
            if *r == 5 {
                done.push(skill);
            }
        }
    }
    // Games often end before the last ability is maxed.
    let mut rest: Vec<u8> = (0..3).filter(|s| !done.contains(s)).collect();
    rest.sort_by_key(|&s| std::cmp::Reverse(ranks[usize::from(s)]));
    done.extend(rest);
    let names: Vec<&str> = done.iter().map(|&s| SKILLS[usize::from(s)]).collect();
    format!("Max {}", names.join(", then "))
}

// ---------------------------------------------------------------------------------------------
// Rune page
// ---------------------------------------------------------------------------------------------

/// Icons, name, WPA and, where there is room, games. Trees and stat shards all use this grid.
fn rune_grid(c: &Ctx) -> El {
    let tracks = [
        GridTrack::fixed(RUNE_ICONS_W),
        share(),
        GridTrack::fixed(WPA_W),
        GridTrack::fixed(RUNE_GAMES_W),
    ];
    let shown = if c.compact() { 3 } else { 4 };
    el().w_full().grid_columns(&tracks[..shown]).gap(8.0).items_center()
}

fn tree_heading(c: &Ctx, tree: &RuneTree, captions: bool) -> El {
    let title = row()
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .child(c.rune(&tree.icon, &tree.name, 20.0))
        .child(heading(&tree.name, &c.p).truncate())
        .grid_place(0, 2, 0, 1);
    let mut out = rune_grid(c).pb(8.0).child(title);
    if captions {
        out = out
            .child(figure(caption(c, "WPA")).grid_place(2, 1, 0, 1))
            .children((!c.compact()).then(|| figure(caption(c, "Games")).grid_place(3, 1, 0, 1)));
    }
    out
}

fn runes_panel(c: &Ctx, b: &RecommendedBuild) -> El {
    let p = &c.p;
    let mut out = panel(p);
    let Some(dd) = &c.s.dd else { return out };
    for (tree_id, primary) in [(b.primary_tree, true), (b.secondary_tree, false)] {
        let Some(tree) = dd.tree(tree_id) else { continue };
        let mut rows = col().w_full().pb(20.0).child(tree_heading(c, tree, primary));
        for (i, runes) in tree.rows.iter().enumerate() {
            if i == 0 && !primary {
                continue;
            }
            let (size, h) = if i == 0 { (26.0, 44.0) } else { (24.0, 38.0) };
            let options = runes.iter().map(|r| {
                let icon = c.rune(&r.icon, &r.name, size);
                (icon, b.rune_stat(r.id).cloned().unwrap_or_else(|| unscored(r.id, &r.name)))
            });
            rows = rows.child(choice_row(c, options, &b.runes, size).h(h));
        }
        out = out.child(rows);
    }
    let shards = SHARD_ROWS.iter().enumerate().map(|(i, ids)| {
        let picked = b.shards.get(i).copied();
        let options = ids.iter().map(|&id| {
            let name = dd.rune_name(id);
            let icon = c.rune(shard_icon(id).unwrap_or_default(), &name, 18.0);
            let stat = b
                .shard_stats
                .get(i)
                .and_then(|r| r.iter().find(|s| s.id == id).cloned())
                .unwrap_or_else(|| unscored(id, &name));
            (icon, stat)
        });
        choice_row(c, options, picked.as_slice(), 18.0).h(32.0)
    });
    out.child(
        col()
            .w_full()
            .pt(14.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
            .children(shards),
    )
}

fn unscored(id: i64, name: &str) -> Stat {
    Stat { id, name: name.into(), wpa: None, games: 0 }
}

/// One row of the rune page: every option, the chosen one lit, and its result.
fn choice_row(c: &Ctx, options: impl Iterator<Item = (El, Stat)>, picked: &[i64], size: f32) -> El {
    let p = &c.p;
    let mut icons = row().w_full().items_center();
    let mut chosen = None;
    for (icon, stat) in options {
        let cell = el().grow(1.0).min_w(0.0).center().help(describe(&stat));
        icons = icons.child(if picked.contains(&stat.id) {
            chosen = Some(stat);
            cell.child(ringed(icon, size, size / 2.0, p.tint).fill(p.raised))
        } else {
            cell.child(icon.grayscale(1.0).opacity(0.42))
        });
    }
    let out = rune_grid(c).child(icons);
    let Some(stat) = chosen else { return out };
    out.child(
        text(&stat.name)
            .font(ty::LABEL)
            .color(p.text)
            .truncate()
            .help_when_truncated(&stat.name),
    )
    .child(figure(text(wpa(stat.wpa)).font(ty::NUM).color(wpa_color(stat.wpa, p))))
    .children((!c.compact()).then(|| sample(c, stat.games)))
}

// ---------------------------------------------------------------------------------------------
// Every slot
// ---------------------------------------------------------------------------------------------

fn slots_section(c: &Ctx, report: &BuildReport) -> El {
    let p = &c.p;
    let context = match (&report.vs, &report.matchup) {
        (Some(vs), Some(Pro::Ready(()))) => format!("{} against {vs}", report.champion),
        _ => format!("Across every {} build", report.champion),
    };
    let tables = report.slots.iter().filter(|s| s.slot != Slot::Starter).map(|slot| {
        col()
            .w_full()
            .min_w(0.0)
            .child(
                row()
                    .w_full()
                    .pb(8.0)
                    .mb(6.0)
                    .border_sides([0.0, 0.0, 1.0, 0.0], p.line)
                    .child(text(slot.slot.label()).font(ty::LABEL_STRONG).color(p.muted)),
            )
            .children(slot.items.iter().take(SLOT_ROWS).map(|stat| slot_row(c, stat)))
    });
    col()
        .w_full()
        .pt(20.0)
        .gap(16.0)
        .child(
            row()
                .w_full()
                .items_baseline()
                .justify_between()
                .gap(16.0)
                .child(heading("Every slot by WPA", p))
                .child(text(context).font(ty::LABEL).color(p.muted)),
        )
        .child(
            el().w_full()
                .grid_columns(&vec![share(); if roomy(c) { 5 } else { 3 }])
                .gaps(28.0, 24.0)
                .items_start()
                .children(tables),
        )
}

fn slot_row(c: &Ctx, stat: &Stat) -> El {
    let p = &c.p;
    row()
        .w_full()
        .h(46.0)
        .gap(10.0)
        .items_center()
        .child(c.item(stat.id, &stat.name, 30.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(&stat.name)
                        .font(ty::LABEL)
                        .color(p.text)
                        .truncate()
                        .help_when_truncated(&stat.name),
                )
                .child(text(format!("{} games", games(stat.games))).font(ty::NUM_SMALL).color(p.faint)),
        )
        .child(
            row()
                .w(WPA_W)
                .justify_end()
                .child(text(wpa(stat.wpa)).font(ty::NUM).color(wpa_color(stat.wpa, p))),
        )
}

fn no_builds(c: &Ctx, report: &BuildReport) -> El {
    let p = &c.p;
    let title = format!("Not enough {} {} games", report.champion, report.role.label().to_lowercase());
    if report.available_roles.is_empty() {
        return empty_state(&title, "Try an older patch, or choose more ranks.", None, p);
    }
    let roles = row().flex_wrap().justify_center().shrink().gap(8.0).children(report.available_roles.iter().map(|r| {
        let role = r.role;
        pressable(
            row().key(format!("pivot-{}", role.label())).h(40.0).px(14.0).gap(9.0).items_center().radius(12.0).fill(p.raised),
            p,
            move |s: &mut State| set_role(s, role),
        )
        .child(role_icon_el(role, 15.0, p.text))
        .child(text(role.label()).font(ty::LABEL_STRONG).color(p.text))
        .child(text(format!("{:.1}% in {}", r.winrate, games(r.games))).font(ty::NUM_SMALL).color(p.muted))
    }));
    empty_state(&title, "People do play these roles:", Some(roles), p)
}

#[cfg(test)]
mod tests {
    use super::max_order;

    #[test]
    fn max_order_ranks_abilities_by_when_they_finish() {
        // W maxed at 9, Q at 13, E unfinished when the game ends.
        let order = [1, 0, 2, 1, 1, 3, 1, 0, 1, 0, 3, 0, 0, 2, 2];
        assert_eq!(max_order(&order), "Max W, then Q, then E");
        assert_eq!(max_order(&[0, 2, 2]), "Max E, then Q, then W");
    }
}
