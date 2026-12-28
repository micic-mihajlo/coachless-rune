//! Off-Meta Roulette: splash-art cards for spicy high-winrate, low-pickrate picks plus an
//! animated multi-step roulette spinner (`Tx::wake_at`) that lands on a glowing spotlight winner.

use rune::tok::motion;
use rune::{Align, Color, Cursor, El, SurfaceFit, Tx, col, el, row, text};

use crate::assets;
use crate::coachless::{FunBuildEntry, Role};
use crate::ui::theme::{Palette, card, format_games, micro_pill, ty, wr_color};
use crate::ui::{
    RouletteAnim, State, champ_portrait, item_icon_tile, open_build_for, request_fun_builds,
    role_segmented_bar, rune_icon_circle, splash_backdrop, start_roulette_spin,
};

/// Renders the Off-Meta Roulette tab with Spin button, spotlight winner banner, and splash grid.
pub fn view_roulette_tab(s: &State, p: &Palette) -> El {
    let is_spinning = matches!(s.roulette_anim, RouletteAnim::Spinning { .. });
    let dd_ver = s.dd_ver();

    let roles = role_segmented_bar("frole", &Role::ALL_WITH_ANY, s.fun_role, p, |st, r| {
        st.fun_role = r;
        st.roulette_pick = None;
        st.roulette_anim = RouletteAnim::Idle;
        request_fun_builds(st);
    });

    // Bespoke Hextech Gold "Spin Roulette" button with dice icon & press feedback
    let spin_btn = row()
        .key("spin-roulette-btn")
        .role("button")
        .items_center()
        .gap(9.0)
        .px(18.0)
        .py(10.0)
        .radius(10.0)
        .fill(p.gold)
        .gradient(p.gold_bright, p.gold)
        .border(1.0, Color::srgba(0xFFFFFF45))
        .shadow(6.0, 20.0, Color::srgba(0xD4AF6A44))
        .hover_brightness(1.08)
        .press_brightness(0.94)
        .hover_scale(1.02)
        .cursor(Cursor::Pointer)
        .on_press(|st: &mut State, tx: &mut Tx| start_roulette_spin(st, tx))
        .child(assets::ui_icon_el(
            &assets::icons::DICE,
            17.0,
            Color::srgb(0x0B0C10),
        ))
        .child(
            text(if is_spinning {
                "Spinning..."
            } else {
                "Spin Roulette"
            })
            .font(ty::BODY_STRONG)
            .color(Color::srgb(0x0B0C10)),
        );

    let mut content = col().w_full().gap(16.0);

    // Spotlight Winner Hero Card
    if let Some(idx) = s.roulette_pick
        && let Some(pick) = s.fun_builds.get(idx)
    {
        content = content.child(view_winner_spotlight(s, pick, is_spinning, dd_ver, p));
    }

    if s.fun_builds.is_empty() {
        content = content.child(
            card(p)
                .w_full()
                .padding(44.0)
                .center()
                .child(
                    col()
                        .items_center()
                        .gap(10.0)
                        .child(assets::ui_icon_el(&assets::icons::FLAME, 26.0, p.gold))
                        .child(
                            text(if s.loading {
                                "Scouting hidden off-meta builds..."
                            } else {
                                "No off-meta builds matched this role filter."
                            })
                            .font(ty::BODY)
                            .color(p.text_muted),
                        ),
                ),
        );
    } else {
        // Responsive 2- or 3-column splash art card grid
        let mut grid = el()
            .w_full()
            .auto_fit_columns(270.0)
            .gap(14.0);

        for (i, item) in s.fun_builds.iter().enumerate() {
            let selected = s.roulette_pick == Some(i);
            grid = grid.child(view_offmeta_card(s, item, i, selected, dd_ver, p));
        }
        content = content.child(grid);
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
                                .gap(8.0)
                                .child(assets::ui_icon_el(&assets::icons::FLAME, 20.0, p.gold))
                                .child(text("Off-Meta Roulette").font(ty::PAGE_TITLE).color(p.text)),
                        )
                        .child(
                            text("Hidden gems with ≥51% winrate and ≤2.5% pickrate — spin for your next pocket pick")
                                .font(ty::LABEL)
                                .color(p.text_muted),
                        ),
                )
                .child(spin_btn),
        )
        .child(roles)
        .child(content)
}

