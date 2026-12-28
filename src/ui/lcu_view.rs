//! Live Champ Select view: 5v5 Ally vs Enemy portrait arena synced with the local League Client
//! (LCU), highlighting YOU in hextech gold and letting you click any enemy champion to immediately
//! pivot your Coachless build `vs <Enemy>`.

use rune::{Color, Cursor, El, col, el, row, text};

use crate::assets;
use crate::coachless::Role;
use crate::lcu::DraftSlot;
use crate::ui::builds::render_build_report;
use crate::ui::theme::{Palette, card, micro_pill, ty};
use crate::ui::{
    State, Tab, champ_portrait, request_fun_builds, request_lcu, set_matchup_vs,
};

/// Renders the Live Champ Select tab.
pub fn view_lcu_tab(s: &State, p: &Palette) -> El {
    let dd_ver = s.dd_ver();

    let (status_label, status_fg, status_bg, status_border) = if s.lcu.in_champ_select {
        (
            "IN CHAMP SELECT • AUTO-SYNC",
            p.gold_bright,
            p.gold_soft,
            p.gold_border,
        )
    } else if s.lcu.connected {
        (
            "CLIENT CONNECTED",
            p.emerald,
            p.emerald_soft,
            p.emerald_border,
        )
    } else {
        ("WAITING FOR CLIENT", p.text_muted, p.surface2, p.border)
    };

    let refresh_btn = row()
        .key("lcu-refresh-btn")
        .role("button")
        .items_center()
        .gap(7.0)
        .px(13.0)
        .h(34.0)
        .radius(9.0)
        .fill(p.surface1)
        .border(1.0, p.border_strong)
        .hover(p.hover)
        .press(p.press)
        .cursor(Cursor::Pointer)
        .on_press(|st: &mut State| request_lcu(st))
        .child(assets::ui_icon_el(
            &assets::icons::REFRESH,
            14.0,
            if s.loading { p.gold } else { p.text_muted },
        ))
        .child(
            text(if s.loading { "Syncing..." } else { "Sync Now" })
                .font(ty::LABEL_STRONG)
                .color(p.text),
        );

    let body = if !s.lcu.in_champ_select {
        view_standby_card(s, p)
    } else {
        let mut allies_list = col().w_full().gap(7.0);
        for (i, a) in s.lcu.allies.iter().enumerate() {
            allies_list = allies_list.child(view_ally_slot(s, a, i, dd_ver, p));
        }

        let mut enemies_list = col().w_full().gap(7.0);
        for (i, e) in s.lcu.enemies.iter().enumerate() {
            let active_vs = s
                .builds
                .as_ref()
                .and_then(|b| b.vs.as_deref())
                .is_some_and(|v| v.eq_ignore_ascii_case(&e.champion_name))
                || (!s.vs_name.is_empty() && s.vs_name.eq_ignore_ascii_case(&e.champion_name));
            enemies_list = enemies_list.child(view_enemy_slot(s, e, i, active_vs, dd_ver, p));
        }

        let allies_panel = card(p)
            .w_full()
            .padding(14.0)
            .border_sides([2.0, 1.0, 1.0, 1.0], p.sky_border)
            .child(
                col()
                    .w_full()
                    .gap(10.0)
                    .child(
                        row()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                row()
                                    .items_center()
                                    .gap(7.0)
                                    .child(assets::ui_icon_el(&assets::icons::USERS, 14.0, p.sky))
                                    .child(text("YOUR TEAM").font(ty::MICRO).color(p.sky)),
                            )
                            .child(
                                text("BLUE SIDE")
                                    .font(ty::MICRO)
                                    .color(p.text_faint),
                            ),
                    )
                    .child(allies_list),
            );

        let enemies_panel = card(p)
            .w_full()
            .padding(14.0)
            .border_sides([2.0, 1.0, 1.0, 1.0], p.coral_border)
            .child(
                col()
                    .w_full()
                    .gap(10.0)
                    .child(
                        row()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                row()
                                    .items_center()
                                    .gap(7.0)
                                    .child(assets::ui_icon_el(
                                        &assets::icons::SWORDS,
                                        14.0,
                                        p.coral,
                                    ))
                                    .child(text("ENEMY TEAM").font(ty::MICRO).color(p.coral)),
                            )
                            .child(
                                text("Click any enemy to counter")
                                    .font(ty::LABEL)
                                    .color(p.text_muted),
                            ),
                    )
                    .child(enemies_list),
            );

        let draft_grid = el()
            .w_full()
            .equal_columns(2)
            .gap(14.0)
            .child(allies_panel)
            .child(enemies_panel);

        let mut out = col().w_full().gap(16.0).child(draft_grid);
        if let Some(ref rep) = s.builds {
            out = out.child(render_build_report(s, rep, p));
        }
        out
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
                .gap(12.0)
                .child(
                    col()
                        .gap(3.0)
                        .child(
                            row()
                                .items_center()
                                .gap(9.0)
                                .child(assets::ui_icon_el(&assets::icons::BOLT, 20.0, p.gold))
                                .child(text("Live Champ Select").font(ty::PAGE_TITLE).color(p.text))
                                .child(micro_pill(
                                    status_label,
                                    status_fg,
                                    status_bg,
                                    status_border,
                                )),
                        )
                        .child(
                            text("Auto-detects your locked pick & lane opponent directly from your local League Client")
                                .font(ty::LABEL)
                                .color(p.text_muted),
                        ),
                )
                .child(refresh_btn),
        )
        .child(body)
}

