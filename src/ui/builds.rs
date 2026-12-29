//! Builds: the champion's name and numbers, the parts of the champion page, and the build itself.

use rune::{Color, El, GridTrack, col, el, row, text, text_input};

use super::chrome::{filters_button, unlock_button};
use super::parts::{Ctx, PAGE_TOP, describe};
use super::theme::{
    CONTROL_H, Palette, STEP_SMALL, button, empty_state, games, games_color, games_signal, games_stat, module,
    module_head, notice, page_head, pressable, primary_button, quiet_button, rate_color, rate_signal, segment,
    shard_color, sort_mark, table_body, table_head, tag, tier_color, tinted, tree_colors, ty, winrate_color,
    winrate_signal, wpa, wpa_color, wpa_signal, wpa_stat,
};
use super::{
    Load, PickerMode, Section, State, choose_champion, compare, explore, import, matchups, open_account,
    open_picker, request_builds, saved, select_build, set_matchup, set_role, set_section, show_tables, toggle_compare,
};
use crate::assets::{icons, role_icon_el, ui_icon_el};
use crate::coachless::{
    BuildReport, Pro, RecommendedBuild, Role, RuneTree, SHARD_ROWS, Slot, SpellDuo, Stat, normalize_name, shard_icon,
};
use crate::explore::COMMON_GAMES;

const SECTIONS: [(&str, Section); 6] = [
    ("Build", Section::Build),
    ("Matchups", Section::Matchups),
    ("Items", Section::Topic(explore::Topic::Items)),
    ("Runes", Section::Topic(explore::Topic::Runes)),
    ("Abilities", Section::Topic(explore::Topic::Abilities)),
    ("Spells", Section::Topic(explore::Topic::Spells)),
];
const SKILLS: [&str; 4] = ["Q", "W", "E", "R"];
const TABLE_ROWS: usize = 6;
/// Space between the parts of a page.
const GAP: f32 = 16.0;

/// Shown once wherever WPA figures first appear.
pub(super) const WPA_HINT: &str =
    "WPA is how many percentage points a choice adds to your chance of winning.";

// The site's own measurements for runes and items.
const KEYSTONE: f32 = 40.0;
const RUNE: f32 = 34.0;
const SHARD: f32 = 18.0;
const TILE: f32 = 40.0;
/// Around the art of whatever is chosen: a gap, then the ring.
const RING: f32 = 7.0;

/// Small windows get tighter spacing, so the build starts on the first screen.
fn short(c: &Ctx) -> bool {
    c.h < 880.0
}

/// A track that shares the free width whatever its contents measure. `equal_columns` and
/// `GridTrack::fr` never go below their content, so one long name would widen its column.
pub(super) const fn share() -> GridTrack {
    GridTrack::new(0.0, 1.0)
}

pub fn view(c: &Ctx) -> El {
    let s = c.s;
    if s.champ_name.is_empty() {
        return champions(c);
    }
    let body = match s.section {
        Section::Build => build_section(c),
        Section::Matchups => matchups::view(c),
        Section::Topic(topic) => explore::section(c, topic),
    };
    c.page(
        col()
            .w_full()
            .pt(PAGE_TOP)
            .pb(48.0)
            .gap(12.0)
            .child(hero(c))
            .child(controls(c))
            .child(el().key(format!("section-{:?}", s.section)).w_full().pt(if short(c) { 6.0 } else { 12.0 }).child(body)),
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
        Some(report) => build_body(c, report, false),
        None => c.loading("Loading builds", "Fetching live win probability data from Coachless."),
    }
}

/// Every champion, until one is open.
fn champions(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let query = normalize_name(&s.picker_search.text);
    let search = row()
        .h(CONTROL_H)
        .w(300.0)
        .px(14.0)
        .gap(10.0)
        .items_center()
        .radius(12.0)
        .fill(p.panel)
        .border(1.0, p.line)
        .child(ui_icon_el(&icons::SEARCH, 16.0, p.muted))
        .child(
            text_input(&s.picker_search, ty::BODY)
                .key("champion-search")
                .label("Search a champion")
                .placeholder("Search a champion", p.faint)
                .color(p.text)
                .grow(1.0)
                .shrink()
                .on_edit(|s: &mut State| &mut s.picker_search),
        );
    let tiles = s.dd.iter().flat_map(|dd| &dd.champions).filter(|champ| {
        query.is_empty() || normalize_name(&champ.name).contains(&query)
    });
    let grid = row().w_full().flex_wrap().gap(8.0).children(tiles.map(|champ| {
        let (name, key) = (champ.name.clone(), champ.key.clone());
        pressable(
            col().key(format!("champ-{}", champ.key)).w(88.0).py(10.0).gap(8.0).items_center().radius(12.0),
            p,
            move |s: &mut State| choose_champion(s, PickerMode::Champion, &name, &key),
        )
        .label(&champ.name)
        .child(c.portrait(&champ.key, &champ.name, 56.0))
        .child(text(&champ.name).font(ty::SMALL).color(p.muted).max_w(82.0).truncate().help_when_truncated(&champ.name))
    }));
    c.page(
        col()
            .w_full()
            .pt(PAGE_TOP)
            .pb(48.0)
            .gap(24.0)
            .child(page_head("Champion builds", "Runes, items and summoner spells for every champion, ranked by WPA.", p))
            .child(row().w_full().items_center().justify_between().child(search).child(filters_button(c)))
            .child(grid),
    )
}

// ---------------------------------------------------------------------------------------------
// The champion
// ---------------------------------------------------------------------------------------------

