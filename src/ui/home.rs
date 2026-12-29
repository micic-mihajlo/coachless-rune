//! Home: builds that win more than the popular ones, a draft in progress, and what is strong on
//! this patch.

use std::f32::consts::FRAC_PI_2;

use rune::{Align, Color, Curve, Easing, El, Tx, col, el, row, text};

use super::account::visit;
use super::chrome::filters_button;
use super::explore;
use super::parts::{Ctx, PAGE_TOP, card_text, shade, standing};
use super::theme::{
    STEP, STEP_SMALL, badge, empty_state, heading, pressable, primary_button, quiet_button, rate_color,
    rate_signal, stacked, table_body, table_head, ty, winrate_color, winrate_signal, wpa, wpa_color,
};
use super::{PickerMode, Section, State, Tab, TierSort, open_build_for, open_picker, open_tab};
use crate::assets::{icons, role_icon_el, ui_icon_el};
use crate::coachless::{DDragonData, Role, TierEntry};
use crate::explore::{Highlight, Kind, Pick};
use crate::lcu::DraftSlot;

/// Lane picks are for everyone, so they need more than a handful of specialists.
const MIN_LANE_PICK_RATE: f64 = 2.0;
const RARE_PICK_RATE: f64 = 2.5;
const MIN_RARE_GAMES: i64 = 10_000;
const LIST_ROWS: usize = 5;
const GAP: f32 = 16.0;
/// Content this wide has room for a third list.
const THREE_LISTS: f32 = 1240.0;

// The stack of cards, as coachless.gg turns it. All of it shrinks together on a short window.
const STACK_W: f32 = 980.0;
const DECISION_W: f32 = 360.0;
const CARD: [f32; 2] = [200.0, 364.0];
const CARD_STEP: f32 = 118.0;
/// Cards on each side of the front one. One more waits unseen, so it can fade in from its place.
const CARDS_SEEN: i64 = 2;
const FADE: Curve = Curve::tween(0.5, Easing::EASE);

pub fn view(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let patch = if !s.tier_list.is_empty() {
        patch(c)
    } else if let Some(error) = c.list_error() {
        empty_state("Couldn't load this patch", error, Some(c.retry_list()), p)
    } else if c.list_loading() {
        c.loading("Loading this patch", "Fetching win rates for every champion and role.")
    } else {
        empty_state("Not enough games yet", "Try an older patch or more ranks.", Some(filters_button(c)), p)
    };
    let cards = explore::highlights(s);
    let glow = s.dd.as_deref().zip(front(s)).map(|(dd, h)| c.glow(&dd.champ_key(h.champion), 660.0));
    let body = col()
        .w_full()
        .pt(PAGE_TOP + 8.0)
        .pb(36.0)
        .gap(48.0)
        .children(s.lcu.in_champ_select.then(|| live_draft(c)))
        .child(
            col()
                .key("hero")
                .w_full()
                .items_center()
                .gap(20.0)
                .child(headline(c))
                .child(search(c))
                .children((cards != Some(&[])).then(|| stack(c, cards.unwrap_or_default()).pt(8.0))),
        )
        .child(patch)
        .child(credits(c));
    col().w_full().children(glow).child(c.page(body))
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
            Some(c.portrait(key, &slot.champion_name, 32.0).help(&slot.champion_name))
        }))
    };
    let picked = |slots: &[DraftSlot]| slots.iter().any(|slot| slot.champion_id > 0);
    pressable(
        row()
            .key("live-draft")
            .w_full()
            .px(18.0)
            .py(12.0)
            .gap(14.0)
            .items_center()
            .radius(12.0)
            .fill(p.teal)
            .border(1.0, p.good),
        p,
        |s: &mut State| open_tab(s, Tab::ChampSelect),
    )
    .press_scale(0.99)
    .label(format!("Open champ select. {detail}"))
    .child(badge("Live", p))
    .child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(text("You're in champ select").font(ty::BODY_STRONG).color(p.text))
            .child(text(&detail).font(ty::LABEL).color(p.muted).truncate().help_when_truncated(&detail)),
    )
    .child(team(&lcu.allies))
    .children(
        (picked(&lcu.allies) && picked(&lcu.enemies)).then(|| text("VS").font(ty::TAG).color(p.faint)),
    )
    .child(team(&lcu.enemies))
    .child(ui_icon_el(&icons::CHEVRON_DOWN, 16.0, p.good).rotate(-FRAC_PI_2))
}