fn view_ally_slot(s: &State, slot: &DraftSlot, idx: usize, dd_ver: &str, p: &Palette) -> El {
    let key = slot
        .champion_key
        .as_deref()
        .unwrap_or(slot.champion_name.as_str());
    let role = slot.role.unwrap_or(Role::All);

    let mut row_el = row()
        .key(format!("lcu-ally-{idx}"))
        .w_full()
        .items_center()
        .justify_between()
        .gap(10.0)
        .px(10.0)
        .py(8.0)
        .radius(10.0)
        .fill(if slot.is_local { p.gold_soft } else { p.surface2 })
        .border(
            if slot.is_local { 1.5 } else { 1.0 },
            if slot.is_local {
                p.gold_border
            } else {
                p.border
            },
        )
        .child(
            row()
                .items_center()
                .gap(10.0)
                .grow(1.0)
                .shrink()
                .child(champ_portrait(
                    &s.assets,
                    dd_ver,
                    key,
                    &slot.champion_name,
                    38.0,
                    9.0,
                    if slot.is_local { p.gold } else { p.border_strong },
                    p,
                ))
                .child(
                    col()
                        .gap(2.0)
                        .shrink()
                        .child(
                            row()
                                .items_center()
                                .gap(6.0)
                                .child(
                                    text(&slot.champion_name)
                                        .font(ty::BODY_STRONG)
                                        .color(if slot.is_local { p.gold_bright } else { p.text })
                                        .truncate(),
                                )
                                .children(slot.is_local.then(|| {
                                    micro_pill("YOU", p.gold_bright, p.gold_soft, p.gold_border)
                                })),
                        )
                        .child(
                            row()
                                .items_center()
                                .gap(5.0)
                                .child(assets::role_icon_el(role, 12.0, p.text_faint))
                                .child(
                                    text(slot.role.map(Role::label).unwrap_or("Flex"))
                                        .font(ty::LABEL)
                                        .color(p.text_muted),
                                ),
                        ),
                ),
        );

    if slot.is_local {
        row_el = row_el.child(assets::ui_icon_el(&assets::icons::STAR, 14.0, p.gold));
    }
    row_el
}

