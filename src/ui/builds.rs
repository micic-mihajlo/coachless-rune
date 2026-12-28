//! Builds & Matchups view: full-bleed Champion Splash Art hero banner, real Item progression,
//! glowing Keystone & Rune trees, Summoner Spell duos, Stat Shards, and WPA impact bars.

use rune::{Cursor, El, col, el, row, text};

use crate::assets;
use crate::coachless::{BuildReport, RecommendedBuild, Role};
use crate::ui::theme::{
    Palette, card, format_games, micro_pill, pill, tier_badge, ty, wpa_color, wr_color,
};
use crate::ui::{
    PickerMode, State, champ_portrait, item_icon_tile, open_picker, request_builds,
    role_segmented_bar, rune_icon_circle, shard_icon_circle, spell_icon_tile, splash_backdrop,
};

/// Renders the full Builds & Matchups tab with role bar, visual champion/matchup triggers, and report.
pub fn view_builds_tab(s: &State, p: &Palette) -> El {
    let roles = role_segmented_bar("brole", &Role::ALL_PLAYABLE, s.role, p, |st, r| {
        st.role = r;
        request_builds(st);
    });

    let dd_ver = s.dd_ver();
    let champ_label = if s.champ_name.is_empty() {
        "Choose Champion"
    } else {
        s.champ_name.as_str()
    };

    // Visual Champion Picker trigger chip
    let champ_btn = row()
        .key("pick-champ-btn")
        .role("button")
        .items_center()
        .gap(8.0)
        .pl(5.0)
        .pr(10.0)
        .py(4.5)
        .radius(9.0)
        .fill(p.surface1)
        .border(1.0, p.gold_border)
        .hover(p.hover)
        .press(p.press)
        .cursor(Cursor::Pointer)
        .on_press(|st: &mut State| open_picker(st, PickerMode::Champion))
        .child(champ_portrait(
            &s.assets,
            dd_ver,
            &s.champ_key,
            champ_label,
            24.0,
            6.0,
            p.gold_border,
            p,
        ))
        .child(text(champ_label).font(ty::LABEL_STRONG).color(p.text))
        .child(assets::ui_icon_el(
            &assets::icons::CHEVRON_DOWN,
            13.0,
            p.text_muted,
        ));

    // Visual Matchup ("vs") trigger chip with quick clear button
    let has_vs = !s.vs_name.trim().is_empty();
    let mut vs_row = row()
        .key("pick-vs-btn")
        .role("button")
        .items_center()
        .gap(7.0)
        .pl(if has_vs { 5.0 } else { 10.0 })
        .pr(10.0)
        .py(if has_vs { 4.5 } else { 7.5 })
        .radius(9.0)
        .fill(if has_vs { p.coral_soft } else { p.surface1 })
        .border(1.0, if has_vs { p.coral_border } else { p.border })
        .hover(p.hover)
        .press(p.press)
        .cursor(Cursor::Pointer)
        .on_press(|st: &mut State| open_picker(st, PickerMode::Matchup));

    if has_vs {
        vs_row = vs_row
            .child(champ_portrait(
                &s.assets,
                dd_ver,
                &s.vs_key,
                &s.vs_name,
                24.0,
                6.0,
                p.coral_border,
                p,
            ))
            .child(
                text(format!("vs {}", s.vs_name))
                    .font(ty::LABEL_STRONG)
                    .color(p.coral),
            );
    } else {
        vs_row = vs_row
            .child(assets::ui_icon_el(&assets::icons::SHIELD, 14.0, p.text_faint))
            .child(text("vs Any Enemy").font(ty::LABEL).color(p.text_muted));
    }

    let mut controls_right = row().items_center().gap(8.0).child(champ_btn).child(vs_row);
    if has_vs {
        controls_right = controls_right.child(
            el().key("clear-vs-btn")
                .role("button")
                .size(32.0, 32.0)
                .radius(8.0)
                .fill(p.surface1)
                .border(1.0, p.border)
                .hover(p.hover)
                .hover_border(p.coral_border)
                .center()
                .cursor(Cursor::Pointer)
                .on_press(|st: &mut State| {
                    st.vs_name.clear();
                    st.vs_key.clear();
                    request_builds(st);
                })
                .child(assets::ui_icon_el(&assets::icons::CLOSE, 14.0, p.text_muted)),
        );
    }

    controls_right = controls_right.child(
        el().key("refresh-builds-btn")
            .role("button")
            .size(32.0, 32.0)
            .radius(8.0)
            .fill(p.surface1)
            .border(1.0, p.border)
            .hover(p.hover)
            .hover_border(p.border_strong)
            .center()
            .cursor(Cursor::Pointer)
            .on_press(|st: &mut State| request_builds(st))
            .child(assets::ui_icon_el(
                &assets::icons::REFRESH,
                14.0,
                if s.loading { p.gold } else { p.text_muted },
            )),
    );

    let body = if let Some(ref err) = s.error {
        el().w_full()
            .padding(16.0)
            .radius(12.0)
            .fill(p.coral_soft)
            .border(1.0, p.coral_border)
            .child(text(err).font(ty::BODY).color(p.coral).wrap())
    } else if let Some(ref rep) = s.builds {
        render_build_report(s, rep, p)
    } else {
        card(p)
            .w_full()
            .padding(44.0)
            .center()
            .child(
                col()
                    .items_center()
                    .gap(10.0)
                    .child(assets::ui_icon_el(&assets::icons::SPARKLES, 24.0, p.gold))
                    .child(
                        text(if s.loading {
                            "Fetching live Coachless WPA data..."
                        } else {
                            "Pick a champion above to inspect Coachless WPA builds."
                        })
                        .font(ty::BODY)
                        .color(p.text_muted),
                    ),
            )
    };

    col()
        .w_full()
        .gap(16.0)
        .child(
            row()
                .w_full()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(10.0)
                .child(roles)
                .child(controls_right),
        )
        .child(body)
}

