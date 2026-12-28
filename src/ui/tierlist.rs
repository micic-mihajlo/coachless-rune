//! Champion Tier List: dense, scannable table with real Riot champion portraits, lane SVG icons,
//! semantic tier pills, inline winrate bars, live instant search filtering, and Off-Meta toggle.

use rune::{Color, Cursor, El, col, el, row, text, text_input};

use crate::assets;
use crate::coachless::{Role, TierEntry};
use crate::ui::theme::{Palette, card, format_games, micro_pill, tier_badge, ty, wr_color};
use crate::ui::{
    State, champ_portrait, open_build_for, request_tier_list, role_segmented_bar,
};

/// Renders the Champion Tier List tab with instant filter, Off-Meta toggle, and clickable rows.
pub fn view_tierlist_tab(s: &State, p: &Palette) -> El {
    let dd_ver = s.dd_ver();
    let roles = role_segmented_bar("tlrole", &Role::ALL_WITH_ANY, s.tl_role, p, |st, r| {
        st.tl_role = r;
        request_tier_list(st);
    });

    let query = s.tl_search.text.trim().to_ascii_lowercase();
    let filtered: Vec<(usize, &TierEntry)> = s
        .tier_list
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            query.is_empty()
                || e.champion.to_ascii_lowercase().contains(&query)
                || e.champion_key.to_ascii_lowercase().contains(&query)
                || e.role.label().to_ascii_lowercase().contains(&query)
        })
        .collect();

    // Instant Search Input
    let search_box = row()
        .items_center()
        .gap(8.0)
        .px(10.0)
        .h(34.0)
        .w(210.0)
        .radius(9.0)
        .fill(p.surface1)
        .border(1.0, p.border_strong)
        .child(assets::ui_icon_el(&assets::icons::SEARCH, 14.0, p.text_faint))
        .child(
            text_input(&s.tl_search, ty::LABEL)
                .key("tl-search-input")
                .label("Filter champions")
                .placeholder("Filter champion...", p.text_faint)
                .color(p.text)
                .grow(1.0)
                .shrink()
                .on_edit(|st: &mut State| &mut st.tl_search),
        );

    // Off-Meta Only Toggle Pill
    let offmeta_toggle = row()
        .key("tl-offmeta-toggle")
        .role("button")
        .items_center()
        .gap(7.0)
        .px(12.0)
        .h(34.0)
        .radius(9.0)
        .fill(if s.off_meta_only {
            p.gold_soft
        } else {
            p.surface1
        })
        .border(
            1.0,
            if s.off_meta_only {
                p.gold_border
            } else {
                p.border_strong
            },
        )
        .hover(p.hover)
        .press(p.press)
        .cursor(Cursor::Pointer)
        .on_press(|st: &mut State| {
            st.off_meta_only = !st.off_meta_only;
            request_tier_list(st);
        })
        .child(assets::ui_icon_el(
            &assets::icons::SPARKLES,
            14.0,
            if s.off_meta_only {
                p.gold_bright
            } else {
                p.text_muted
            },
        ))
        .child(
            text(if s.off_meta_only {
                "Off-Meta Only"
            } else {
                "Off-Meta Filter"
            })
            .font(ty::LABEL_STRONG)
            .color(if s.off_meta_only {
                p.gold_bright
            } else {
                p.text_muted
            }),
        );

    // Table container
    let mut table = col().w_full();

    // Header row
    table = table.child(
        row()
            .w_full()
            .items_center()
            .px(16.0)
            .py(11.0)
            .fill(p.surface2)
            .border_sides([0.0, 0.0, 1.0, 0.0], p.border)
            .child(el().w(36.0).child(text("#").font(ty::MICRO).color(p.text_faint)))
            .child(
                el().grow(1.0)
                    .shrink()
                    .child(text("CHAMPION").font(ty::MICRO).color(p.text_faint)),
            )
            .child(el().w(86.0).child(text("ROLE").font(ty::MICRO).color(p.text_faint)))
            .child(
                el().w(58.0)
                    .center()
                    .child(text("TIER").font(ty::MICRO).color(p.text_faint)),
            )
            .child(
                el().w(104.0)
                    .child(text("WIN RATE").font(ty::MICRO).color(p.text_faint)),
            )
            .child(
                row()
                    .w(68.0)
                    .justify_end()
                    .child(text("PICK").font(ty::MICRO).color(p.text_faint)),
            )
            .child(
                row()
                    .w(68.0)
                    .justify_end()
                    .child(text("BAN").font(ty::MICRO).color(p.text_faint)),
            )
            .child(
                row()
                    .w(72.0)
                    .justify_end()
                    .child(text("GAMES").font(ty::MICRO).color(p.text_faint)),
            ),
    );

    if filtered.is_empty() {
        table = table.child(
            col()
                .w_full()
                .padding(40.0)
                .center()
                .gap(8.0)
                .child(
                    text(if s.loading {
                        "Loading Champion Tier List..."
                    } else {
                        "No champions match your filter."
                    })
                    .font(ty::BODY)
                    .color(p.text_muted),
                ),
        );
    } else {
        for (row_idx, (rank_idx, entry)) in filtered.iter().enumerate() {
            let cname = entry.champion.clone();
            let ckey = entry.champion_key.clone();
            let crole = entry.role;
            let rank_num = rank_idx + 1;
            let rank_color = match rank_num {
                1 => p.gold_bright,
                2 => Color::srgb(0xCBD5E1),
                3 => Color::srgb(0xD97706),
                _ => p.text_faint,
            };

            let wrc = wr_color(entry.winrate, p);
            let wr_bar_frac = (((entry.winrate - 45.0) / 11.0) as f32).clamp(0.12, 1.0);
            let stripe_bg = if row_idx % 2 == 1 {
                Color::srgba(0xFFFFFF04)
            } else {
                Color::TRANSPARENT
            };

            table = table.child(
                row()
                    .key(format!("tl-row-{rank_idx}"))
                    .role("button")
                    .w_full()
                    .items_center()
                    .px(16.0)
                    .py(9.0)
                    .fill(stripe_bg)
                    .border_sides([0.0, 0.0, 1.0, 0.0], p.border)
                    .hover(p.hover)
                    .press(p.press)
                    .cursor(Cursor::Pointer)
                    .on_press(move |st: &mut State| {
                        open_build_for(st, cname.clone(), ckey.clone(), crole);
                    })
                    .child(
                        el().w(36.0).child(
                            text(format!("{rank_num}"))
                                .font(if rank_num <= 3 {
                                    ty::MONO_MD
                                } else {
                                    ty::MONO_SM
                                })
                                .color(rank_color),
                        ),
                    )
                    .child(
                        row()
                            .grow(1.0)
                            .shrink()
                            .items_center()
                            .gap(10.0)
                            .child(champ_portrait(
                                &s.assets,
                                dd_ver,
                                &entry.champion_key,
                                &entry.champion,
                                34.0,
                                8.0,
                                if rank_num == 1 {
                                    p.gold_border
                                } else {
                                    p.border_strong
                                },
                                p,
                            ))
                            .child(
                                text(&entry.champion)
                                    .font(ty::BODY_STRONG)
                                    .color(p.text)
                                    .truncate(),
                            ),
                    )
                    .child(
                        row()
                            .w(86.0)
                            .items_center()
                            .gap(6.0)
                            .child(assets::role_icon_el(entry.role, 14.0, p.text_faint))
                            .child(
                                text(entry.role.label())
                                    .font(ty::LABEL)
                                    .color(p.text_muted),
                            ),
                    )
                    .child(el().w(58.0).center().child(tier_badge(&entry.tier, p)))
                    .child(
                        col()
                            .w(104.0)
                            .gap(3.0)
                            .child(
                                text(format!("{:.2}%", entry.winrate))
                                    .font(ty::MONO_MD)
                                    .color(wrc),
                            )
                            .child(
                                el().w(78.0)
                                    .h(3.5)
                                    .radius(2.0)
                                    .fill(p.surface3)
                                    .child(el().w(78.0 * wr_bar_frac).h(3.5).radius(2.0).fill(wrc)),
                            ),
                    )
                    .child(
                        row().w(68.0).justify_end().child(
                            text(format!("{:.1}%", entry.pick_rate))
                                .font(ty::MONO_SM)
                                .color(p.text_muted),
                        ),
                    )
                    .child(
                        row().w(68.0).justify_end().child(
                            text(format!("{:.1}%", entry.ban_rate))
                                .font(ty::MONO_SM)
                                .color(p.text_muted),
                        ),
                    )
                    .child(
                        row().w(72.0).justify_end().child(
                            text(format_games(entry.games))
                                .font(ty::MONO_SM)
                                .color(p.text_faint),
                        ),
                    ),
            );
        }
    }

    col()
        .w_full()
        .gap(16.0)
        .child(
            row()
                .w_full()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(12.0)
                .child(
                    col()
                        .gap(3.0)
                        .child(
                            row()
                                .items_center()
                                .gap(9.0)
                                .child(assets::ui_icon_el(&assets::icons::TROPHY, 20.0, p.gold))
                                .child(text("Champion Tier List").font(ty::PAGE_TITLE).color(p.text))
                                .child(micro_pill(
                                    format!("{} PICKS", filtered.len()),
                                    p.text_muted,
                                    p.surface2,
                                    p.border,
                                )),
                        )
                        .child(
                            text("Click any champion row to jump straight into its Coachless WPA build")
                                .font(ty::LABEL)
                                .color(p.text_muted),
                        ),
                )
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(search_box)
                        .child(offmeta_toggle),
                ),
        )
        .child(roles)
        .child(card(p).w_full().clip_rounded(14.0).child(table))
}