/// The champion's splash, name and numbers, with the parts of the page along the bottom.
fn hero(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let h = if short(c) { 176.0 } else { 204.0 };
    let long = s.champ_name.chars().count() > 12 && c.compact();
    let lane = match s.role {
        Role::Jungle => "Jungle".into(),
        Role::Support => "Support".into(),
        role => format!("{} lane", role.label()),
    };
    let patch = s.dd.as_ref().map(|d| d.patch_label(s.scope)).unwrap_or_default();
    let identity = col()
        .key("identity")
        .items_start()
        .gap(8.0)
        .child(
            text(s.champ_name.to_uppercase()).font(if long { ty::NAME_SMALL } else { ty::NAME }).color(p.text).label(&s.champ_name),
        )
        .child(
            text(format!("{lane} on patch {patch}, from {} ranked games.", s.rank.label()))
                .font(ty::LABEL)
                .color(p.muted),
        );
    let entry = s.tier_list.iter().find(|e| e.champion_key == s.champ_key && e.role == s.role);
    let figures = entry.map(|e| {
        const STEP: f32 = 12.0;
        let figure = |label: &str, value: String, color: Color, signal: El| {
            col()
                .items_start()
                .gap(5.0)
                .child(text(label).font(ty::LABEL).color(p.faint))
                .child(text(value).font(ty::FIGURE).color(color))
                .child(signal)
        };
        row()
            .key("figures")
            .gap(32.0)
            .child(figure("Win rate", format!("{:.1}%", e.winrate), winrate_color(e.winrate, p), winrate_signal(e.winrate, STEP, p)))
            .child(figure("Pick rate", format!("{:.1}%", e.pick_rate), rate_color(e.pick_rate, p), rate_signal(e.pick_rate, STEP, p)))
            .child(figure("Ban rate", format!("{:.1}%", e.ban_rate), rate_color(e.ban_rate, p), rate_signal(e.ban_rate, STEP, p)))
            .child(figure("Games", games(e.games), games_color(e.games, p), games_signal(e.games, STEP, p)))
    });
    let content = col()
        .w_full()
        .h_full()
        .px(28.0)
        .pt(if short(c) { 18.0 } else { 26.0 })
        .pb(20.0)
        .justify_between()
        .child(identity)
        .children(figures);
    let actions = s.build().is_some().then(|| actions(c).pin(None, None, Some(18.0), Some(18.0)));
    el().key("hero").w_full().radius(18.0).clip_rounded(18.0).fill(p.panel).border(1.0, p.line).child(
        col()
            .w_full()
            .child(el().w_full().h(h).clip_rounded(0.0).child(c.hero_art(&s.champ_key, c.content_w() * 0.62, h)).child(content).children(actions))
            .child(sections(c)),
    )
}

/// The parts of a champion's page.
fn sections(c: &Ctx) -> El {
    let p = &c.p;
    row()
        .key("sections")
        .w_full()
        .h(48.0)
        .px(6.0)
        .py(6.0)
        .gap(2.0)
        .fill(p.panel)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
        .children(SECTIONS.map(|(label, section)| {
            segment("sections", &format!("tab-{label}"), None, Some(label), c.s.section == section, p, move |s: &mut State| {
                set_section(s, section);
            })
            .px(16.0)
        }))
}

/// Who, where, against whom, and from which games.
fn controls(c: &Ctx) -> El {
    let s = c.s;
    let champion = champion_control(c, "change-champion", "Champion", Some((&s.champ_key, &s.champ_name)), PickerMode::Champion);
    let set = !s.vs_name.is_empty();
    let versus = champion_control(c, "matchup", "Against", set.then_some((&s.vs_key, &s.vs_name)), PickerMode::Matchup);
    let versus = versus.children(set.then(|| {
        pressable(
            el().key("clear-matchup").size(28.0, 28.0).shrink_by(0.0).radius(8.0).center(),
            &c.p,
            |s: &mut State| set_matchup(s, "", ""),
        )
        .hover_group()
        .label("Clear matchup")
        .help("Clear matchup")
        .child(ui_icon_el(&icons::CLOSE, 13.0, c.p.faint).group_color(c.p.text))
    }));
    row()
        .key("controls")
        .w_full()
        .gap(8.0)
        .items_center()
        .child(champion)
        .child(c.role_control("role", &Role::ALL_PLAYABLE, s.role, set_role))
        .child(versus)
        .child(el().grow(1.0))
        .child(filters_button(c))
}

/// A control that holds one champion, under what it is for.
fn champion_control(c: &Ctx, key: &str, label: &str, champion: Option<(&str, &str)>, mode: PickerMode) -> El {
    let p = &c.p;
    let art = match champion {
        Some((key, name)) => c.portrait(key, name, 28.0),
        None => el()
            .size(28.0, 28.0)
            .shrink_by(0.0)
            .radius(8.0)
            .center()
            .border(1.0, p.text.alpha(0.25))
            .border_dash(3.0, 3.0)
            .child(ui_icon_el(&icons::PLUS, 14.0, p.faint)),
    };
    let name = champion.map_or("Any champion", |(_, name)| name);
    let (fill, border) = if champion.is_some() { (p.raised, p.outline) } else { (p.panel, p.line) };
    pressable(
        row()
            .key(key)
            .h(CONTROL_H)
            .w(172.0)
            .shrink_by(0.0)
            .pl(8.0)
            .pr(8.0)
            .gap(10.0)
            .items_center()
            .radius(12.0)
            .fill(fill)
            .border(1.0, border),
        p,
        move |s: &mut State| open_picker(s, mode),
    )
    .label(format!("{label}: {name}"))
    .child(art)
    .child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(1.0)
            .child(text(label).font(ty::NUM_TINY).color(p.faint))
            .child(
                text(name)
                    .font(ty::LABEL_STRONG)
                    .color(if champion.is_some() { p.text } else { p.muted })
                    .truncate()
                    .help_when_truncated(name),
            ),
    )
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
        .shrink_by(0.0)
        .child(button("save", Some(&icons::BOOKMARK), "Save", p, saved::save_current).disabled(loading))
        .child(button("compare", Some(icon), label, p, |s: &mut State| {
            toggle_compare(s);
            // The comparison replaces the build, so show it from wherever this was pressed.
            set_section(s, Section::Build);
        }))
        .child(import_button(c, true))
}