fn view_winner_spotlight(
    s: &State,
    pick: &FunBuildEntry,
    is_spinning: bool,
    dd_ver: &str,
    p: &Palette,
) -> El {
    let cname = pick.champion.clone();
    let ckey = pick.champion_key.clone();
    let crole = pick.role;

    let build_preview = row()
        .items_center()
        .gap(8.0)
        .px(10.0)
        .py(7.0)
        .radius(10.0)
        .fill(p.surface_glass)
        .backdrop_blur(10.0)
        .border(1.0, p.border_strong)
        .child(rune_icon_circle(
            &s.assets,
            &pick.keystone_icon,
            &pick.keystone,
            32.0,
            true,
            p,
        ))
        .child(item_icon_tile(
            &s.assets,
            dd_ver,
            pick.first_item_id,
            &pick.first_item,
            32.0,
            p.gold_border,
            p,
        ))
        .child(assets::ui_icon_el(
            &assets::icons::CHEVRON_RIGHT,
            13.0,
            p.text_faint,
        ))
        .child(item_icon_tile(
            &s.assets,
            dd_ver,
            pick.second_item_id,
            &pick.second_item,
            32.0,
            p.border_strong,
            p,
        ));

    let play_btn = row()
        .key("play-roulette-winner")
        .role("button")
        .items_center()
        .gap(7.0)
        .px(16.0)
        .py(10.0)
        .radius(9.0)
        .fill(p.gold)
        .gradient(p.gold_bright, p.gold)
        .hover_brightness(1.08)
        .press_brightness(0.94)
        .cursor(Cursor::Pointer)
        .on_press(move |st: &mut State| open_build_for(st, cname.clone(), ckey.clone(), crole))
        .child(
            text("Play This Build")
                .font(ty::BODY_STRONG)
                .color(Color::srgb(0x0B0C10)),
        )
        .child(assets::ui_icon_el(
            &assets::icons::CHEVRON_RIGHT,
            15.0,
            Color::srgb(0x0B0C10),
        ));

    el().key("roulette-spotlight")
        .w_full()
        .min_h(152.0)
        .radius(16.0)
        .continuous_corners()
        .clip_rounded(16.0)
        .fill(p.surface1)
        .border(1.5, p.gold)
        .shadow(12.0, 32.0, Color::srgba(0xD4AF6A2E))
        .motion(motion::SNAPPY)
        .child(splash_backdrop(&s.assets, &pick.champion_key, 16.0, p))
        .child(
            row()
                .w_full()
                .h_full()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(16.0)
                .px(20.0)
                .py(18.0)
                .child(
                    row()
                        .items_center()
                        .gap(15.0)
                        .grow(1.0)
                        .shrink()
                        .child(champ_portrait(
                            &s.assets,
                            dd_ver,
                            &pick.champion_key,
                            &pick.champion,
                            66.0,
                            13.0,
                            p.gold,
                            p,
                        ))
                        .child(
                            col()
                                .gap(5.0)
                                .shrink()
                                .child(
                                    row()
                                        .items_center()
                                        .gap(7.0)
                                        .child(micro_pill(
                                            if is_spinning {
                                                "ROLLING..."
                                            } else {
                                                "ROULETTE WINNER"
                                            },
                                            p.gold_bright,
                                            p.gold_soft,
                                            p.gold_border,
                                        ))
                                        .child(
                                            row()
                                                .items_center()
                                                .gap(4.0)
                                                .px(8.0)
                                                .py(2.5)
                                                .radius(5.0)
                                                .fill(p.sky_soft)
                                                .border(1.0, p.sky_border)
                                                .child(assets::role_icon_el(pick.role, 12.0, p.sky))
                                                .child(
                                                    text(pick.role.label())
                                                        .font(ty::MICRO)
                                                        .color(p.sky),
                                                ),
                                        ),
                                )
                                .child(
                                    row()
                                        .items_center()
                                        .gap(12.0)
                                        .child(
                                            text(&pick.champion)
                                                .font(ty::PAGE_TITLE)
                                                .color(p.text),
                                        )
                                        .child(
                                            text(format!("{:.2}% WR", pick.winrate))
                                                .font(ty::METRIC_LG)
                                                .color(wr_color(pick.winrate, p)),
                                        ),
                                )
                                .child(
                                    text(format!(
                                        "{}  •  {} → {}  •  {:.2}% PR ({} games)",
                                        pick.keystone,
                                        pick.first_item,
                                        pick.second_item,
                                        pick.pick_rate,
                                        format_games(pick.games)
                                    ))
                                    .font(ty::LABEL)
                                    .color(p.text_muted)
                                    .truncate(),
                                ),
                        ),
                )
                .child(
                    row()
                        .items_center()
                        .gap(12.0)
                        .child(build_preview)
                        .child(play_btn),
                ),
        )
}

