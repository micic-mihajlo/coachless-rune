//! Two builds side by side. Rows where they agree fade back so the differences stand out.

use rune::{El, GridTrack, col, el, row, text};

use super::parts::{Ctx, describe};
use super::theme::{games, panel, tier_mark, ty, wpa, wpa_color};
use super::Pinned;
use crate::coachless::{BuildReport, RecommendedBuild, Role, Slot, Stat};

struct Side<'a> {
    champion: &'a str,
    key: &'a str,
    role: Role,
    patch: &'a str,
    build: &'a RecommendedBuild,
}

pub fn view(c: &Ctx, report: &BuildReport, build: &RecommendedBuild, pinned: &Pinned) -> El {
    let a = Side {
        champion: &report.champion,
        key: &report.champion_key,
        role: report.role,
        patch: &report.patch,
        build,
    };
    let b = Side {
        champion: &pinned.champion,
        key: &pinned.champion_key,
        role: pinned.role,
        patch: &pinned.patch,
        build: &pinned.build,
    };
    let p = &c.p;
    let mut out = panel(p).child(line(c, None, header(c, &a, "On screen"), header(c, &b, "Pinned"), true));

    let edge = a.build.winrate - b.build.winrate;
    let rate = |side: &Side, ahead: bool| {
        row()
            .items_baseline()
            .gap(8.0)
            .child(
                text(format!("{:.2}%", side.build.winrate))
                    .font(ty::HEADING)
                    .color(if ahead { p.good } else { p.text }),
            )
            .child(text(format!("{} games", games(side.build.games))).font(ty::NUM_SMALL).color(p.faint))
    };
    out = out.child(line(c, Some("Win rate"), rate(&a, edge > 0.0), rate(&b, edge < 0.0), edge != 0.0));

    let keystone = |side: &Side| {
        let stat = side.build.rune_stat(side.build.keystone_id);
        result(c, c.rune(&side.build.keystone_icon, &side.build.keystone, 32.0), &side.build.keystone, stat)
    };
    out = out.child(line(
        c,
        Some("Keystone"),
        keystone(&a),
        keystone(&b),
        a.build.keystone_id != b.build.keystone_id,
    ));
    let runes = |side: &Side| {
        row().gap(6.0).children(side.build.runes.iter().skip(1).filter_map(|&id| {
            let dd = c.s.dd.as_ref()?;
            let name = dd.rune_name(id);
            let tip = side.build.rune_stat(id).map_or_else(|| name.clone(), describe);
            Some(c.rune(&dd.rune_icon(id), &name, 28.0).help(tip))
        }))
    };
    out = out.child(line(c, Some("Runes"), runes(&a), runes(&b), a.build.runes[1..] != b.build.runes[1..]));

    for slot in Slot::PATH {
        let lead = |side: &Side| side.build.slot(slot).and_then(|s| s.items.first()).cloned();
        let (left, right) = (lead(&a), lead(&b));
        if left.is_none() && right.is_none() {
            continue;
        }
        let differs = left.as_ref().map(|s| s.id) != right.as_ref().map(|s| s.id);
        let cell = |stat: Option<Stat>| match stat {
            Some(stat) => result(c, c.item(stat.id, &stat.name, 32.0), &stat.name, Some(&stat)),
            None => text("No clear pick").font(ty::LABEL).color(p.faint),
        };
        out = out.child(line(c, Some(slot.label()), cell(left), cell(right), differs));
    }
    out
}

fn line(c: &Ctx, label: Option<&str>, a: El, b: El, differs: bool) -> El {
    let fade = if differs { 1.0 } else { 0.42 };
    let row = el()
        .w_full()
        .min_h(52.0)
        .py(8.0)
        .gap(20.0)
        .grid_columns(&[GridTrack::fixed(112.0), GridTrack::fr(1.0), GridTrack::fr(1.0)])
        .items_center()
        .child(
            row().children(label.map(|l| text(l).font(ty::LABEL).color(c.p.muted))),
        )
        .child(el().opacity(fade).child(a))
        .child(el().opacity(fade).child(b));
    if label.is_some() {
        row.border_sides([1.0, 0.0, 0.0, 0.0], c.p.line)
    } else {
        row.pb(16.0)
    }
}

fn header(c: &Ctx, side: &Side, place: &str) -> El {
    let p = &c.p;
    row()
        .gap(12.0)
        .items_center()
        .child(c.portrait(side.key, side.champion, 44.0))
        .child(
            col()
                .gap(2.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(text(side.champion).font(ty::HEADING).color(p.text))
                        .child(tier_mark(&side.build.tier, p)),
                )
                .child(
                    text(format!("{place}, {} on {}", side.role.label().to_lowercase(), side.patch))
                        .font(ty::LABEL)
                        .color(p.muted),
                ),
        )
}

fn result(c: &Ctx, icon: El, name: &str, stat: Option<&Stat>) -> El {
    let p = &c.p;
    row()
        .gap(10.0)
        .items_center()
        .child(icon)
        .child(text(name).font(ty::BODY).color(p.text).truncate().shrink())
        .children(stat.map(|s| text(wpa(s.wpa)).font(ty::NUM).color(wpa_color(s.wpa, p))))
}