/// `ready` is whether the build next to it is there to import.
pub(super) fn import_button(c: &Ctx, ready: bool) -> El {
    let label = if c.s.importing { "Importing" } else { "Import to League" };
    let loading = c.s.build_load == Load::Loading;
    let faded = if loading { c.s.slow } else { !ready || c.s.importing };
    primary_button("import", Some(&icons::DOWNLOAD), label, &c.p, import)
        .disabled(loading || !ready || c.s.importing)
        .opacity(if faded { 0.45 } else { 1.0 })
}

// ---------------------------------------------------------------------------------------------
// The build
// ---------------------------------------------------------------------------------------------

/// The build for champ select. It has no hero to hold the actions, and no time to scroll, so the
/// build brings its own and everything to set before the game starts fits on the first screen.
pub fn draft_body(c: &Ctx, report: &BuildReport) -> El {
    build_body(c, report, true)
}

fn build_body(c: &Ctx, report: &BuildReport, drafting: bool) -> El {
    let (s, p) = (c.s, &c.p);
    let mut out = col()
        .key("report")
        .w_full()
        .gap(GAP)
        .opacity(if c.build_loading() { 0.5 } else { 1.0 });
    if let Some(note) = &report.note {
        out = out.child(notice(note, None, p).key("note"));
    }
    let Some(build) = s.build() else {
        return out.child(no_builds(c, report));
    };
    let room = c.content_w();
    let beside = room - ACTIONS_W - CARD_GAP;
    let toolbar = if !drafting {
        col().child(legend(c, report)).child(build_cards(c, report, room))
    } else if report.builds.len() == 1 || card_width(beside, report.builds.len()) >= CARD_NARROW {
        row().items_center().child(build_cards(c, report, beside).grow(1.0).min_w(0.0)).child(actions(c))
    } else {
        // Several builds need the whole width, so the buttons go above them.
        let title = text("Recommended").font(ty::SECTION).color(p.muted);
        let above = row().w_full().items_center().child(title).child(el().grow(1.0)).child(actions(c));
        col().child(above).child(build_cards(c, report, room))
    };
    out = out.child(toolbar.key("toolbar").w_full().gap(CARD_GAP));
    let about_matchup = || matchup_notice(c, report).map(|n| n.key("matchup-notice"));
    // In a draft the opponent wasn't asked for here, so what it changes can wait below the build.
    if !drafting {
        out = out.children(about_matchup());
    }
    if let Some(pinned) = s.comparison() {
        return out
            .child(compare::view(c, report, build, pinned).key("compare-panel"))
            .children(drafting.then(about_matchup).flatten());
    }
    if let Some(pinned) = s.pinned.as_ref().filter(|_| s.comparing) {
        let message = format!(
            "{}'s {} build is pinned. Open another champion, role or build to compare it with.",
            pinned.champion, pinned.build.keystone
        );
        out = out.child(notice(&message, None, p).key("pinned"));
    }
    let runes_w = if c.compact() { 444.0 } else { 476.0 };
    out.child(
        el().key("columns")
            .w_full()
            .grid_columns(&[GridTrack::fixed(runes_w), share()])
            .gap(GAP)
            .items_start()
            .child(setup(c, report, build, drafting))
            .child(shop(c, build, drafting)),
    )
    .children(drafting.then(about_matchup).flatten())
    .child(tables(c, report).key("slots"))
}

/// What the page is about, and how to read its numbers.
fn legend(c: &Ctx, report: &BuildReport) -> El {
    let p = &c.p;
    let about = |sample: El, meaning: &str| {
        row().gap(8.0).items_center().child(sample).child(text(meaning).font(ty::SMALL).color(p.faint))
    };
    row()
        .w_full()
        .gap(20.0)
        .items_center()
        .child(text("Recommended").font(ty::SECTION).color(p.muted))
        .child(el().grow(1.0))
        .children((!c.compact()).then(|| tag("Legend", p.muted)))
        .child(about(under(text("+X.XX").font(ty::NUM_SMALL).color(p.good), wpa_signal(Some(1.5), STEP_SMALL, p)), "Win Probability Added").help(WPA_HINT))
        .child(about(under(text("XXX").font(ty::NUM_SMALL).color(p.text), games_signal(40_000, STEP_SMALL, p)), "Games"))
        .child(about(cost(c, "XXXX"), "Gold cost"))
        .label(format!("Recommended builds for {}. {WPA_HINT}", report.champion))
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
            "Coachless recommends one build for every opponent. Numbers against {vs} need Premium, so \
             these cover everyone."
        ),
        Pro::Failed(why) => {
            format!("Couldn't load numbers against {vs}, so these are {champion} against everyone. {why}")
        }
    };
    let action = (*matchup == Pro::Locked).then(|| {
        let label = if c.s.account.email().is_some() { "View account" } else { "Sign in" };
        quiet_button("unlock-matchup", None, label, &c.p, open_account)
    });
    Some(
        row()
            .w_full()
            .min_h(28.0)
            .gap(6.0)
            .items_center()
            .child(text(message).font(ty::LABEL).color(c.p.muted).wrap().shrink())
            .children(action),
    )
}

const CARD_GAP: f32 = 12.0;
/// How wide a build's card has to be for its name to sit beside the art, and at the very least.
const CARD_WIDE: f32 = 300.0;
const CARD_NARROW: f32 = 188.0;
/// What Save, Compare and Import take up next to the cards.
const ACTIONS_W: f32 = 410.0;

