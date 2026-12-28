//! Two builds side by side. Rows where they agree fade back so the differences stand out.

use rune::{El, GridTrack, col, el, row, text};

use super::Pinned;
use super::builds::{GAMES_W, WPA_HINT, WPA_W, caption, figure, sample, share};
use super::parts::{Ctx, describe};
use super::theme::{games, panel, tier_mark, ty, wpa, wpa_color};
use crate::coachless::{BuildReport, RecommendedBuild, Role, Slot, Stat};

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
    let builds = [build, &pinned.build];

    let mut lines = vec![Line {
        label: "Keystone",
        cells: builds.map(|b| {
            let icon = c.rune(&b.keystone_icon, &b.keystone, 32.0);
            pick(c, icon, &b.keystone, b.rune_stat(b.keystone_id))
        }),
        differs: build.keystone_id != pinned.build.keystone_id,
    }];
    let minor = builds.map(|b| b.runes.get(1..).unwrap_or_default());
    lines.push(Line {
        label: "Runes",
        cells: [
            runes(c, build, minor[0], |_, id| minor[1].contains(&id)),
            runes(c, &pinned.build, minor[1], |_, id| minor[0].contains(&id)),
        ],
        differs: minor[0].iter().any(|id| !minor[1].contains(id)) || minor[1].iter().any(|id| !minor[0].contains(id)),
    });
    // The same shard can be taken in two rows, so shards are compared row by row.
    let shards = builds.map(|b| b.shards.as_slice());
    lines.push(Line {
        label: "Stat shards",
        cells: [
            runes(c, build, shards[0], |i, id| shards[1].get(i) == Some(&id)),
            runes(c, &pinned.build, shards[1], |i, id| shards[0].get(i) == Some(&id)),
        ],
        differs: shards[0] != shards[1],
    });
    for slot in Slot::PATH {
        let leads = builds.map(|b| b.slot(slot).and_then(|s| s.items.first()));
        if leads.iter().all(Option::is_none) {
            continue;
        }
        lines.push(Line {
            label: slot.label(),
            cells: leads.map(|lead| match lead {
                Some(stat) => pick(c, c.item(stat.id, &stat.name, 32.0), &stat.name, Some(stat)),
                None => text("No clear pick").font(ty::LABEL).color(p.faint),
            }),
            differs: leads[0].map(|s| s.id) != leads[1].map(|s| s.id),
        });
    }

    let count = lines.iter().filter(|l| l.differs).count();
    let summary = match count {
        0 => "Same choices".into(),
        1 => "1 difference".into(),
        n => format!("{n} differences"),
    };
    let edge = build.winrate - pinned.build.winrate;
    let [a, b] = &sides;
    let mut out = panel(p)
        .child(
            grid(c)
                .pb(16.0)
                .child(text(summary).font(ty::LABEL_STRONG).color(p.text))
                .child(header(c, a, "On screen"))
                .child(header(c, b, "Pinned")),
        )
        .child(
            grid(c)
                .min_h(56.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
                .child(text("Win rate").font(ty::LABEL).color(p.text))
                .child(winrate(c, build, edge > 0.0))
                .child(winrate(c, &pinned.build, edge < 0.0)),
        );
    for line in lines {
        let [left, right] = line.cells;
        let fade = if line.differs { 1.0 } else { 0.42 };
        let cell = |content: El| row().w_full().min_w(0.0).items_center().opacity(fade).child(content);
        out = out.child(
            grid(c)
                .min_h(52.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
                .child(text(line.label).font(ty::LABEL).color(if line.differs { p.text } else { p.faint }))
                .child(cell(left))
                .child(cell(right)),
        );
    }
    out.child(
        row()
            .w_full()
            .pt(16.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
            .child(text(WPA_HINT).font(ty::LABEL).color(p.muted).wrap().shrink()),
    )
}

/// A label, then the two builds at exactly the same width.
fn grid(c: &Ctx) -> El {
    el().w_full()
        .grid_columns(&[GridTrack::fixed(100.0), share(), share()])
        .gaps(0.0, if c.compact() { 28.0 } else { 48.0 })
        .items_center()
}

/// The columns inside one build: the choice, its WPA and its games.
fn columns() -> El {
    el().w_full()
        .min_w(0.0)
        .grid_columns(&[share(), GridTrack::fixed(WPA_W), GridTrack::fixed(GAMES_W)])
        .gap(10.0)
        .items_center()
}

fn header(c: &Ctx, side: &Side, place: &str) -> El {
    let p = &c.p;
    let detail = format!("{place}, {} on {}", side.role.label().to_lowercase(), side.patch);
    let identity = row()
        .w_full()
        .min_w(0.0)
        .gap(12.0)
        .items_center()
        .child(c.portrait(side.key, side.champion, 44.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(text(side.champion).font(ty::HEADING).color(p.text).truncate())
                        .child(tier_mark(&side.build.tier, p)),
                )
                .child(text(&detail).font(ty::LABEL).color(p.muted).truncate().help_when_truncated(&detail)),
        );
    columns()
        .items_end()
        .child(identity)
        .child(figure(caption(c, "WPA")))
        .child(figure(caption(c, "Games")))
}

fn winrate(c: &Ctx, build: &RecommendedBuild, ahead: bool) -> El {
    let p = &c.p;
    columns()
        .child(
            text(format!("{:.2}%", build.winrate))
                .font(ty::HEADING)
                .color(if ahead { p.good } else { p.text }),
        )
        .child(el())
        .child(figure(text(games(build.games)).font(ty::NUM_SMALL).color(p.faint)))
}

fn pick(c: &Ctx, icon: El, name: &str, stat: Option<&Stat>) -> El {
    let p = &c.p;
    let score = stat.and_then(|s| s.wpa);
    columns()
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(10.0)
                .items_center()
                .child(icon)
                .child(text(name).font(ty::BODY).color(p.text).truncate().help_when_truncated(name)),
        )
        .child(figure(text(wpa(score)).font(ty::NUM).color(wpa_color(score, p))))
        .child(sample(c, stat.map_or(0, |s| s.games)))
}

/// Minor runes or shards as icons. The ones both builds take fade, leaving the swaps lit.
fn runes(c: &Ctx, build: &RecommendedBuild, ids: &[i64], shared: impl Fn(usize, i64) -> bool) -> El {
    let all_shared = ids.iter().enumerate().all(|(i, &id)| shared(i, id));
    row().gap(8.0).children(ids.iter().enumerate().filter_map(|(i, &id)| {
        let dd = c.s.dd.as_ref()?;
        let name = dd.rune_name(id);
        let tip = build.rune_stat(id).map_or_else(|| name.clone(), describe);
        // When everything matches, the whole row is already faded.
        let fade = if shared(i, id) && !all_shared { 0.42 } else { 1.0 };
        Some(c.rune(&dd.rune_icon(id), &name, 26.0).opacity(fade).help(tip))
    }))
}