fn headline(c: &Ctx) -> El {
    let p = &c.p;
    let meaning = pressable(el().key("what-is-wpa").radius(4.0), p, |s: &mut State, tx: &mut Tx| visit(s, tx, "/wpa"))
        .role("link")
        .hover(Color::TRANSPARENT)
        .hover_brightness(0.85)
        .child(text("Win Probability Added").font(ty::LEAD_STRONG).color(p.good));
    col()
        .items_center()
        .gap(14.0)
        .child(text("Find what actually wins.").font(ty::HERO).color(p.text))
        .child(
            col()
                .items_center()
                .child(text("Every decision impacts your chances of winning.").font(ty::LEAD).color(p.muted))
                .child(
                    row()
                        .items_center()
                        .gap(5.0)
                        .child(meaning)
                        .child(text("tells you how much.").font(ty::LEAD).color(p.muted)),
                ),
        )
}

fn search(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let quick = |key: &str, name: &str| {
        el().key(format!("quick-{key}")).radius(8.0).child(c.portrait(key, name, 36.0))
    };
    let mut champions = row().gap(6.0).shrink_by(0.0);
    if s.recent.is_empty() {
        let popular = s.dd.as_deref().zip(explore::highlights(s));
        champions = champions.children(popular.into_iter().flat_map(|(dd, cards)| {
            cards.iter().take(5).map(|h| {
                let (id, name) = (h.champion, dd.champ_name(h.champion));
                pressable(quick(&dd.champ_key(id), &name), p, move |s: &mut State| explore::open_champion(s, id, None))
                    .hover_brightness(1.2)
                    .label(&name)
                    .help(&name)
            })
        }));
    } else {
        champions = champions.children(s.recent.iter().take(5).map(|r| {
            let (name, key, role) = (r.name.clone(), r.key.clone(), r.role());
            pressable(quick(&r.key, &r.name), p, move |s: &mut State| open_build_for(s, &name, &key, role))
                .hover_brightness(1.2)
                .label(format!("{}, {}", r.name, role.label()))
                .help(format!("{} {}", r.name, role.label().to_lowercase()))
        }));
    }
    pressable(
        row()
            .key("home-search")
            .w_full()
            .max_w(640.0)
            .h(60.0)
            .pl(18.0)
            .pr(12.0)
            .gap(12.0)
            .items_center()
            .radius(12.0)
            .fill(p.panel)
            .border(1.0, p.outline),
        p,
        |s: &mut State| open_picker(s, PickerMode::Champion),
    )
    .hover(Color::TRANSPARENT)
    .hover_border(p.good)
    .press_scale(0.99)
    .label("Search a champion")
    .child(ui_icon_el(&icons::SEARCH, 21.0, p.muted))
    .child(text("Search a champion").font(ty::HEADING).color(p.faint).grow(1.0))
    .child(champions)
}

// ---------------------------------------------------------------------------------------------
// The usual choice against the best one
// ---------------------------------------------------------------------------------------------

fn front(s: &State) -> Option<&Highlight> {
    explore::highlights(s)?.get(s.spotlight).or(explore::highlights(s)?.first())
}

/// Brings the card `step` places along to the front.
pub fn turn(s: &mut State, step: i64) {
    let cards = explore::highlights(s).map_or(0, <[Highlight]>::len) as i64;
    if cards > 0 {
        s.spotlight = (s.spotlight as i64 + step).rem_euclid(cards) as usize;
    }
}

/// Opens the champion on the front card, where the choice it shows is part of their build.
fn open_front(s: &mut State) {
    if let Some(id) = front(s).map(|h| h.champion) {
        s.section = Section::Build;
        explore::open_champion(s, id, None);
    }
}

