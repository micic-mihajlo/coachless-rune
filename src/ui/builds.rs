//! Builds: champion hero, build path, rune page, spells, skill order, and every slot by WPA.

use rune::{Align, Color, El, GridTrack, col, el, row, text};

use super::chrome::{TITLEBAR_H, unlock_button};
use super::compare;
use super::parts::{Ctx, describe, ringed};
use super::theme::{
    button, empty_state, games, heading, icon_button, notice, panel, pressable, primary_button,
    selection_pill, ty, wpa, wpa_color,
};
use super::{
    Load, PickerMode, State, import, open_picker, request_builds, select_build, set_matchup,
    set_role, toggle_compare,
};
use crate::assets::{icons, role_icon_el, ui_icon_el};
use crate::coachless::{
    BuildReport, Pro, RecommendedBuild, Role, SHARD_ROWS, Slot, SlotItems, Stat, shard_icon,
};

const ALTERNATIVES: usize = 4;
const SKILLS: [&str; 4] = ["Q", "W", "E", "R"];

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
    let page = col().w_full().pb(48.0).child(c.wash([0.72, 0.0], 0.15)).child(hero(c));
    let body = match s.shown_report() {
        _ if s.build_error.is_some() => {
            let message = s.build_error.as_deref().unwrap_or_default();
            let retry = button("retry", Some(&icons::REFRESH), "Try again", &c.p, request_builds);
            empty_state("Couldn't load this build", message, Some(retry), &c.p)
        }
        Some(report) => report_body(c, report),
        None => empty_state("Loading builds", "Fetching live win probability data from Coachless.", None, &c.p),
    };
    page.child(c.page(body))
}

fn hero(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let h = if c.h < 760.0 { 262.0 } else { 312.0 };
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
    let controls = row()
        .gap(10.0)
        .items_center()
        .child(c.role_control("role", &Role::ALL_PLAYABLE, s.role, set_role))
        .child(matchup_control(c));

    let left = col()
        .gap(14.0)
        .shrink()
        .child(
            col()
                .items_start()
                .gap(3.0)
                .child(name)
                .child(text(title).font(ty::BODY).color(p.muted)),
        )
        .child(controls);
    let content = row()
        .w_full()
        .h_full()
        .pt(TITLEBAR_H)
        .pb(22.0)
        .items_end()
        .justify_between()
        .gap(24.0)
        .child(left.key("identity"))
        .children(s.shown_report().zip(s.build()).map(|(r, b)| score(c, r, b).key("score")));
    el().key("hero")
        .w_full()
        .h(h)
        .child(c.splash(&s.champ_key, h + 150.0, 1.0))
        .child(c.page(content.h_full()).h_full())
}