/// Renders a complete Coachless BuildReport (shared by both Builds tab and Live Champ Select tab).
pub fn render_build_report(s: &State, report: &BuildReport, p: &Palette) -> El {
    let dd_ver = s.dd_ver();
    let mut stack = col().w_full().gap(14.0);

    // 1. Full-bleed Champion Splash Art Hero Banner
    stack = stack.child(view_hero_banner(s, report, dd_ver, p));

    // Optional informational note (e.g. Coachless Pro fallback)
    if let Some(ref note) = report.note {
        stack = stack.child(
            row()
                .w_full()
                .items_center()
                .gap(10.0)
                .px(14.0)
                .py(10.0)
                .radius(10.0)
                .fill(p.surface1)
                .border(1.0, p.gold_border)
                .child(assets::ui_icon_el(&assets::icons::SPARKLES, 14.0, p.gold))
                .child(text(note).font(ty::LABEL).color(p.text_muted).wrap()),
        );
    }

    // 2. Summoner Spells Strip with Real Spell Icons
    if !report.spell_duos.is_empty() {
        let mut spells_wrap = row().flex_wrap().items_center().gap(8.0);
        for (idx, sd) in report.spell_duos.iter().take(3).enumerate() {
            let mut icon_pair = row().items_center().gap(4.0);
            for (si, spell_name) in sd.spells.iter().enumerate() {
                let spell_key = sd.spell_keys.get(si).map(String::as_str).unwrap_or("");
                icon_pair = icon_pair.child(spell_icon_tile(
                    &s.assets,
                    dd_ver,
                    spell_key,
                    spell_name,
                    26.0,
                    p,
                ));
            }
            let pair_label = sd.spells.join(" + ");
            let wpa_val = sd.wpa.unwrap_or(0.0);
            let wpa_txt = sd
                .wpa
                .map(|w| format!("{w:+.2} WPA"))
                .unwrap_or_else(|| "—".into());
            let is_top = idx == 0;

            spells_wrap = spells_wrap.child(
                row()
                    .items_center()
                    .gap(9.0)
                    .px(10.0)
                    .py(7.0)
                    .radius(10.0)
                    .fill(if is_top { p.surface2 } else { p.surface1 })
                    .border(1.0, if is_top { p.emerald_border } else { p.border })
                    .child(icon_pair)
                    .child(
                        col()
                            .gap(1.0)
                            .child(text(pair_label).font(ty::LABEL_STRONG).color(p.text))
                            .child(
                                row()
                                    .items_center()
                                    .gap(6.0)
                                    .child(
                                        text(wpa_txt)
                                            .font(ty::MONO_SM)
                                            .color(wpa_color(wpa_val, p)),
                                    )
                                    .child(
                                        text(format!("· {}", format_games(sd.games)))
                                            .font(ty::MONO_SM)
                                            .color(p.text_faint),
                                    ),
                            ),
                    ),
            );
        }

        stack = stack.child(
            card(p)
                .w_full()
                .px(16.0)
                .py(12.0)
                .child(
                    row()
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(10.0)
                        .child(
                            col()
                                .gap(2.0)
                                .child(
                                    text("SUMMONER SPELLS")
                                        .font(ty::MICRO)
                                        .color(p.text_faint),
                                )
                                .child(
                                    text("Highest Win Probability Added")
                                        .font(ty::LABEL)
                                        .color(p.text_muted),
                                ),
                        )
                        .child(spells_wrap),
                ),
        );
    }

    // 3. Empty state with 1-click Role Pivots (using backend's `available_roles`)
    if report.builds.is_empty() {
        let mut pivot_row = row().flex_wrap().items_center().justify_center().gap(8.0);
        for rs in &report.available_roles {
            let target_role = rs.role;
            pivot_row = pivot_row.child(
                row()
                    .key(format!("pivot-{}", rs.role.label()))
                    .role("button")
                    .items_center()
                    .gap(7.0)
                    .px(12.0)
                    .py(8.0)
                    .radius(9.0)
                    .fill(p.surface2)
                    .border(1.0, p.gold_border)
                    .hover(p.hover)
                    .cursor(Cursor::Pointer)
                    .on_press(move |st: &mut State| {
                        st.role = target_role;
                        request_builds(st);
                    })
                    .child(assets::role_icon_el(rs.role, 14.0, p.gold))
                    .child(text(rs.role.label()).font(ty::LABEL_STRONG).color(p.text))
                    .child(
                        text(format!("{:.1}% WR", rs.winrate))
                            .font(ty::MONO_SM)
                            .color(wr_color(rs.winrate, p)),
                    )
                    .child(
                        text(format!("({})", format_games(rs.games)))
                            .font(ty::MONO_SM)
                            .color(p.text_faint),
                    ),
            );
        }

        let mut empty = col()
            .w_full()
            .padding(32.0)
            .center()
            .gap(10.0)
            .child(
                text(format!(
                    "No single-patch builds for {} {}",
                    report.champion,
                    report.role.label()
                ))
                .font(ty::CARD_TITLE)
                .color(p.text),
            )
            .child(
                text(if report.available_roles.is_empty() {
                    "Try switching Role, Rank Bracket, or clearing the Matchup filter."
                } else {
                    "Switch directly to a viable role for this champion:"
                })
                .font(ty::LABEL)
                .color(p.text_muted),
            );
        if !report.available_roles.is_empty() {
            empty = empty.child(pivot_row);
        }
        return stack.child(card(p).w_full().child(empty));
    }

    // 4. Recommended Build Cards
    for (idx, b) in report.builds.iter().enumerate() {
        stack = stack.child(view_build_card(s, b, idx == 0, dd_ver, p));
    }

    stack
}