/// How wide each of `count` cards is when they share `room`.
fn card_width(room: f32, count: usize) -> f32 {
    (room + CARD_GAP) / count as f32 - CARD_GAP
}

/// One card for each build: how good it is, what tells it from the others, and how it does.
fn build_cards(c: &Ctx, report: &BuildReport, room: f32) -> El {
    let (s, p) = (c.s, &c.p);
    let count = report.builds.len();
    let current = s.build_index.min(count.saturating_sub(1));
    // Too narrow for a name beside the art, so it goes under it, as on the site.
    let narrow = count > 1 && card_width(room, count) < CARD_WIDE;
    let cards = report.builds.iter().enumerate().map(|(i, b)| {
        let active = i == current;
        let mut card = col().key(format!("build-{i}")).min_w(0.0).px(12.0).pt(9.0).pb(11.0).gap(7.0).radius(12.0);
        card = if count == 1 { card.w(CARD_WIDE) } else { card.w_full() };
        card = if active { card.fill(p.raised).border(1.0, p.good) } else { card.fill(p.panel).border(1.0, p.line) };
        let starter = b.slot(Slot::Starter).and_then(|slot| slot.items.first());
        let art = row()
            .gap(4.0)
            .items_center()
            .shrink_by(0.0)
            .child(c.rune(&b.keystone_icon, &b.keystone, 34.0))
            .children(starter.map(|item| c.item(item.id, &item.name, 28.0)))
            .child(c.item(b.first_item_id, &b.first_item, 28.0));
        let title = row()
            .w_full()
            .h(18.0)
            .gap(8.0)
            .items_center()
            .child(text(format!("{}-Tier", b.tier)).font(ty::BODY_STRONG).color(tier_color(&b.tier, p)))
            .child(el().grow(1.0))
            .children(b.most_popular.then(|| tag("Most popular", p.mint)));
        let result = row()
            .gap(5.0)
            .items_baseline()
            .child(text(format!("{:.1}%", b.winrate)).font(ty::NUM_SMALL).color(p.muted))
            .child(text("WR").font(ty::SMALL).color(p.faint))
            .child(text(games(b.games)).font(ty::NUM_SMALL).color(p.muted).ml(4.0))
            .child(text("games").font(ty::SMALL).color(p.faint));
        let name = text(&b.first_item).font(ty::BODY_STRONG).color(p.text).truncate().help_when_truncated(&b.first_item);
        let body = if narrow {
            col().w_full().min_w(0.0).gap(6.0).items_center().child(art).child(name).child(result)
        } else {
            let words = col().grow(1.0).min_w(0.0).gap(3.0).child(name).child(result);
            row().w_full().min_w(0.0).gap(12.0).items_center().child(art).child(words)
        };
        pressable(card, p, move |s: &mut State| select_build(s, i))
            .press_scale(0.99)
            .checked(active)
            .label(format!("{}, {} then {}, {:.1}% win rate", b.keystone, b.first_item, b.second_item, b.winrate))
            .child(title)
            .child(body)
    });
    if count == 1 {
        return row().children(cards);
    }
    el().w_full().grid_columns(&vec![share(); count]).gap(CARD_GAP).children(cards)
}

/// A number centred over its signal, for the figures under runes and items.
fn under(number: El, signal: El) -> El {
    col().items_center().gap(2.0).child(number).child(signal)
}

/// The WPA and sample under a rune or an item. A dash stands in where there is nothing to say.
fn score(value: Option<f64>, n: i64, p: &Palette) -> El {
    let dash = || text("\u{2013}").font(ty::NUM_SMALL).color(p.faint).h(20.0);
    let gain = match value {
        Some(_) => under(text(wpa(value)).font(ty::NUM_SMALL).color(wpa_color(value, p)), wpa_signal(value, STEP_SMALL, p)),
        None => dash(),
    };
    let sample = if n > 0 {
        under(text(games(n)).font(ty::NUM_SMALL).color(games_color(n, p)), games_signal(n, STEP_SMALL, p))
    } else {
        dash()
    };
    col().items_center().gap(3.0).child(gain).child(sample)
}

// ---------------------------------------------------------------------------------------------
// Runes, spells and abilities
// ---------------------------------------------------------------------------------------------

/// Everything to set before the game: both rune trees, shards, spells and the skill order.
fn setup(c: &Ctx, report: &BuildReport, b: &RecommendedBuild, drafting: bool) -> El {
    let Some(dd) = &c.s.dd else { return el() };
    let tree = |id: i64, primary: bool| dd.tree(id).map(|t| rune_tree(c, b, t, primary, drafting));
    let column = || col().w_full().min_w(0.0).gap(GAP);
    col()
        .w_full()
        .min_w(0.0)
        .gap(GAP)
        .child(
            el().w_full()
                .grid_columns(&[share(), share()])
                .gap(GAP)
                .items_start()
                .child(column().children(tree(b.primary_tree, true)).children(spells(c, report)))
                .child(column().children(tree(b.secondary_tree, false)).child(shards(c, b, drafting))),
        )
        .child(abilities(c, report))
}