/// The cards, and the choice on the front one spelled out. Until they load, their places are held.
fn stack(c: &Ctx, cards: &[Highlight]) -> El {
    let s = c.s;
    let stage_w = c.content_w().min(STACK_W) - DECISION_W - 24.0;
    let k = ((c.h - 330.0) / CARD[1]).clamp(0.76, 1.0);
    let size = CARD.map(|side| side * k);
    let n = cards.len() as i64;
    let mut seen: Vec<(i64, Option<usize>)> = (-CARDS_SEEN - 1..=CARDS_SEEN + 1)
        .map(|away| (away, (n > 0).then(|| (s.spotlight as i64 + away).rem_euclid(n) as usize)))
        .collect();
    // Drawn from the back, so nearer cards cover the ones behind them.
    seen.sort_by_key(|(away, _)| -away.abs());
    let stage = el().w(stage_w).h(size[1] + 16.0).shrink_by(0.0).children(seen.into_iter().map(|(away, i)| {
        let place = |card: El| {
            let card = card
                .pin(Some((stage_w - size[0]) / 2.0), Some(8.0), None, None)
                .opacity(if away.abs() > CARDS_SEEN { 0.0 } else { 1.0 })
                .opacity_motion(FADE);
            standing(card, away as f32, CARD_STEP * k, Curve::tween(0.75, Easing::ENTER))
        };
        match (i, s.dd.as_deref()) {
            (Some(i), Some(dd)) => place(card(c, dd, &cards[i], i, away, size)),
            _ => place(
                el().key(format!("ghost-{away}"))
                    .size(size[0], size[1])
                    .radius(12.0)
                    .clip_rounded(12.0)
                    .fill(c.p.raised)
                    .border(1.0, c.p.text.alpha(0.12))
                    .child(shade(away as f32, FADE)),
            ),
        }
    }));
    let decision = s.dd.as_deref().zip(front(s)).map(|(dd, h)| decision(c, dd, h));
    row()
        .w_full()
        .max_w(STACK_W)
        .gap(24.0)
        .items_center()
        .child(stage)
        .child(decision.unwrap_or_else(|| {
            el().w(DECISION_W).h(286.0).shrink_by(0.0).radius(18.0).fill(c.p.panel).border(1.0, c.p.line)
        }))
}

fn card(c: &Ctx, dd: &DDragonData, h: &Highlight, i: usize, away: i64, [w, tall]: [f32; 2]) -> El {
    let p = &c.p;
    let (name, front) = (dd.champ_name(h.champion), away == 0);
    let chip = el()
        .pin(Some(12.0), Some(12.0), None, None)
        .px(9.0)
        .py(3.0)
        .radius(8.0)
        .fill(Color::srgba(0x0000008C))
        .child(text(&h.slot).font(ty::SMALL).color(p.muted));
    let info = card_text(
        col().gap(8.0).child(text(&name).font(ty::CARD).color(p.text).truncate()).child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(8.0)
                .items_center()
                .child(pick_art(c, dd, h.kind, &h.better, 26.0))
                .child(text(&h.better.name).font(ty::LABEL_STRONG).color(p.muted).truncate().shrink()),
        ),
    );
    let art = c
        .loading_art(&dd.champ_key(h.champion), "", w, tall, 12.0)
        .key(format!("spot-{i}"))
        .border(1.0, if front { p.good.alpha(0.55) } else { p.text.alpha(0.12) })
        .shadow(30.0, 60.0, Color::srgba(0x0000008C))
        .child(chip)
        .child(info)
        .child(shade(away as f32, FADE));
    if away.abs() > CARDS_SEEN {
        return art.inert().a11y_hidden();
    }
    pressable(art, p, move |s: &mut State| if front { open_front(s) } else { turn(s, away) })
        .press_scale(0.985)
        .hover(Color::TRANSPARENT)
        .label(format!("{name}, {}: {}, {} WPA", h.slot, h.better.name, wpa(Some(h.better.wpa))))
}

fn pick_art(c: &Ctx, dd: &DDragonData, kind: Kind, pick: &Pick, size: f32) -> El {
    match kind {
        Kind::Item => c.item(pick.id, &pick.name, size),
        Kind::Rune => c.rune(&dd.rune_icon(pick.id), &pick.name, size),
    }
}