fn view_hero_banner(s: &State, report: &BuildReport, dd_ver: &str, p: &Palette) -> El {
    let top_build = report.builds.first();

    let mut badges = row().flex_wrap().items_center().gap(7.0).child(
        row()
            .items_center()
            .gap(5.0)
            .px(9.0)
            .py(4.0)
            .radius(7.0)
            .fill(p.sky_soft)
            .border(1.0, p.sky_border)
            .child(assets::role_icon_el(report.role, 13.0, p.sky))
            .child(text(report.role.label()).font(ty::LABEL_STRONG).color(p.sky)),
    );

    if let Some(ref enemy) = report.vs {
        let vs_key = report
            .vs_key
            .as_deref()
            .unwrap_or_else(|| s.vs_key.as_str());
        badges = badges.child(
            row()
                .items_center()
                .gap(6.0)
                .pl(4.0)
                .pr(9.0)
                .py(3.0)
                .radius(7.0)
                .fill(p.coral_soft)
                .border(1.0, p.coral_border)
                .child(champ_portrait(
                    &s.assets,
                    dd_ver,
                    vs_key,
                    enemy,
                    18.0,
                    5.0,
                    p.coral_border,
                    p,
                ))
                .child(
                    text(format!("vs {enemy}"))
                        .font(ty::LABEL_STRONG)
                        .color(p.coral),
                ),
        );
    }

    let mut stat_panel = col()
        .px(16.0)
        .py(12.0)
        .gap(5.0)
        .radius(12.0)
        .fill(p.surface_glass)
        .backdrop_blur(12.0)
        .border(1.0, p.border_strong)
        .items_end();

    if let Some(tb) = top_build {
        stat_panel = stat_panel
            .child(
                row()
                    .items_center()
                    .gap(8.0)
                    .child(tier_badge(&tb.tier, p))
                    .child(
                        text(format!("{:.2}%", tb.winrate))
                            .font(ty::METRIC_LG)
                            .color(wr_color(tb.winrate, p)),
                    ),
            )
            .child(
                text(format!("{} games analyzed", format_games(tb.games)))
                    .font(ty::MONO_SM)
                    .color(p.text_muted),
            );
    } else {
        stat_panel = stat_panel.child(micro_pill(
            "COACHLESS WPA",
            p.emerald,
            p.emerald_soft,
            p.emerald_border,
        ));
    }
    stat_panel = stat_panel.child(
        text(format!("Patch {}  •  {}", report.patch, report.rank))
            .font(ty::LABEL)
            .color(p.text_faint),
    );

    el().key(format!("hero-{}", report.champion_key))
        .w_full()
        .min_h(168.0)
        .radius(16.0)
        .continuous_corners()
        .clip_rounded(16.0)
        .fill(p.surface1)
        .border_gradient(1.0, p.gold_border, p.border_bottom)
        .shadow(12.0, 32.0, p.shadow_deep)
        // Layer 1: Full-bleed Champion Splash Art + directional dark scrim
        .child(splash_backdrop(&s.assets, &report.champion_key, 16.0, p))
        // Layer 2: Crisp Foreground Content
        .child(
            row()
                .w_full()
                .h_full()
                .items_center()
                .justify_between()
                .gap(16.0)
                .px(22.0)
                .py(20.0)
                .child(
                    row()
                        .items_center()
                        .gap(16.0)
                        .grow(1.0)
                        .shrink()
                        .child(
                            el().key("hero-portrait-btn")
                                .role("button")
                                .cursor(Cursor::Pointer)
                                .hover_scale(1.03)
                                .on_press(|st: &mut State| open_picker(st, PickerMode::Champion))
                                .child(champ_portrait(
                                    &s.assets,
                                    dd_ver,
                                    &report.champion_key,
                                    &report.champion,
                                    74.0,
                                    14.0,
                                    p.gold,
                                    p,
                                )),
                        )
                        .child(
                            col()
                                .gap(5.0)
                                .shrink()
                                .child(
                                    row()
                                        .items_center()
                                        .gap(10.0)
                                        .child(
                                            text(&report.champion)
                                                .font(ty::HERO)
                                                .color(p.text)
                                                .truncate(),
                                        ),
                                )
                                .child(
                                    text(if report.champion_title.is_empty() {
                                        "Click portrait to switch champion"
                                    } else {
                                        report.champion_title.as_str()
                                    })
                                    .font(ty::LABEL.italic())
                                    .color(p.gold_bright)
                                    .truncate(),
                                )
                                .child(el().pt(3.0).child(badges)),
                        ),
                )
                .child(stat_panel),
        )
}