fn rune_tree(c: &Ctx, b: &RecommendedBuild, tree: &RuneTree, primary: bool, drafting: bool) -> El {
    let (p, colors) = (&c.p, tree_colors(tree.id));
    let place = if primary { "Primary" } else { "Secondary" };
    let head = row()
        .w_full()
        .h(42.0)
        .shrink_by(0.0)
        .px(9.0)
        .gap(7.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.line)
        .child(
            el().size(25.0, 25.0)
                .shrink_by(0.0)
                .radius(12.5)
                .center()
                .fill(p.bg)
                .border(1.5, colors.accent)
                .child(c.rune(&tree.icon, "", 15.0)),
        )
        .child(text(&tree.name).font(ty::BODY_STRONG).color(colors.text).truncate().grow(1.0).shrink())
        .child(tag(place, colors.accent));
    let rows = tree.rows.iter().enumerate().skip(usize::from(!primary));
    let last = tree.rows.len().saturating_sub(1);
    let body = col().w_full().px(8.0).pt(12.0).pb(12.0).children(rows.map(|(i, runes)| {
        let size = if i == 0 { KEYSTONE } else { RUNE };
        let options = runes.iter().map(|r| {
            let picked = b.runes.contains(&r.id);
            let stat = b.rune_stat(r.id).cloned().unwrap_or_else(|| unscored(r.id, &r.name));
            Choice { art: rune_art(c, &r.icon, &r.name, size, picked), stat, picked, ring: colors.accent }
        });
        let first = i == usize::from(!primary);
        choices(c, options.collect(), size, Rail { first, last: i == last, color: colors.accent }, i == 0, drafting)
    }));
    module(tinted(head, colors.accent, 0.24, colors.ground), body, p)
}

fn shards(c: &Ctx, b: &RecommendedBuild, drafting: bool) -> El {
    let p = &c.p;
    let name = |id: i64| c.s.dd.as_ref().map(|dd| dd.rune_name(id)).unwrap_or_default();
    let body = col().w_full().px(8.0).py(12.0).children(SHARD_ROWS.iter().enumerate().map(|(i, ids)| {
        let options = ids.iter().map(|&id| {
            let name = name(id);
            let stat = b
                .shard_stats
                .get(i)
                .and_then(|r| r.iter().find(|s| s.id == id).cloned())
                .unwrap_or_else(|| unscored(id, &name));
            let picked = b.shards.get(i) == Some(&id);
            let art = rune_art(c, shard_icon(id).unwrap_or_default(), &name, SHARD, picked);
            Choice { art, stat, picked, ring: shard_color(id) }
        });
        let rail = Rail { first: i == 0, last: i + 1 == SHARD_ROWS.len(), color: p.faint };
        choices(c, options.collect(), SHARD, rail, false, drafting)
    }));
    module(module_head("Shards", "", None, p), body, p)
}

/// The runes that weren't picked are grey and faint.
fn rune_art(c: &Ctx, icon: &str, name: &str, size: f32, picked: bool) -> El {
    if picked { c.rune(icon, name, size) } else { c.greyed(100).rune(icon, name, size).opacity(0.45) }
}

fn unscored(id: i64, name: &str) -> Stat {
    Stat { id, name: name.into(), wpa: None, games: 0 }
}

/// One option in a row of runes or shards.
struct Choice {
    art: El,
    stat: Stat,
    picked: bool,
    ring: Color,
}

/// The line down the side of a tree that joins its rows.
struct Rail {
    first: bool,
    last: bool,
    color: Color,
}

/// One row of a rune page: its place on the rail, every option, and the chosen one lit. In a draft
/// there is no time for figures, so they stay in the tooltips.
fn choices(c: &Ctx, options: Vec<Choice>, size: f32, rail: Rail, ruled: bool, drafting: bool) -> El {
    const DOT: f32 = 8.0;
    let p = &c.p;
    let art = size + RING;
    let middle = art / 2.0;
    let gap = if drafting { 6.0 } else { 12.0 };
    let line = el()
        .pin(Some(DOT / 2.0 - 0.5), Some(if rail.first { middle } else { 0.0 }), None, if rail.last { None } else { Some(0.0) })
        .w(1.0)
        .fill(rail.color.alpha(0.35));
    let line = if rail.last { line.h(middle) } else { line };
    let dot = el().pin(Some(0.0), Some(middle - DOT / 2.0), None, None).size(DOT, DOT).radius(DOT / 2.0);
    // A row the tree leaves empty gets a hollow dot.
    let dot = if options.iter().any(|o| o.picked) { dot.fill(rail.color) } else { dot.fill(p.panel).border(1.5, rail.color) };
    let mut cells = row().grow(1.0).min_w(0.0).items_start().children(options.into_iter().map(|o| {
        let help = describe(&o.stat);
        let frame = el().size(art, art).shrink_by(0.0).radius(middle).center().child(o.art);
        let frame = match (o.picked, size == SHARD) {
            (true, _) => frame.border(1.5, o.ring),
            // Shards are small and plain, so each keeps a circle of its own.
            (false, true) => frame.border(1.0, p.outline),
            (false, false) => frame,
        };
        col()
            .grow(1.0)
            .min_w(0.0)
            .items_center()
            .gap(4.0)
            .help(help)
            .child(frame)
            .children((!drafting).then(|| {
                score(o.stat.wpa, o.stat.games, p).opacity(if o.picked { 1.0 } else { 0.55 })
            }))
    }));
    if !rail.last {
        cells = cells.pb(gap);
    }
    if ruled {
        // Keystones are a choice of their own, set apart from the smaller runes.
        cells = cells.border_sides([0.0, 0.0, 1.0, 0.0], p.line);
    }
    row()
        .w_full()
        .items_stretch()
        .gap(6.0)
        .child(el().w(DOT).shrink_by(0.0).child(line).child(dot))
        .child(cells)
}

