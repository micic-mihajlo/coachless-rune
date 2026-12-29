//! Two builds side by side. Rows where they agree fade back, and where they differ the stronger
//! choice is lit.

use rune::{El, GridTrack, col, el, row, text};

use super::Pinned;
use super::builds::{WPA_HINT, share};
use super::parts::{Ctx, describe};
use super::theme::{
    STEP, games_stat, table_body, table_head, tier_mark, ty, winrate_color, winrate_signal, wpa_stat,
};
use crate::coachless::{BuildReport, RecommendedBuild, Role, Slot, Stat};

const LABEL_W: f32 = 100.0;
/// A number and the signal under it.
const STAT_W: f32 = 52.0;
/// Space between a build's content and the edge of its highlight.
const CELL_PAD: f32 = 12.0;
/// For whatever both builds share.
const SHARED: f32 = 0.42;

struct Side<'a> {
    champion: &'a str,
    key: &'a str,
    role: Role,
    patch: &'a str,
    build: &'a RecommendedBuild,
}

struct Line {
    label: &'static str,
    cells: [El; 2],
    differs: bool,
    /// The side with the better number, where there is one.
    ahead: Option<usize>,
}

pub fn view(c: &Ctx, report: &BuildReport, build: &RecommendedBuild, pinned: &Pinned) -> El {
    let p = &c.p;
    let sides = [
        Side {
            champion: &report.champion,
            key: &report.champion_key,
            role: report.role,
            patch: &report.patch,
            build,
        },
        Side {
            champion: &pinned.champion,
            key: &pinned.champion_key,
            role: pinned.role,
            patch: &pinned.patch,
            build: &pinned.build,
        },
    ];
    let lines = lines(c, [build, &pinned.build]);

    let summary = match lines.iter().filter(|l| l.differs).count() {
        0 => "Same choices".into(),
        1 => "1 difference".into(),
        n => format!("{n} differences"),
    };
    let [a, b] = &sides;
    let label = |label: &str| text(label).font(ty::SMALL).color(p.muted);
    let captions = || {
        columns()
            .px(CELL_PAD)
            .child(label("Choice"))
            .child(right(label("WPA")))
            .child(right(label("Games")))
    };
    let head = col()
        .w_full()
        .child(
            grid(c)
                .pt(16.0)
                .pb(14.0)
                .child(text(summary).font(ty::LABEL_STRONG).color(p.text).wrap())
                .child(cell(identity(c, a, "On screen")))
                .child(cell(identity(c, b, "Pinned"))),
        )
        .child(grid(c).h(30.0).child(el()).child(captions()).child(captions()));

    // The first row holds the builds' own results, which always have something to compare.
    let rates = [build.winrate, pinned.build.winrate];
    let result = Line {
        label: "Win rate",
        cells: [build, &pinned.build].map(|b| winrate(c, b)),
        differs: true,
        ahead: ahead(rates.map(Some)),
    };
    let rows = std::iter::once(result).chain(lines).enumerate().map(|(i, line)| {
        let [left, right] = line.cells;
        let place = |side: usize, content: El| {
            let cell = cell(content);
            if !line.differs {
                cell.opacity(SHARED)
            } else if line.ahead == Some(side) {
                cell.fill(p.good.alpha(0.06)).border(1.0, p.good.alpha(0.28))
            } else {
                cell
            }
        };
        grid(c)
            .py(4.0)
            .border_sides([if i == 0 { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0], p.rule)
            .child(text(line.label).font(ty::BODY).color(if line.differs { p.muted } else { p.faint }))
            .child(place(0, left))
            .child(place(1, right))
    });
    col()
        .w_full()
        .gap(12.0)
        .child(col().w_full().child(table_head(head, p)).child(table_body(p).children(rows)))
        .child(text(WPA_HINT).font(ty::SMALL).color(p.faint).wrap())
}

fn lines(c: &Ctx, builds: [&RecommendedBuild; 2]) -> Vec<Line> {
    let keystones = builds.map(|b| b.rune_stat(b.keystone_id));
    let mut lines = vec![Line {
        label: "Keystone",
        cells: builds.map(|b| {
            let icon = c.rune(&b.keystone_icon, &b.keystone, 34.0);
            pick(c, icon, &b.keystone, b.rune_stat(b.keystone_id))
        }),
        differs: builds[0].keystone_id != builds[1].keystone_id,
        ahead: ahead(keystones.map(|s| s?.wpa)),
    }];
    let minor = builds.map(|b| b.runes.get(1..).unwrap_or_default());
    lines.push(Line {
        label: "Runes",
        cells: [
            runes(c, builds[0], minor[0], |_, id| minor[1].contains(&id)),
            runes(c, builds[1], minor[1], |_, id| minor[0].contains(&id)),
        ],
        differs: minor[0].iter().any(|id| !minor[1].contains(id)) || minor[1].iter().any(|id| !minor[0].contains(id)),
        ahead: None,
    });
    // The same shard can be taken in two rows, so shards are compared row by row.
    let shards = builds.map(|b| b.shards.as_slice());
    lines.push(Line {
        label: "Shards",
        cells: [
            runes(c, builds[0], shards[0], |i, id| shards[1].get(i) == Some(&id)),
            runes(c, builds[1], shards[1], |i, id| shards[0].get(i) == Some(&id)),
        ],
        differs: shards[0] != shards[1],
        ahead: None,
    });
    for slot in Slot::PATH {
        let leads = builds.map(|b| b.slot(slot).and_then(|s| s.items.first()));
        if leads.iter().all(Option::is_none) {
            continue;
        }
        lines.push(Line {
            label: slot.label(),
            cells: leads.map(|lead| match lead {
                Some(stat) => pick(c, c.item(stat.id, &stat.name, 34.0), &stat.name, Some(stat)),
                None => text("No clear pick").font(ty::BODY).color(c.p.faint),
            }),
            differs: leads[0].map(|s| s.id) != leads[1].map(|s| s.id),
            ahead: ahead(leads.map(|s| s?.wpa)),
        });
    }
    lines
}

/// Which of two numbers is better, once they look different on screen.
fn ahead([a, b]: [Option<f64>; 2]) -> Option<usize> {
    let edge = a? - b?;
    (edge.abs() >= 0.01).then_some(usize::from(edge < 0.0))
}

/// A label, then the two builds at exactly the same width.
fn grid(c: &Ctx) -> El {
    el().w_full()
        .px(16.0)
        .grid_columns(&[GridTrack::fixed(LABEL_W), share(), share()])
        .gaps(0.0, if c.compact() { 8.0 } else { 20.0 })
        .items_center()
}

/// One build's half of a row.
fn cell(content: El) -> El {
    row().w_full().min_w(0.0).min_h(48.0).px(CELL_PAD).items_center().radius(12.0).child(content)
}

/// The columns inside one build: the choice, its WPA and its games.
fn columns() -> El {
    el().w_full()
        .min_w(0.0)
        .grid_columns(&[share(), GridTrack::fixed(STAT_W), GridTrack::fixed(STAT_W)])
        .gap(12.0)
        .items_center()
}

fn right(content: El) -> El {
    row().w_full().justify_end().child(content)
}

fn identity(c: &Ctx, side: &Side, place: &str) -> El {
    let p = &c.p;
    let detail = format!("{place}, {} on {}", side.role.label().to_lowercase(), side.patch);
    row()
        .w_full()
        .min_w(0.0)
        .gap(12.0)
        .items_center()
        .child(c.portrait(side.key, side.champion, 48.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(text(side.champion).font(ty::HEADING).color(p.text).truncate())
                        .child(tier_mark(&side.build.tier, p)),
                )
                .child(text(&detail).font(ty::SMALL).color(p.faint).truncate().help_when_truncated(&detail)),
        )
}

fn winrate(c: &Ctx, build: &RecommendedBuild) -> El {
    let p = &c.p;
    let rate = build.winrate;
    columns()
        .child(
            col()
                .gap(4.0)
                .child(text(format!("{rate:.1}%")).font(ty::NUM).color(winrate_color(rate, p)))
                .child(winrate_signal(rate, STEP, p)),
        )
        .child(el())
        .child(right(games_stat(build.games, p)))
}

fn pick(c: &Ctx, icon: El, name: &str, stat: Option<&Stat>) -> El {
    let p = &c.p;
    columns()
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(12.0)
                .items_center()
                .child(icon)
                .child(text(name).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(name)),
        )
        .child(right(wpa_stat(stat.and_then(|s| s.wpa), p)))
        .child(right(games_stat(stat.map_or(0, |s| s.games), p)))
}