fn view_offmeta_card(
    s: &State,
    item: &FunBuildEntry,
    idx: usize,
    selected: bool,
    dd_ver: &str,
    p: &Palette,
) -> El {
    let cname = item.champion.clone();
    let ckey = item.champion_key.clone();
    let crole = item.role;

    let splash = s.assets.champion_centered_splash(&item.champion_key);
    let mut banner = el()
        .w_full()
        .h(98.0)
        .clip_corners([14.0, 14.0, 0.0, 0.0])
        .fill(p.surface2);

    if let Some(px) = assets::ready_pixels(&splash) {
        banner = banner.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels_fit(px, SurfaceFit::Fill)
                .surface_anchor(Align::Center, Align::Start),
        );
    }

    banner = banner
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .gradient(Color::srgba(0x090A0F24), Color::srgba(0x11141EF5)),
        )
        .child(
            col()
                .w_full()
                .h_full()
                .justify_between()
                .px(12.0)
                .py(10.0)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            row()
                                .items_center()
                                .gap(5.0)
                                .px(7.0)
                                .py(3.0)
                                .radius(6.0)
                                .fill(p.surface_glass)
                                .border(1.0, p.border)
                                .child(assets::role_icon_el(item.role, 12.0, p.gold))
                                .child(
                                    text(item.role.label())
                                        .font(ty::MICRO)
                                        .color(p.text),
                                ),
                        )
                        .child(
                            el().px(8.0)
                                .py(3.0)
                                .radius(6.0)
                                .fill(p.surface_glass)
                                .border(1.0, p.emerald_border)
                                .child(
                                    text(format!("{:.2}% WR", item.winrate))
                                        .font(ty::MONO_SM)
                                        .color(wr_color(item.winrate, p)),
                                ),
                        ),
                )
                .child(
                    row()
                        .items_center()
                        .gap(9.0)
                        .child(champ_portrait(
                            &s.assets,
                            dd_ver,
                            &item.champion_key,
                            &item.champion,
                            34.0,
                            8.0,
                            if selected { p.gold } else { p.border_strong },
                            p,
                        ))
                        .child(
                            text(&item.champion)
                                .font(ty::CARD_TITLE)
                                .color(p.text)
                                .truncate(),
                        ),
                ),
        );

    // Card Body: Keystone + Core Items + Stats footer
    let body = col()
        .w_full()
        .gap(10.0)
        .px(13.0)
        .pt(10.0)
        .pb(13.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(8.0)
                .child(
                    row()
                        .items_center()
                        .gap(7.0)
                        .grow(1.0)
                        .shrink()
                        .child(rune_icon_circle(
                            &s.assets,
                            &item.keystone_icon,
                            &item.keystone,
                            28.0,
                            true,
                            p,
                        ))
                        .child(
                            col()
                                .gap(1.0)
                                .shrink()
                                .child(
                                    text(&item.keystone)
                                        .font(ty::LABEL_STRONG)
                                        .color(p.text)
                                        .truncate(),
                                )
                                .child(
                                    text(format!("{} → {}", item.first_item, item.second_item))
                                        .font(ty::LABEL)
                                        .color(p.text_muted)
                                        .truncate(),
                                ),
                        ),
                )
                .child(
                    row()
                        .items_center()
                        .gap(5.0)
                        .child(item_icon_tile(
                            &s.assets,
                            dd_ver,
                            item.first_item_id,
                            &item.first_item,
                            30.0,
                            p.border_strong,
                            p,
                        ))
                        .child(item_icon_tile(
                            &s.assets,
                            dd_ver,
                            item.second_item_id,
                            &item.second_item,
                            30.0,
                            p.border,
                            p,
                        )),
                ),
        )
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .pt(8.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], p.border)
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(micro_pill(
                            format!("{:.2}% PR", item.pick_rate),
                            p.violet,
                            p.violet_soft,
                            p.violet_border,
                        ))
                        .child(
                            text(format!("{} games", format_games(item.games)))
                                .font(ty::MONO_SM)
                                .color(p.text_faint),
                        ),
                )
                .child(
                    row()
                        .items_center()
                        .gap(3.0)
                        .child(text("Build").font(ty::LABEL_STRONG).color(p.gold))
                        .child(assets::ui_icon_el(
                            &assets::icons::CHEVRON_RIGHT,
                            12.0,
                            p.gold,
                        )),
                ),
        );

    col()
        .key(format!("fun-card-{idx}"))
        .role("button")
        .w_full()
        .radius(14.0)
        .continuous_corners()
        .clip_rounded(14.0)
        .fill(p.surface1)
        .border(
            if selected { 1.5 } else { 1.0 },
            if selected { p.gold } else { p.border },
        )
        .shadow(
            if selected { 10.0 } else { 6.0 },
            if selected { 26.0 } else { 18.0 },
            if selected {
                Color::srgba(0xD4AF6A38)
            } else {
                p.shadow
            },
        )
        .hover_border(if selected { p.gold_bright } else { p.gold_border })
        .hover_scale(1.012)
        .cursor(Cursor::Pointer)
        .on_press(move |st: &mut State| open_build_for(st, cname.clone(), ckey.clone(), crole))
        .child(banner)
        .child(body)
}