fn spells(c: &Ctx, report: &BuildReport) -> Option<El> {
    let p = &c.p;
    if report.spell_duos.is_empty() {
        return None;
    }
    let duo = |(i, d): (usize, &SpellDuo)| {
        let best = i == 0;
        let c = &c.greyed(if best { 0 } else { 80 });
        let art = row().gap(3.0).children(d.spell_keys.iter().zip(&d.spells).map(|(key, name)| c.spell(key, name, 28.0)));
        let number = |stat: El| row().w(48.0).justify_end().child(stat);
        row()
            .w_full()
            .h(46.0)
            .px(8.0)
            .items_center()
            .justify_between()
            .radius(12.0)
            .border(1.0, if best { p.good } else { p.good.alpha(0.0) })
            .child(art.opacity(if best { 1.0 } else { 0.45 }))
            .child(
                row()
                    .gap(10.0)
                    .opacity(if best { 1.0 } else { 0.55 })
                    .child(number(wpa_stat(d.wpa, p)))
                    .child(number(games_stat(d.games, p))),
            )
    };
    let body = col().w_full().padding(10.0).gap(2.0).children(report.spell_duos.iter().take(3).enumerate().map(duo));
    Some(module(module_head("Summoner spells", "", None, p), body, p))
}

/// Which ability to level when.
fn abilities(c: &Ctx, report: &BuildReport) -> El {
    let p = &c.p;
    let message = |words: &str, action: Option<El>| {
        row()
            .w_full()
            .min_h(60.0)
            .px(14.0)
            .py(10.0)
            .gap(16.0)
            .items_center()
            .justify_between()
            .child(text(words).font(ty::LABEL).color(p.muted).wrap().shrink())
            .children(action)
    };
    let order = match &report.skills {
        Pro::Ready(order) => order,
        Pro::Locked => {
            let body = message("When to level each ability, by win rate.", Some(unlock_button(c, "unlock-skills")));
            return module(module_head("Skill order", "", None, p), body, p);
        }
        Pro::Failed(why) => return module(module_head("Skill order", "", None, p), message(why, None), p),
    };
    let levels = (0..4_u8).map(|skill| {
        let on_color = if skill == 3 { p.good } else { p.text };
        row()
            .w_full()
            .gap(3.0)
            .items_center()
            .child(c.ability(&report.champion_key, usize::from(skill), 24.0).help(SKILLS[usize::from(skill)]).mr(6.0))
            .children(order.iter().enumerate().map(move |(level, &taken)| {
                let on = taken == skill;
                el().grow(1.0)
                    .min_w(0.0)
                    .h(22.0)
                    .radius(4.0)
                    .center()
                    .fill(if on { on_color } else { p.raised })
                    .children(on.then(|| text((level + 1).to_string()).font(ty::NUM_TINY).color(p.ink)))
            }))
    });
    module(
        module_head("Skill order", &max_order(order), None, p),
        col().w_full().padding(12.0).gap(4.0).children(levels),
        p,
    )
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
// Items
// ---------------------------------------------------------------------------------------------

/// How much an item in the shop stands out.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    /// The one to buy.
    Best,
    Plain,
    /// Instead of the best, when the game calls for it.
    Other,
}

/// The items in the order they are bought, top to bottom.
fn shop(c: &Ctx, b: &RecommendedBuild, drafting: bool) -> El {
    let p = &c.p;
    let items = |slot: Slot| b.slot(slot).map_or(&[][..], |s| &s.items);
    let best_first = |items: &[Stat]| -> Vec<El> {
        items.iter().enumerate().map(|(i, s)| tile(c, s, if i == 0 { Look::Best } else { Look::Other }, drafting)).collect()
    };
    let plain = |items: &[Stat]| -> Vec<El> { items.iter().map(|s| tile(c, s, Look::Plain, drafting)).collect() };
    let body = |content: El| el().w_full().px(12.0).pt(12.0).pb(14.0).child(content);
    let gap = if c.compact() { 3.0 } else { 6.0 };
    let steps = || row().w_full().flex_wrap().gaps(gap, 10.0).items_start();
    let mut out = col().w_full().min_w(0.0).gap(GAP);

    let mut start = steps().child(pick_one(c, best_first(items(Slot::Starter))));
    if !b.consumables.is_empty() {
        start = start.child(joiner(c, "+", 7.0)).children(plain(&b.consumables).into_iter().map(|t| t.pt(7.0)));
    }
    let starter = module(module_head("Starter", "", None, p), body(start), p);
    out = out.child(if b.early.is_empty() {
        starter
    } else {
        let early = steps().children(plain(&b.early).into_iter().map(|t| t.pt(7.0)));
        el().w_full()
            .grid_columns(&[share(), share()])
            .gap(GAP)
            .items_stretch()
            .child(starter.h_full())
            .child(module(module_head("Early game", "First back", None, p), body(early), p).h_full())
    });

    let gold: i64 = b
        .path
        .iter()
        .filter(|s| matches!(s.slot, Slot::First | Slot::Boots | Slot::Second))
        .filter_map(|s| item_cost(c, s.items.first()?.id))
        .sum();
    let total = (gold > 0).then(|| {
        row()
            .gap(5.0)
            .items_center()
            .child(text("Core").font(ty::SMALL).color(p.muted))
            .child(cost(c, &gold.to_string()))
    });
    let head = row()
        .w_full()
        .h(42.0)
        .shrink_by(0.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.line)
        .child(text("Core build").font(ty::BODY_STRONG).color(p.mint))
        .child(text("In this order").font(ty::SMALL).color(p.faint).truncate().grow(1.0).shrink())
        .children(total);
    let step = |caption: &str, content: El| col().gap(8.0).child(caption_text(caption, p)).child(content);
    let beside = 7.0;
    let mut core: Vec<El> = Vec::new();
    if !b.components.is_empty() {
        let mut parts = row().gap(gap).items_start();
        for (i, part) in plain(&b.components).into_iter().enumerate() {
            parts = parts.children((i > 0).then(|| joiner(c, "\u{203A}", 0.0))).child(part);
        }
        core.push(step("Components", parts.pt(beside)));
    }
    for (slot, caption) in [(Slot::First, "1st item"), (Slot::Boots, "Boots"), (Slot::Second, "2nd item")] {
        let tiles = best_first(items(slot));
        match tiles.len() {
            0 => {}
            1 => core.extend(tiles.into_iter().map(|t| step(caption, t.pt(beside)))),
            _ => core.push(step(caption, pick_one(c, tiles))),
        }
    }
    // An arrow stays with the step it leads to, wherever the line breaks.
    let chain = steps().children(core.into_iter().enumerate().map(|(i, part)| {
        row().gap(gap).items_start().children((i > 0).then(|| joiner(c, "\u{203A}", 20.0 + beside))).child(part)
    }));
    out = out.child(module(tinted(head, p.good, 0.12, p.panel), body(chain), p));

    let third = items(Slot::Third);
    if !third.is_empty() {
        out = out.child(module(
            module_head("3rd item", "Pick one, best first", None, p),
            body(steps().child(pick_one(c, best_first(third)))),
            p,
        ));
    }
    let late = items(Slot::Late);
    if !late.is_empty() {
        // Three finish a build, so the first three that aren't already in it stand out.
        let taken = third.first().map(|s| s.id);
        let top: Vec<i64> = late.iter().map(|s| s.id).filter(|&id| Some(id) != taken).take(3).collect();
        let tiles = late.iter().map(|s| {
            tile(c, s, if top.contains(&s.id) { Look::Plain } else { Look::Other }, drafting)
        });
        out = out.child(module(module_head("Late game", "Best first", None, p), body(steps().children(tiles)), p));
    }
    out
}