fn view_enemy_slot(
    s: &State,
    slot: &DraftSlot,
    idx: usize,
    active_vs: bool,
    dd_ver: &str,
    p: &Palette,
) -> El {
    let key = slot
        .champion_key
        .as_deref()
        .unwrap_or(slot.champion_name.as_str());
    let role = slot.role.unwrap_or(Role::All);
    let has_pick = slot.champion_id > 0 && !slot.champion_name.eq_ignore_ascii_case("Hovering...");
    let enemy_name = slot.champion_name.clone();
    let enemy_key = key.to_string();

    let mut item = row()
        .key(format!("lcu-enemy-{idx}"))
        .role("button")
        .w_full()
        .items_center()
        .justify_between()
        .gap(10.0)
        .px(10.0)
        .py(8.0)
        .radius(10.0)
        .fill(if active_vs { p.coral_soft } else { p.surface2 })
        .border(
            if active_vs { 1.5 } else { 1.0 },
            if active_vs { p.coral_border } else { p.border },
        )
        .hover(if active_vs { Color::TRANSPARENT } else { p.hover })
        .hover_border(p.coral_border)
        .press(p.press)
        .cursor(if has_pick {
            Cursor::Pointer
        } else {
            Cursor::Default
        })
        .child(
            row()
                .items_center()
                .gap(10.0)
                .grow(1.0)
                .shrink()
                .child(champ_portrait(
                    &s.assets,
                    dd_ver,
                    key,
                    &slot.champion_name,
                    38.0,
                    9.0,
                    if active_vs { p.coral } else { p.border_strong },
                    p,
                ))
                .child(
                    col()
                        .gap(2.0)
                        .shrink()
                        .child(
                            text(&slot.champion_name)
                                .font(ty::BODY_STRONG)
                                .color(if active_vs { p.coral } else { p.text })
                                .truncate(),
                        )
                        .child(
                            row()
                                .items_center()
                                .gap(5.0)
                                .child(assets::role_icon_el(role, 12.0, p.text_faint))
                                .child(
                                    text(slot.role.map(Role::label).unwrap_or("Enemy"))
                                        .font(ty::LABEL)
                                        .color(p.text_muted),
                                ),
                        ),
                ),
        )
        .child(if active_vs {
            micro_pill("ACTIVE VS", p.coral, p.coral_soft, p.coral_border)
        } else if has_pick {
            micro_pill("VS", p.text_muted, p.surface3, p.border)
        } else {
            el()
        });

    if has_pick {
        item = item.on_press(move |st: &mut State| {
            set_matchup_vs(st, enemy_name.clone(), enemy_key.clone());
        });
    }
    item
}

fn view_standby_card(s: &State, p: &Palette) -> El {
    card(p)
        .w_full()
        .padding(44.0)
        .center()
        .child(
            col()
                .max_w(480.0)
                .items_center()
                .gap(12.0)
                .child(
                    el().size(52.0, 52.0)
                        .radius(14.0)
                        .fill(p.gold_soft)
                        .border(1.0, p.gold_border)
                        .center()
                        .child(assets::ui_icon_el(&assets::icons::BOLT, 24.0, p.gold)),
                )
                .child(
                    text(&s.lcu.status_message)
                        .font(ty::CARD_TITLE)
                        .color(p.text),
                )
                .child(
                    text("Coachless polls your local League Client lockfile read-only every 3 seconds while this tab is open. Enter Champion Select to auto-load your matchup builds.")
                        .font(ty::LABEL)
                        .color(p.text_muted)
                        .wrap(),
                )
                .child(
                    row()
                        .pt(6.0)
                        .gap(10.0)
                        .child(
                            row()
                                .key("standby-goto-builds")
                                .role("button")
                                .items_center()
                                .gap(7.0)
                                .px(14.0)
                                .py(9.0)
                                .radius(9.0)
                                .fill(p.surface2)
                                .border(1.0, p.border_strong)
                                .hover(p.hover)
                                .cursor(Cursor::Pointer)
                                .on_press(|st: &mut State| st.tab = Tab::Builds)
                                .child(assets::ui_icon_el(&assets::icons::SWORDS, 14.0, p.gold))
                                .child(
                                    text("Browse Builds")
                                        .font(ty::LABEL_STRONG)
                                        .color(p.text),
                                ),
                        )
                        .child(
                            row()
                                .key("standby-goto-roulette")
                                .role("button")
                                .items_center()
                                .gap(7.0)
                                .px(14.0)
                                .py(9.0)
                                .radius(9.0)
                                .fill(p.gold_soft)
                                .border(1.0, p.gold_border)
                                .hover(p.hover)
                                .cursor(Cursor::Pointer)
                                .on_press(|st: &mut State| {
                                    st.tab = Tab::OffMeta;
                                    if st.fun_builds.is_empty() && !st.is_scene {
                                        request_fun_builds(st);
                                    }
                                })
                                .child(assets::ui_icon_el(&assets::icons::DICE, 14.0, p.gold))
                                .child(
                                    text("Spin Off-Meta Roulette")
                                        .font(ty::LABEL_STRONG)
                                        .color(p.gold_bright),
                                ),
                        ),
                ),
        )
}