/// What most players choose, what wins more, and the way to the whole build.
fn decision(c: &Ctx, dd: &DDragonData, h: &Highlight) -> El {
    let p = &c.p;
    let name = dd.champ_name(h.champion);
    let step = |key: &str, label: &str, turned: f32, by: i64| {
        pressable(
            el().key(key).size(32.0, 32.0).radius(8.0).center().fill(p.bg.alpha(0.7)).border(1.0, p.outline),
            p,
            move |s: &mut State| turn(s, by),
        )
        .label(label)
        .help_keys([if by < 0 { "\u{2190}" } else { "\u{2192}" }])
        .child(ui_icon_el(&icons::CHEVRON_DOWN, 15.0, p.text).rotate(turned))
    };
    let choice = |title: &str, pick: &Pick, best: bool| {
        let score = Some(pick.wpa);
        let color = if best { p.good } else { wpa_color(score, p) };
        row()
            .w_full()
            .padding(10.0)
            .gap(12.0)
            .items_center()
            .radius(12.0)
            .fill(p.good.alpha(if best { 0.06 } else { 0.0 }))
            .border(1.0, p.good.alpha(if best { 0.28 } else { 0.0 }))
            .opacity(if best { 1.0 } else { 0.72 })
            .child(pick_art(c, dd, h.kind, pick, 48.0))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .min_h(52.0)
                    .justify_center()
                    .child(text(title).font(ty::SMALL).color(p.faint))
                    .child(text(&pick.name).font(ty::BODY_STRONG).color(p.text).max_lines(2)),
            )
            .child(text(wpa(score)).font(if best { ty::FIGURE } else { ty::CARD }).color(color))
    };
    let usual = if h.kind == Kind::Item { "Most built" } else { "Most picked" };
    col()
        .key("decision")
        .w(DECISION_W)
        .shrink_by(0.0)
        .padding(16.0)
        .gap(10.0)
        .radius(18.0)
        .fill(Color::srgba(0x0E0E0FA8))
        .border(1.0, p.text.alpha(0.1))
        .child(
            row()
                .w_full()
                .h(32.0)
                .gap(10.0)
                .items_center()
                .child(c.portrait(&dd.champ_key(h.champion), &name, 28.0))
                .child(text(&name).font(ty::BODY_STRONG).color(p.text).truncate().shrink())
                .child(text(&h.slot).font(ty::BODY).color(p.faint))
                .child(el().grow(1.0))
                .child(step("spot-back", "Previous champion", FRAC_PI_2, -1).mr(-4.0))
                .child(step("spot-next", "Next champion", -FRAC_PI_2, 1)),
        )
        .child(choice(usual, &h.popular, false))
        .child(choice("Highest WPA", &h.better, true))
        .child(
            primary_button("open-spotlight", None, &format!("{name} builds"), p, open_front)
                .w_full()
                .h(44.0)
                .child(ui_icon_el(&icons::ARROW_RIGHT, 16.0, p.ink)),
        )
}

// ---------------------------------------------------------------------------------------------
// This patch
// ---------------------------------------------------------------------------------------------