/// Smaller than other tags, so it's no wider than the art under it.
fn caption_text(label: &str, p: &Palette) -> El {
    text(label.to_uppercase()).font(ty::TAG_SMALL).color(p.faint).h(12.0)
}

/// What leads from one step to the next, level with the middle of the art.
fn joiner(c: &Ctx, mark: &str, top: f32) -> El {
    el().h(TILE + top).pt(top).shrink_by(0.0).center().child(text(mark).font(ty::HEADING).color(c.p.text.alpha(0.3)))
}

/// Alternatives inside one frame, when only one of them is to be bought.
fn pick_one(c: &Ctx, tiles: Vec<El>) -> El {
    let p = &c.p;
    if tiles.len() < 2 {
        return row().pt(7.0).children(tiles);
    }
    let caption = row().pin(Some(0.0), None, Some(0.0), Some(-6.0)).justify_center().child(
        el().px(6.0).fill(p.panel).child(caption_text("Pick one", p)),
    );
    let inset = if c.compact() { 4.0 } else { 6.0 };
    row()
        .px(inset)
        .pt(6.0)
        .pb(14.0)
        .gap(if c.compact() { 2.0 } else { 6.0 })
        .items_start()
        .radius(12.0)
        .border(1.0, p.line)
        .children(tiles)
        .child(caption)
}

fn item_cost(c: &Ctx, id: i64) -> Option<i64> {
    c.s.dd.as_ref()?.item_gold.get(&id).copied().filter(|&gold| gold > 0)
}

fn cost(c: &Ctx, gold: &str) -> El {
    row()
        .gap(3.0)
        .items_center()
        .child(ui_icon_el(&icons::GOLD, 11.0, c.p.muted))
        .child(text(gold).font(ty::NUM_TINY).color(c.p.muted))
}

/// An item with its price, WPA and sample under it.
fn tile(c: &Ctx, stat: &Stat, look: Look, drafting: bool) -> El {
    let p = &c.p;
    let art = match look {
        Look::Best => c.item(stat.id, &stat.name, TILE).child(ring(p.good)),
        Look::Plain => c.item(stat.id, &stat.name, TILE),
        Look::Other => c.greyed(80).item(stat.id, &stat.name, TILE).opacity(0.45),
    };
    let price = item_cost(c, stat.id).filter(|_| !drafting).map(|gold| cost(c, &gold.to_string()));
    col()
        .w(if c.compact() { 44.0 } else { 47.0 })
        .shrink_by(0.0)
        .items_center()
        .gap(5.0)
        .help(describe(stat))
        .child(art)
        .child(
            col()
                .items_center()
                .gap(4.0)
                .opacity(if look == Look::Other { 0.55 } else { 1.0 })
                .children(price)
                .children((stat.wpa.is_some()).then(|| score(stat.wpa, stat.games, p))),
        )
}

/// The ring the site draws just outside whatever it recommends.
fn ring(color: Color) -> El {
    el().pin(Some(-2.5), Some(-2.5), Some(-2.5), Some(-2.5)).radius(10.5).border(1.5, color).inert()
}

// ---------------------------------------------------------------------------------------------
// Every slot
// ---------------------------------------------------------------------------------------------

/// The tables, or empty ones that ask for them once the player scrolls this far.
fn tables(c: &Ctx, report: &BuildReport) -> El {
    let (s, p) = (c.s, &c.p);
    if !report.slots.is_empty() {
        return overview(c, report);
    }
    if s.tables && !s.build_worker.is_pending() {
        // No item has been bought often enough.
        return el();
    }
    let empty = (0..3).map(|_| el().h(332.0).radius(12.0).fill(p.panel).border(1.0, p.line));
    col()
        .w_full()
        .pt(24.0)
        .gap(GAP)
        .child(text("Overview").font(ty::SECTION).color(p.muted))
        .child(el().w_full().grid_columns(&[share(); 3]).gap(GAP).children(empty))
        .on_visible(|s: &mut State, seen, _| {
            if seen {
                show_tables(s);
            }
        })
}