fn view_build_card(
    s: &State,
    b: &RecommendedBuild,
    is_primary: bool,
    dd_ver: &str,
    p: &Palette,
) -> El {
    // Header: Glowing Keystone + Name + Tier + Win Rate
    let mut title_badges = row()
        .items_center()
        .gap(8.0)
        .child(text(&b.keystone).font(ty::CARD_TITLE).color(p.text))
        .child(tier_badge(&b.tier, p));
    if b.most_popular {
        title_badges = title_badges.child(micro_pill(
            "MOST POPULAR",
            p.gold,
            p.gold_soft,
            p.gold_border,
        ));
    }

    let trees_line = row()
        .items_center()
        .gap(6.0)
        .child(rune_icon_circle(
            &s.assets,
            &b.primary_tree_icon,
            &b.primary_tree,
            18.0,
            false,
            p,
        ))
        .child(text(&b.primary_tree).font(ty::LABEL).color(p.text_muted))
        .child(text("+").font(ty::LABEL).color(p.text_faint))
        .child(rune_icon_circle(
            &s.assets,
            &b.secondary_tree_icon,
            &b.secondary_tree,
            18.0,
            false,
            p,
        ))
        .child(text(&b.secondary_tree).font(ty::LABEL).color(p.text_muted));

    let card_header = row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(12.0)
        .pb(14.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border)
        .child(
            row()
                .items_center()
                .gap(12.0)
                .child(rune_icon_circle(
                    &s.assets,
                    &b.keystone_icon,
                    &b.keystone,
                    48.0,
                    true,
                    p,
                ))
                .child(col().gap(4.0).child(title_badges).child(trees_line)),
        )
        .child(
            col()
                .items_end()
                .gap(2.0)
                .child(
                    text(format!("{:.2}% WR", b.winrate))
                        .font(ty::METRIC_LG)
                        .color(wr_color(b.winrate, p)),
                )
                .child(
                    text(format!("{} games", format_games(b.games)))
                        .font(ty::MONO_SM)
                        .color(p.text_muted),
                ),
        );

    // Left Column: Starting Items -> 1st Core -> 2nd Core with real Item Icons
    let mut starters_row = row().flex_wrap().items_center().gap(8.0);
    if b.starters.is_empty() {
        starters_row = starters_row.child(text("Standard starter").font(ty::LABEL).color(p.text_faint));
    } else {
        for (i, name) in b.starters.iter().enumerate() {
            let id = b.starter_ids.get(i).copied().unwrap_or(0);
            starters_row = starters_row.child(
                row()
                    .items_center()
                    .gap(7.0)
                    .pr(9.0)
                    .pl(4.0)
                    .py(4.0)
                    .radius(8.0)
                    .fill(p.surface2)
                    .border(1.0, p.border)
                    .child(item_icon_tile(&s.assets, dd_ver, id, name, 28.0, p.border_strong, p))
                    .child(text(name).font(ty::LABEL).color(p.text)),
            );
        }
    }

    let core_path = row()
        .w_full()
        .items_center()
        .gap(10.0)
        .child(
            row()
                .grow(1.0)
                .shrink()
                .items_center()
                .gap(10.0)
                .px(10.0)
                .py(9.0)
                .radius(10.0)
                .fill(p.surface2)
                .border(1.0, p.gold_border)
                .child(item_icon_tile(
                    &s.assets,
                    dd_ver,
                    b.first_item_id,
                    &b.first_item,
                    42.0,
                    p.gold_border,
                    p,
                ))
                .child(
                    col()
                        .gap(2.0)
                        .shrink()
                        .child(text("1ST CORE").font(ty::MICRO).color(p.gold))
                        .child(
                            text(&b.first_item)
                                .font(ty::BODY_STRONG)
                                .color(p.text)
                                .truncate(),
                        ),
                ),
        )
        .child(assets::ui_icon_el(
            &assets::icons::CHEVRON_RIGHT,
            16.0,
            p.text_faint,
        ))
        .child(
            row()
                .grow(1.0)
                .shrink()
                .items_center()
                .gap(10.0)
                .px(10.0)
                .py(9.0)
                .radius(10.0)
                .fill(p.surface2)
                .border(1.0, p.border_strong)
                .child(item_icon_tile(
                    &s.assets,
                    dd_ver,
                    b.second_item_id,
                    &b.second_item,
                    42.0,
                    p.border_strong,
                    p,
                ))
                .child(
                    col()
                        .gap(2.0)
                        .shrink()
                        .child(text("2ND CORE").font(ty::MICRO).color(p.text_faint))
                        .child(
                            text(&b.second_item)
                                .font(ty::BODY_STRONG)
                                .color(p.text)
                                .truncate(),
                        ),
                ),
        );

    let items_col = col()
        .grow(1.0)
        .shrink()
        .gap(10.0)
        .child(text("ITEM PROGRESSION").font(ty::MICRO).color(p.text_faint))
        .child(core_path)
        .child(
            col()
                .gap(6.0)
                .child(text("STARTING ITEMS").font(ty::MICRO).color(p.text_faint))
                .child(starters_row),
        );

    // Right Column: Selected Runes (with real icons) + Stat Shards (with real StatMod icons)
    let mut rune_chips = row().flex_wrap().gap(6.0);
    if !b.selected_rune_icons.is_empty() {
        for (i, (rname, rpath)) in b.selected_rune_icons.iter().enumerate() {
            let is_ks = i == 0;
            rune_chips = rune_chips.child(
                row()
                    .items_center()
                    .gap(6.0)
                    .pl(4.0)
                    .pr(9.0)
                    .py(4.0)
                    .radius(8.0)
                    .fill(if is_ks { p.gold_soft } else { p.surface2 })
                    .border(1.0, if is_ks { p.gold_border } else { p.border })
                    .child(rune_icon_circle(&s.assets, rpath, rname, 22.0, false, p))
                    .child(
                        text(rname)
                            .font(if is_ks { ty::LABEL_STRONG } else { ty::LABEL })
                            .color(if is_ks { p.gold_bright } else { p.text }),
                    ),
            );
        }
    } else {
        for rname in &b.selected_runes {
            rune_chips = rune_chips.child(pill(rname, p.text, p.surface2, p.border));
        }
    }

    let mut shards_row = row().flex_wrap().items_center().gap(7.0);
    for sh in &b.selected_shards {
        shards_row = shards_row.child(
            row()
                .items_center()
                .gap(6.0)
                .pl(4.0)
                .pr(9.0)
                .py(3.5)
                .radius(20.0)
                .fill(p.surface2)
                .border(1.0, p.border)
                .child(shard_icon_circle(&s.assets, sh, 20.0, p))
                .child(text(sh).font(ty::LABEL).color(p.text_muted)),
        );
    }

    let runes_col = col()
        .grow(1.0)
        .shrink()
        .gap(10.0)
        .child(text("RUNE PAGE").font(ty::MICRO).color(p.text_faint))
        .child(rune_chips)
        .child(
            col()
                .gap(6.0)
                .child(text("STAT SHARDS").font(ty::MICRO).color(p.text_faint))
                .child(shards_row),
        );

    // Bottom Section: Highest WPA Runes with icons and clean proportional bars
    let mut wpa_rows = col().w_full().gap(6.0);
    let max_wpa = b
        .top_wpa_runes
        .iter()
        .map(|r| r.wpa.abs())
        .fold(1.0_f64, f64::max);

    for rs in b.top_wpa_runes.iter().take(4) {
        let frac = ((rs.wpa.abs() / max_wpa) as f32).clamp(0.08, 1.0);
        let bar_w = 132.0 * frac;
        let col_bar = wpa_color(rs.wpa, p);
        wpa_rows = wpa_rows.child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(10.0)
                .px(10.0)
                .py(6.5)
                .radius(8.0)
                .fill(p.surface2)
                .border(1.0, p.border)
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .shrink()
                        .child(rune_icon_circle(&s.assets, &rs.icon, &rs.name, 22.0, false, p))
                        .child(text(&rs.name).font(ty::LABEL_STRONG).color(p.text).truncate()),
                )
                .child(
                    row()
                        .items_center()
                        .gap(10.0)
                        .child(
                            el().w(132.0)
                                .h(5.0)
                                .radius(3.0)
                                .fill(p.surface3)
                                .child(el().w(bar_w).h(5.0).radius(3.0).fill(col_bar)),
                        )
                        .child(
                            row().w(80.0).justify_end().child(
                                text(format!("{:+.2} WPA", rs.wpa))
                                    .font(ty::MONO_SM)
                                    .color(col_bar),
                            ),
                        )
                        .child(
                            row().w(58.0).justify_end().child(
                                text(format_games(rs.games))
                                    .font(ty::MONO_SM)
                                    .color(p.text_faint),
                            ),
                        ),
                ),
        );
    }

    let mut outer = card(p)
        .w_full()
        .px(18.0)
        .py(16.0);
    if is_primary {
        outer = outer.border_gradient(1.0, p.border_strong, p.border_bottom);
    }

    outer.child(
        col()
            .w_full()
            .gap(14.0)
            .child(card_header)
            .child(
                el().w_full()
                    .auto_fit_columns(360.0)
                    .gap(18.0)
                    .child(items_col)
                    .child(runes_col),
            )
            .child(
                col()
                    .w_full()
                    .gap(7.0)
                    .pt(12.0)
                    .border_sides([1.0, 0.0, 0.0, 0.0], p.border)
                    .child(
                        row()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                text("HIGHEST WPA RUNES")
                                    .font(ty::MICRO)
                                    .color(p.text_faint),
                            )
                            .child(
                                text("Win Probability Added vs Baseline")
                                    .font(ty::LABEL)
                                    .color(p.text_faint),
                            ),
                    )
                    .child(wpa_rows),
            ),
    )
}
