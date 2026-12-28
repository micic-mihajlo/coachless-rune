//! Visual Champion & Matchup Picker modal overlay: searchable grid of real Riot champion
//! portraits with class/tag filters so players never have to guess champion spelling.

use rune::tok::motion;
use rune::{Color, Cursor, El, ScrollSpec, col, el, row, text, text_input};
use rune_kit::{Button, ButtonVariant, ControlSize};

use crate::assets;
use crate::ui::theme::{Palette, micro_pill, ty};
use crate::ui::{
    PickerMode, State, champ_portrait, request_builds, set_matchup_vs,
};

const TAG_FILTERS: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Fighter", Some("Fighter")),
    ("Mage", Some("Mage")),
    ("Assassin", Some("Assassin")),
    ("Marksman", Some("Marksman")),
    ("Tank", Some("Tank")),
    ("Support", Some("Support")),
];

/// Renders the centered modal Visual Champion Picker overlay over a dimmed blurred scrim.
pub fn view_picker_overlay(s: &State, mode: PickerMode, p: &Palette) -> El {
    let dd_ver = s.dd_ver();
    let title = match mode {
        PickerMode::Champion => "Choose Champion",
        PickerMode::Matchup => "Select Lane Opponent (vs)",
    };

    let matches = s
        .dd
        .as_ref()
        .map(|dd| dd.search_champions(&s.picker_search.text, s.picker_tag))
        .unwrap_or_default();

    // Tag filter pills
    let mut tags_row = row().flex_wrap().items_center().gap(6.0);
    for &(label, tag_opt) in TAG_FILTERS {
        let active = s.picker_tag == tag_opt;
        tags_row = tags_row.child(
            el().key(format!("ptag-{label}"))
                .role("button")
                .px(10.0)
                .py(5.0)
                .radius(7.0)
                .fill(if active { p.gold_soft } else { p.surface2 })
                .border(1.0, if active { p.gold_border } else { p.border })
                .hover(if active { Color::TRANSPARENT } else { p.hover })
                .cursor(Cursor::Pointer)
                .on_press(move |st: &mut State| st.picker_tag = tag_opt)
                .child(
                    text(label)
                        .font(if active { ty::LABEL_STRONG } else { ty::LABEL })
                        .color(if active { p.gold_bright } else { p.text_muted }),
                ),
        );
    }

    // Search field
    let search_bar = row()
        .w_full()
        .items_center()
        .gap(9.0)
        .px(12.0)
        .h(38.0)
        .radius(10.0)
        .fill(p.surface2)
        .border(1.0, p.gold_border)
        .child(assets::ui_icon_el(&assets::icons::SEARCH, 15.0, p.gold))
        .child(
            text_input(&s.picker_search, ty::BODY)
                .key("picker-search-input")
                .label("Search champions")
                .placeholder("Search champion (e.g. Kog, Vel, Kha, J4, Lee)...", p.text_faint)
                .color(p.text)
                .autofocus()
                .grow(1.0)
                .shrink()
                .on_edit(|st: &mut State| &mut st.picker_search),
        )
        .child(micro_pill(
            format!("{} FOUND", matches.len()),
            p.text_muted,
            p.surface1,
            p.border,
        ));

    // Responsive portrait grid
    let mut grid = el()
        .w_full()
        .auto_fill_columns(102.0)
        .gap(10.0);

    let active_key = match mode {
        PickerMode::Champion => s.champ_key.as_str(),
        PickerMode::Matchup => s.vs_key.as_str(),
    };

    for cm in matches.iter().take(180) {
        let is_selected = !active_key.is_empty() && active_key.eq_ignore_ascii_case(&cm.key);
        let cname = cm.name.clone();
        let ckey = cm.key.clone();

        grid = grid.child(
            col()
                .key(format!("pick-tile-{}", cm.key))
                .role("button")
                .w_full()
                .items_center()
                .gap(7.0)
                .px(8.0)
                .py(10.0)
                .radius(11.0)
                .fill(if is_selected { p.gold_soft } else { p.surface2 })
                .border(
                    1.0,
                    if is_selected { p.gold } else { p.border },
                )
                .hover(if is_selected { Color::TRANSPARENT } else { p.hover })
                .hover_border(p.gold_border)
                .hover_scale(1.03)
                .press(p.press)
                .cursor(Cursor::Pointer)
                .on_press(move |st: &mut State| match mode {
                    PickerMode::Champion => {
                        st.champ_name = cname.clone();
                        st.champ_key = ckey.clone();
                        st.picker_open = None;
                        request_builds(st);
                    }
                    PickerMode::Matchup => {
                        set_matchup_vs(st, cname.clone(), ckey.clone());
                    }
                })
                .child(champ_portrait(
                    &s.assets,
                    dd_ver,
                    &cm.key,
                    &cm.name,
                    54.0,
                    11.0,
                    if is_selected { p.gold } else { p.border_strong },
                    p,
                ))
                .child(
                    text(&cm.name)
                        .font(if is_selected {
                            ty::LABEL_STRONG
                        } else {
                            ty::LABEL
                        })
                        .color(if is_selected { p.gold_bright } else { p.text })
                        .truncate(),
                ),
        );
    }

    // Header actions
    let mut header_right = row().items_center().gap(8.0);
    if mode == PickerMode::Matchup && !s.vs_name.is_empty() {
        header_right = header_right.child(
            Button::new("Clear Matchup")
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Small)
                .on_press(|st: &mut State| {
                    st.vs_name.clear();
                    st.vs_key.clear();
                    st.picker_open = None;
                    request_builds(st);
                })
                .build(&s.kit),
        );
    }
    header_right = header_right.child(
        el().key("picker-close-btn")
            .role("button")
            .size(30.0, 30.0)
            .radius(8.0)
            .fill(p.surface2)
            .border(1.0, p.border)
            .hover(p.hover)
            .center()
            .cursor(Cursor::Pointer)
            .on_press(|st: &mut State| st.picker_open = None)
            .child(assets::ui_icon_el(&assets::icons::CLOSE, 15.0, p.text_muted)),
    );

    let panel = col()
        .key("champion-picker-modal")
        .role("dialog")
        .w_full()
        .max_w(780.0)
        .h_full()
        .max_h(580.0)
        .padding(20.0)
        .gap(14.0)
        .radius(16.0)
        .continuous_corners()
        .fill(p.surface1)
        .border_gradient(1.0, p.gold_border, p.border_bottom)
        .shadow(20.0, 56.0, p.shadow_deep)
        .motion(motion::SNAPPY)
        .modal(true, |st: &mut State| st.picker_open = None)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    row()
                        .items_center()
                        .gap(9.0)
                        .child(assets::ui_icon_el(&assets::icons::GRID, 18.0, p.gold))
                        .child(text(title).font(ty::PAGE_TITLE).color(p.text)),
                )
                .child(header_right),
        )
        .child(search_bar)
        .child(tags_row)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(grid),
        );

    el().key("picker-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(p.scrim)
        .backdrop_blur(8.0)
        .center()
        .padding(24.0)
        .raise()
        .child(panel)
}