/// Minor runes or shards as icons. The ones both builds take fade, leaving the swaps lit.
fn runes(c: &Ctx, build: &RecommendedBuild, ids: &[i64], shared: impl Fn(usize, i64) -> bool) -> El {
    let all_shared = ids.iter().enumerate().all(|(i, &id)| shared(i, id));
    row().gap(10.0).children(ids.iter().enumerate().filter_map(|(i, &id)| {
        let dd = c.s.dd.as_ref()?;
        let name = dd.rune_name(id);
        let tip = build.rune_stat(id).map_or_else(|| name.clone(), describe);
        // When everything matches, the whole row is already faded.
        let fade = if shared(i, id) && !all_shared { SHARED } else { 1.0 };
        Some(c.rune(&dd.rune_icon(id), &name, 28.0).opacity(fade).help(tip))
    }))
}

#[cfg(test)]
mod tests {
    use super::ahead;

    #[test]
    fn the_better_side_needs_a_number_on_both_and_a_visible_gap() {
        assert_eq!(ahead([Some(1.2), Some(0.3)]), Some(0));
        assert_eq!(ahead([Some(-0.4), Some(0.3)]), Some(1));
        assert_eq!(ahead([Some(0.301), Some(0.303)]), None);
        assert_eq!(ahead([Some(1.2), None]), None);
    }
}