fn overview(c: &Ctx, report: &BuildReport) -> El {
    const ICON: f32 = 30.0;
    let p = &c.p;
    let context = match (&report.vs, &report.matchup) {
        (Some(vs), Some(Pro::Ready(()))) => format!("{} against {vs}", report.champion),
        _ if report.builds.is_empty() => "Best choices first".into(),
        _ => format!("Best items in each slot, across all {} builds", report.champion),
    };
    let dd = c.s.dd.as_deref();
    let mut tables = Vec::new();
    if !report.keystones.is_empty() {
        let art = |rune: &Stat| c.rune(&dd.map(|dd| dd.rune_icon(rune.id)).unwrap_or_default(), &rune.name, ICON);
        tables.push(choice_table("Keystone", "Picks", &report.keystones, art, p));
    }
    if !report.spells.is_empty() {
        let art = |spell: &Stat| c.spell(&dd.map(|dd| dd.spell_key(spell.id)).unwrap_or_default(), &spell.name, ICON);
        tables.push(choice_table("Spell", "Picks", &report.spells, art, p));
    }
    let slots = [Slot::Starter, Slot::Boots, Slot::First, Slot::Second, Slot::Third, Slot::Late];
    let slots = slots.iter().filter_map(|slot| report.slots.iter().find(|s| s.slot == *slot));
    tables.extend(slots.map(|slot| {
        choice_table(slot.slot.label(), "Buys", &slot.items, |item| c.item(item.id, &item.name, ICON), p)
    }));
    let out = col().w_full().pt(24.0).gap(GAP).child(
        row()
            .w_full()
            .items_baseline()
            .gap(12.0)
            .child(text("Overview").font(ty::SECTION).color(p.muted))
            .child(text(context).font(ty::LABEL).color(p.faint)),
    );
    out.child(el().w_full().grid_columns(&[share(); 3]).gap(GAP).items_stretch().children(tables))
}

/// `choices` arrive best first. As on the site, rare ones are left out unless there is nothing else.
fn choice_table(title: &str, count: &str, choices: &[Stat], art: impl Fn(&Stat) -> El, p: &Palette) -> El {
    const FIGURE_W: f32 = 52.0;
    let common = |s: &&Stat| s.games >= COMMON_GAMES;
    let any_common = choices.iter().any(|s| common(&s));
    let choices: Vec<&Stat> = choices.iter().filter(|s| !any_common || common(s)).take(TABLE_ROWS).collect();
    let number = |content: El| row().w(FIGURE_W).shrink_by(0.0).justify_end().items_center().gap(4.0).child(content);
    let head = row()
        .w_full()
        .h(44.0)
        .px(14.0)
        .gap(10.0)
        .items_center()
        .child(text(title).font(ty::BODY_STRONG).color(p.text).truncate().grow(1.0).shrink())
        .child(number(sort_mark(p)).child(text("WPA").font(ty::SMALL).color(p.text)))
        .child(number(text(count).font(ty::SMALL).color(p.muted)));
    let rows = choices.iter().enumerate().map(|(i, stat)| {
        let line = row().w_full().h(48.0).px(12.0).gap(10.0).items_center();
        let line = if i + 1 == choices.len() { line } else { line.border_sides([0.0, 0.0, 1.0, 0.0], p.rule) };
        line.child(art(stat))
            .child(text(&stat.name).font(ty::LABEL_STRONG).color(p.text).truncate().grow(1.0).shrink().help_when_truncated(&stat.name))
            .child(number(wpa_stat(stat.wpa, p)))
            .child(number(games_stat(stat.games, p)))
    });
    col().w_full().min_w(0.0).h_full().child(table_head(head, p)).child(table_body(p).grow(1.0).children(rows))
}

/// Stands in for the recommended builds when Coachless has none: what it does know about each choice.
fn no_builds(c: &Ctx, report: &BuildReport) -> El {
    const TITLE: &str = "Not enough data to recommend a build";
    let p = &c.p;
    let (champion, role) = (&report.champion, report.role.label().to_lowercase());
    let roles = (!report.available_roles.is_empty()).then(|| busier_roles(report, p));
    if !report.has_tables() {
        let body = match roles {
            Some(_) => format!("People do play {champion} in these roles:"),
            None => "Try an older patch, or choose more ranks.".into(),
        };
        return empty_state(TITLE, &body, roles, p);
    }
    let why = col()
        .gap(5.0)
        .child(text(TITLE).font(ty::HEADING).color(p.text))
        .child(text(format!("Here's what has worked best for {champion} {role} so far.")).font(ty::BODY).color(p.muted));
    let elsewhere = roles.map(|roles| {
        row().gap(12.0).items_center().child(text("Played more in").font(ty::LABEL).color(p.faint)).child(roles)
    });
    let notice = row()
        .w_full()
        .flex_wrap()
        .justify_between()
        .px(18.0)
        .py(16.0)
        .gap(14.0)
        .items_center()
        .radius(12.0)
        .fill(p.panel)
        .border(1.0, p.line)
        .child(why)
        .children(elsewhere);
    col().w_full().child(notice).child(overview(c, report))
}

fn busier_roles(report: &BuildReport, p: &Palette) -> El {
    row().flex_wrap().justify_center().shrink().gap(8.0).children(report.available_roles.iter().map(|r| {
        let role = r.role;
        pressable(
            row()
                .key(format!("pivot-{}", role.label()))
                .h(CONTROL_H)
                .px(14.0)
                .gap(9.0)
                .items_center()
                .radius(12.0)
                .fill(p.panel)
                .border(1.0, p.outline),
            p,
            move |s: &mut State| set_role(s, role),
        )
        .child(role_icon_el(role, 16.0, p.text))
        .child(text(role.label()).font(ty::LABEL_STRONG).color(p.text))
        .child(text(format!("{:.1}%", r.winrate)).font(ty::NUM_SMALL).color(winrate_color(r.winrate, p)))
        .child(text(format!("{} games", games(r.games))).font(ty::NUM_SMALL).color(p.faint))
    }))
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