fn score(c: &Ctx, report: &BuildReport, b: &RecommendedBuild) -> El {
    let p = &c.p;
    let loading = c.s.build_load == Load::Loading;
    col()
        .items_end()
        .gap(5.0)
        .opacity(if loading { 0.45 } else { 1.0 })
        .child(
            row()
                .items_center()
                .gap(12.0)
                .child(
                    el().h(26.0)
                        .px(10.0)
                        .radius(8.0)
                        .center()
                        .fill(p.bg.alpha(0.5))
                        .backdrop_blur(12.0)
                        .child(text(format!("{} tier", b.tier)).font(ty::LABEL_STRONG).color(p.text)),
                )
                .child(text(format!("{:.1}%", b.winrate)).font(ty::FIGURE).color(p.text)),
        )
        .child(
            text(if b.most_popular {
                format!("Win rate over {} games, the most played build", games(b.games))
            } else {
                format!("Win rate over {} games", games(b.games))
            })
                .font(ty::LABEL)
                .color(p.text.alpha(0.82)),
        )
        .child(
            text(format!("{}, patch {}", report.rank, report.patch))
                .font(ty::LABEL)
                .color(p.muted),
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
        .radius(11.0)
        .fill(Color::srgba(0xFFFFFF0D));
    if set {
        chip = chip
            .child(c.portrait(&s.vs_key, &s.vs_name, 26.0))
            .child(text(format!("vs {}", s.vs_name)).font(ty::LABEL_STRONG).color(p.text));
    } else {
        chip = chip
            .child(ui_icon_el(&icons::SWORDS, 14.0, p.muted))
            .child(text("Add matchup").font(ty::LABEL_STRONG).color(p.muted));
    }
    row()
        .items_center()
        .gap(4.0)
        .child(pressable(chip, p, |s: &mut State| open_picker(s, PickerMode::Matchup)))
        .children(set.then(|| {
            icon_button("clear-matchup", &icons::CLOSE, "Clear matchup", p, |s: &mut State| {
                set_matchup(s, "", "");
            })
        }))
}

/// Everything below the hero. Champ select shows the same body under its draft.
pub fn report_body(c: &Ctx, report: &BuildReport) -> El {
    let p = &c.p;
    let mut out = col()
        .key("report")
        .w_full()
        .gap(16.0)
        .opacity(if c.s.build_load == Load::Loading { 0.5 } else { 1.0 });
    if let Some(note) = &report.note {
        out = out.child(notice(note, None, p).key("note"));
    }
    let Some(build) = c.s.build() else {
        return out.child(no_builds(c, report));
    };
    out = out.child(toolbar(c, report).key("toolbar"));
    if let (Some(vs), Some(matchup)) = (&report.vs, &report.matchup) {
        let champion = &report.champion;
        // Coachless has no per-matchup recommended builds, so say which numbers are which.
        let (message, action) = if *matchup == Pro::Ready(()) {
            (
                format!("Skill order and the slot table are against {vs}. The build and runes are {champion}'s overall."),
                None,
            )
        } else {
            (
                format!("Matchup data needs Coachless Pro. These are {champion}'s numbers against everyone, not just {vs}."),
                Some(unlock_button(c, "unlock-matchup")),
            )
        };
        out = out.child(notice(&message, action, p).key("matchup-notice"));
    }
    if let Some(pinned) = c.s.comparison() {
        return out.child(compare::view(c, report, build, pinned).key("compare-panel"));
    }
    let left = col()
        .gap(16.0)
        .child(path_panel(c, build))
        .child(spells_panel(c, report))
        .child(skills_panel(c, &report.skills));
    out.child(
        el().key("columns")
            .w_full()
            .grid_columns(&[GridTrack::minmax(GridTrack::fixed(0.0), GridTrack::fr(1.0)), GridTrack::fixed(360.0)])
            .gap(16.0)
            .items_start()
            .child(left)
            .child(runes_panel(c, build)),
    )
    .children((!report.slots.is_empty()).then(|| slots_section(c, report).key("slots")))
}

fn toolbar(c: &Ctx, report: &BuildReport) -> El {
    let (s, p) = (c.s, &c.p);
    let current = s.build_index.min(report.builds.len().saturating_sub(1));
    let builds = row().flex_wrap().gap(6.0).shrink().children(report.builds.iter().enumerate().map(|(i, b)| {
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
                    ),
            )
    }));
    let importing = s.importing;
    let actions = row()
        .gap(8.0)
        .items_center()
        .child(button(
            "compare",
            Some(if s.comparing { &icons::CLOSE } else { &icons::COLUMNS }),
            if s.comparing { "Stop comparing" } else { "Compare" },
            p,
            toggle_compare,
        ))
        .child(
            primary_button(
                "import",
                Some(&icons::DOWNLOAD),
                if importing { "Importing" } else { "Import to League" },
                p,
                import,
            )
            .disabled(importing || s.build_load == Load::Loading),
        );
    row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(16.0)
        .child(builds)
        .child(actions)
}