fn patch(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let lanes = lane_picks(&s.tier_list);
    let winrate = |e: &TierEntry| {
        stacked(
            text(format!("{:.1}%", e.winrate)).font(ty::NUM).color(winrate_color(e.winrate, &super::theme::palette())),
            winrate_signal(e.winrate, STEP, &super::theme::palette()),
        )
    };
    let mut lists = vec![
        list(
            c,
            "rare",
            "Winning, but rarely picked",
            ("Spin the roulette", |s| open_tab(s, Tab::Roulette)),
            rare_picks(&s.tier_list),
            &winrate,
        ),
        list(
            c,
            "banned",
            "Banned the most",
            ("See all bans", |s| open_sorted(s, TierSort::Ban)),
            most_banned(&s.tier_list),
            &|e| rate(c, e.ban_rate),
        ),
    ];
    if c.content_w() >= THREE_LISTS {
        lists.push(list(
            c,
            "picked",
            "Picked the most",
            ("See all picks", |s| open_sorted(s, TierSort::Pick)),
            most_picked(&s.tier_list),
            &|e| rate(c, e.pick_rate),
        ));
    }
    let mut out = col().key("patch").w_full().gap(GAP);
    if !lanes.is_empty() {
        out = out
            .child(
                row()
                    .w_full()
                    .pb(4.0)
                    .items_center()
                    .justify_between()
                    .child(text("Strongest in each lane").font(ty::SECTION).color(p.text))
                    .child(filters_button(c)),
            )
            .child(
                el().w_full()
                    .equal_columns(Role::ALL_PLAYABLE.len())
                    .gap(GAP)
                    .children(lanes.into_iter().map(|e| lane_card(c, e))),
            );
    }
    out.child(el().w_full().pt(16.0).equal_columns(lists.len()).gap(GAP).children(lists))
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

fn rate(c: &Ctx, percent: f64) -> El {
    let p = &c.p;
    stacked(
        text(format!("{percent:.1}%")).font(ty::NUM).color(rate_color(percent, p)),
        rate_signal(percent, STEP, p),
    )
}

fn lane_card(c: &Ctx, e: &TierEntry) -> El {
    let p = &c.p;
    let columns = Role::ALL_PLAYABLE.len() as f32;
    let w = (c.content_w() - GAP * (columns - 1.0)) / columns;
    let h = (w * 1.45).min(330.0);
    let chip = row()
        .pin(Some(10.0), Some(10.0), None, None)
        .h(24.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(8.0)
        .fill(Color::srgba(0x0000008C))
        .child(role_icon_el(e.role, 13.0, p.muted))
        .child(text(e.role.label()).font(ty::SMALL).color(p.muted));
    let info = card_text(
        row()
            .items_end()
            .justify_between()
            .gap(8.0)
            .child(
                text(&e.champion)
                    .font(ty::CARD)
                    .color(p.text)
                    .truncate()
                    .shrink()
                    .help_when_truncated(&e.champion),
            )
            .child(stacked(
                text(format!("{:.1}%", e.winrate)).font(ty::NUM).color(winrate_color(e.winrate, p)),
                winrate_signal(e.winrate, STEP_SMALL, p),
            )),
    );
    let art = c
        .loading_art(&e.champion_key, "", w, h, 12.0)
        .key(format!("lane-{}", e.role.label()))
        .border(1.0, p.line)
        .child(chip)
        .child(info);
    pressable(art, p, open(e))
        .press_scale(0.985)
        .hover(Color::TRANSPARENT)
        .hover_border(p.good.alpha(0.55))
        .label(format!("{} {}, {:.1}% win rate", e.champion, e.role.label(), e.winrate))
}

fn list(
    c: &Ctx,
    id: &str,
    title: &str,
    (more, go): (&str, fn(&mut State)),
    entries: Vec<&TierEntry>,
    value: &dyn Fn(&TierEntry) -> El,
) -> El {
    let p = &c.p;
    let head = row()
        .w_full()
        .h(48.0)
        .pl(16.0)
        .pr(8.0)
        .gap(12.0)
        .items_center()
        .child(heading(title, p).grow(1.0).truncate().help_when_truncated(title))
        .child(quiet_button(&format!("more-{id}"), None, more, p, go));
    let mut body = table_body(p);
    if entries.is_empty() {
        body = body.child(
            el().px(16.0).py(20.0).child(text("Too few games at these ranks to tell.").font(ty::BODY).color(p.muted)),
        );
    }
    let last = entries.len().saturating_sub(1);
    let rows = entries.into_iter().enumerate().map(|(i, e)| {
        let mut line = row()
            .key(format!("{id}-{}-{}", e.champion_key, e.role.label()))
            .w_full()
            .h(56.0)
            .px(16.0)
            .gap(12.0)
            .items_center();
        line = if i == last {
            line.corners([0.0, 0.0, 17.0, 17.0])
        } else {
            line.border_sides([0.0, 0.0, 1.0, 0.0], p.rule)
        };
        pressable(line, p, open(e))
            .press_scale(1.0)
            .label(format!("{} {}, {:.1}% win rate", e.champion, e.role.label(), e.winrate))
            .child(c.portrait(&e.champion_key, &e.champion, 38.0))
            .child(
                text(&e.champion)
                    .font(ty::BODY_STRONG)
                    .color(p.text)
                    .truncate()
                    .help_when_truncated(&e.champion),
            )
            .child(role_icon_el(e.role, 15.0, p.faint).help(e.role.label()))
            .child(el().grow(1.0))
            .child(value(e))
    });
    col().w_full().min_w(0.0).child(table_head(head, p)).child(body.children(rows))
}

/// Whose numbers these are, and who didn't make this.
fn credits(c: &Ctx) -> El {
    let p = &c.p;
    row().w_full().pt(20.0).justify_center().border_sides([1.0, 0.0, 0.0, 0.0], p.line).child(
        text(
            "All stats come from coachless.gg. This app is fan-made: Coachless and Riot Games don't make or \
             endorse it. League of Legends is a trademark of Riot Games, Inc.",
        )
        .font(ty::SMALL)
        .color(p.faint)
        .align(Align::Center)
        .wrap()
        .max_w(620.0),
    )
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

    #[test]
    fn the_stack_goes_round_and_opens_the_build_behind_its_front_card() {
        let mut s = State::default();
        turn(&mut s, 1);
        assert_eq!(s.spotlight, State::default().spotlight, "nothing to turn before the cards load");
        scenes::tier_list(&mut s);
        explore::keep_highlights(&mut s);
        let cards = explore::highlights(&s).unwrap().len();
        s.spotlight = 0;
        turn(&mut s, -1);
        assert_eq!(s.spotlight, cards - 1);
        turn(&mut s, 2);
        assert_eq!(s.spotlight, 1);
        s.section = Section::Matchups;
        open_front(&mut s);
        assert_eq!((s.tab, s.section, s.champ_key.as_str()), (Tab::Builds, Section::Build, "Yone"));
    }
}