fn path_panel(c: &Ctx, b: &RecommendedBuild) -> El {
    const LEAD: f32 = 52.0;
    let p = &c.p;
    let n = b.path.len().max(1);
    // The rail runs from the centre of the first step to the centre of the last.
    let inset = 0.5 / n as f32;
    let rail = el()
        .pin(Some(0.0), Some(29.0 + (LEAD + 8.0) / 2.0 - 1.0), Some(0.0), None)
        .h(2.0)
        .child(
            el().pin_frac(Some(inset), Some(0.0), Some(inset), None)
                .h(2.0)
                .fill(Color::srgba(0xFFFFFF1C)),
        );
    let steps = el()
        .w_full()
        .equal_columns(n)
        .child(rail)
        .children(b.path.iter().map(|slot| step(c, slot, LEAD)));
    let mut early = row().items_center().gap(8.0);
    for stat in b.consumables.iter().chain(&b.early).take(9) {
        early = early.child(c.item_stat(stat, 28.0));
    }
    let mut out = panel(p)
        .gap(18.0)
        .child(
            row()
                .w_full()
                .items_baseline()
                .justify_between()
                .child(heading("Build path", p))
                .child(text("Win probability added, and games").font(ty::LABEL).color(p.faint)),
        )
        .child(steps);
    if !b.consumables.is_empty() || !b.early.is_empty() {
        out = out.child(
            row()
                .w_full()
                .pt(16.0)
                .items_center()
                .gap(14.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
                .child(text("Along the way").font(ty::LABEL).color(p.muted))
                .child(early),
        );
    }
    out
}

fn step(c: &Ctx, slot: &SlotItems, size: f32) -> El {
    let p = &c.p;
    let mut items = slot.items.iter();
    let Some(lead) = items.next() else {
        return el();
    };
    let core = matches!(slot.slot, Slot::First | Slot::Second);
    // An opaque ring keeps the rail from showing through the gap around the icon.
    let icon = ringed(c.item(lead.id, &lead.name, size), size, size * 0.24, if core { p.tint } else { p.panel })
        .fill(p.panel)
        .help(describe(lead));
    let alternatives = col().w_full().gap(6.0).pt(10.0).items_center().children(
        items.take(ALTERNATIVES).map(|stat| {
            row()
                .gap(7.0)
                .items_center()
                .help(describe(stat))
                .child(c.item(stat.id, &stat.name, 26.0))
                .child(
                    el().w(38.0)
                        .child(text(wpa(stat.wpa)).font(ty::NUM_SMALL).color(wpa_color(stat.wpa, p))),
                )
        }),
    );
    col()
        .items_center()
        .px(4.0)
        .child(
            el().h(19.0)
                .child(text(slot.slot.label()).font(ty::LABEL).color(p.muted).truncate()),
        )
        .child(el().pt(10.0).child(icon))
        .child(
            row().w_full().h(38.0).pt(8.0).justify_center().child(
                text(&lead.name)
                    .font(ty::SMALL.lh(14.0))
                    .color(p.text)
                    .align(Align::Center)
                    .wrap()
                    .max_lines(2)
                    .shrink(),
            ),
        )
        .child(
            row()
                .pt(7.0)
                .gap(6.0)
                .items_center()
                .child(text(wpa(lead.wpa)).font(ty::NUM).color(wpa_color(lead.wpa, p)))
                .child(text(games(lead.games)).font(ty::NUM_SMALL).color(p.faint)),
        )
        .child(alternatives)
}

fn runes_panel(c: &Ctx, b: &RecommendedBuild) -> El {
    let p = &c.p;
    let mut out = panel(p).gap(16.0);
    let Some(dd) = &c.s.dd else { return out };
    for (tree_id, primary) in [(b.primary_tree, true), (b.secondary_tree, false)] {
        let Some(tree) = dd.tree(tree_id) else { continue };
        let mut rows = col().w_full().gap(if primary { 8.0 } else { 6.0 });
        for (i, runes) in tree.rows.iter().enumerate() {
            if i == 0 && !primary {
                continue;
            }
            let size = if i == 0 { 38.0 } else { 30.0 };
            let options = runes.iter().map(|r| {
                let icon = c.rune(&r.icon, &r.name, size);
                (r.id, icon, b.rune_stat(r.id).cloned().unwrap_or_else(|| unscored(r.id, &r.name)))
            });
            rows = rows.child(choice_row(c, options, &b.runes, size));
        }
        out = out
            .child(
                row()
                    .items_center()
                    .gap(8.0)
                    .child(c.rune(&tree.icon, &tree.name, 20.0))
                    .child(heading(&tree.name, p)),
            )
            .child(rows);
    }
    let mut shards = col()
        .w_full()
        .pt(14.0)
        .gap(6.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.line);
    for (i, ids) in SHARD_ROWS.iter().enumerate() {
        let picked = b.shards.get(i).copied();
        let options = ids.iter().map(|&id| {
            let name = dd.rune_name(id);
            let stat = b
                .shard_stats
                .get(i)
                .and_then(|r| r.iter().find(|s| s.id == id).cloned())
                .unwrap_or_else(|| unscored(id, &name));
            (id, c.rune(shard_icon(id).unwrap_or_default(), &name, 22.0), stat)
        });
        shards = shards.child(choice_row(c, options, picked.as_slice(), 22.0));
    }
    out.child(shards)
}

fn unscored(id: i64, name: &str) -> Stat {
    Stat { id, name: name.into(), wpa: None, games: 0 }
}

/// One row of the rune page: every option, the chosen one lit, and its result on the right.
fn choice_row(
    c: &Ctx,
    options: impl Iterator<Item = (i64, El, Stat)>,
    picked: &[i64],
    size: f32,
) -> El {
    let p = &c.p;
    // Wide enough for the trees with four keystones, so every row's text lines up.
    let mut icons = row().gap(if size > 30.0 { 3.0 } else { 6.0 }).items_center().w(186.0).shrink_by(0.0);
    let mut chosen = None;
    for (id, icon, stat) in options {
        let on = picked.contains(&id);
        let cell = el()
            .size(size + 6.0, size + 6.0)
            .radius(size)
            .center()
            .help(describe(&stat));
        icons = icons.child(if on {
            chosen = Some(stat);
            cell.fill(p.raised).border(1.5, p.tint).child(icon)
        } else {
            cell.child(icon.grayscale(1.0).opacity(0.42))
        });
    }
    row().w_full().gap(10.0).items_center().child(icons).children(chosen.map(|stat| {
        col()
            .grow(1.0)
            .shrink()
            .gap(1.0)
            .child(text(&stat.name).font(ty::LABEL).color(p.text).truncate())
            .children(stat.wpa.map(|_| {
                text(format!("{} in {}", wpa(stat.wpa), games(stat.games)))
                    .font(ty::NUM_SMALL)
                    .color(wpa_color(stat.wpa, p))
            }))
    }))
}

fn spells_panel(c: &Ctx, report: &BuildReport) -> El {
    let p = &c.p;
    let duos = report.spell_duos.iter().take(3).map(|d| {
        row()
            .gap(10.0)
            .items_center()
            .child(row().gap(4.0).children(
                d.spell_keys.iter().zip(&d.spells).map(|(key, name)| c.spell(key, name, 32.0)),
            ))
            .child(
                col()
                    .gap(1.0)
                    .child(text(wpa(d.wpa)).font(ty::NUM).color(wpa_color(d.wpa, p)))
                    .child(text(games(d.games)).font(ty::NUM_SMALL).color(p.faint)),
            )
    });
    panel(p)
        .py(16.0)
        .child(
            row()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(28.0)
                .child(heading("Summoner spells", p))
                .children(duos),
        )
}

fn skills_panel(c: &Ctx, skills: &Pro<Vec<u8>>) -> El {
    let p = &c.p;
    let message = |body: &str, action: Option<El>| {
        panel(p).py(14.0).child(
            row()
                .w_full()
                .items_center()
                .gap(20.0)
                .child(heading("Skill order", p))
                .child(text(body).font(ty::LABEL).color(p.muted).wrap().grow(1.0).shrink())
                .children(action),
        )
    };
    let order = match skills {
        Pro::Ready(order) => order,
        Pro::Locked => return message("Included with Coachless Pro.", Some(unlock_button(c, "unlock-skills"))),
        Pro::Failed(why) => return message(why, None),
    };
    let grid = col().w_full().gap(4.0).children((0..4_u8).map(|skill| {
        let on_color = if skill == 3 { p.tint } else { p.text };
        row()
            .w_full()
            .gap(4.0)
            .items_center()
            .child(el().w(20.0).child(text(SKILLS[usize::from(skill)]).font(ty::LABEL_STRONG).color(p.muted)))
            .children(order.iter().enumerate().map(|(level, &taken)| {
                let on = taken == skill;
                let cell = el()
                    .grow(1.0)
                    .h(22.0)
                    .radius(6.0)
                    .center()
                    .fill(if on { on_color } else { Color::srgba(0xFFFFFF08) });
                if on {
                    cell.child(text((level + 1).to_string()).font(ty::NUM_SMALL).color(p.ink))
                } else {
                    cell
                }
            }))
    }));
    panel(p)
        .gap(14.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(heading("Skill order", p))
                .child(text(max_order(order)).font(ty::LABEL).color(p.muted)),
        )
        .child(grid)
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

fn slots_section(c: &Ctx, report: &BuildReport) -> El {
    let p = &c.p;
    let context = match (&report.vs, &report.matchup) {
        (Some(vs), Some(Pro::Ready(()))) => format!("{} against {vs}", report.champion),
        _ => format!("Across every {} build", report.champion),
    };
    let tables = report.slots.iter().filter(|s| s.slot != Slot::Starter).map(|slot| {
        col()
            .gap(4.0)
            .child(
                el().pb(6.0)
                    .child(text(slot.slot.label()).font(ty::LABEL_STRONG).color(p.muted)),
            )
            .children(slot.items.iter().take(7).map(|stat| {
                row()
                    .w_full()
                    .h(34.0)
                    .gap(9.0)
                    .items_center()
                    .child(c.item(stat.id, &stat.name, 26.0))
                    .child(
                        text(&stat.name)
                            .font(ty::LABEL)
                            .color(p.text)
                            .truncate()
                            .help_when_truncated(&stat.name)
                            .grow(1.0)
                            .shrink(),
                    )
                    .child(text(wpa(stat.wpa)).font(ty::NUM_SMALL).color(wpa_color(stat.wpa, p)))
                    .child(
                        row()
                            .w(36.0)
                            .justify_end()
                            .child(text(games(stat.games)).font(ty::NUM_SMALL).color(p.faint)),
                    )
            }))
    });
    panel(p)
        .gap(18.0)
        .child(
            row()
                .w_full()
                .items_baseline()
                .justify_between()
                .child(heading("Every slot by WPA", p))
                .child(text(context).font(ty::LABEL).color(p.muted)),
        )
        .child(
            el().w_full()
                .equal_columns(if c.compact() { 3 } else { 5 })
                .gaps(26.0, 28.0)
                .items_start()
                .children(tables),
        )
}

fn no_builds(c: &Ctx, report: &BuildReport) -> El {
    let p = &c.p;
    let title = format!("Not enough {} {} games", report.champion, report.role.label().to_lowercase());
    if report.available_roles.is_empty() {
        return empty_state(&title, "Try an older patch, or widen the rank to All Ranks.", None, p);
    }
    let roles = row().gap(8.0).children(report.available_roles.iter().map(|r| {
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
