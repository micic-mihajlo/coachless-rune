//! Champion search. Typing filters, arrows move, Return opens: the whole thing works without a
//! mouse, so it appears instantly instead of animating.

use rune::tok::motion;
use rune::{Color, El, Key, KeyEvent, ScrollSpec, Transition, Tx, col, el, row, text, text_input};

use super::parts::Ctx;
use super::theme::{Palette, pressable, segment, segments, ty};
use super::{PickerMode, State, choose_champion};
use crate::assets::{icons, ui_icon_el};
use crate::coachless::ChampMeta;

const COLUMNS: usize = 8;
const CLASSES: [&str; 6] = ["Fighter", "Mage", "Assassin", "Marksman", "Tank", "Support"];

fn matches(s: &State) -> Vec<&ChampMeta> {
    s.dd
        .as_ref()
        .map(|d| d.search_champions(&s.picker_search.text, s.picker_tag))
        .unwrap_or_default()
}

/// Dialog surface shared by the picker and the session settings.
pub fn dialog(key: &str, w: f32, p: &Palette, close: fn(&mut State), content: El) -> El {
    let surface = content
        .key(key)
        .role("dialog")
        .w_full()
        .max_w(w)
        .radius(22.0)
        .continuous_corners()
        .fill(Color::srgba(0x18191CF7))
        .border_gradient(1.0, Color::srgba(0xFFFFFF24), Color::srgba(0xFFFFFF0A))
        .shadow(30.0, 90.0, Color::srgba(0x000000B8))
        .transition(Transition::scale(0.97).springs(motion::pair::SETTLE))
        .modal(true, close);
    el().key(format!("{key}-scrim"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .padding(24.0)
        .center()
        .fill(p.bg.alpha(0.62))
        .backdrop_blur(14.0)
        .child(surface)
}

pub fn view(c: &Ctx, mode: PickerMode) -> El {
    let (s, p) = (c.s, &c.p);
    let found = matches(s);
    let cursor = s.picker_cursor.min(found.len().saturating_sub(1));
    let search = row()
        .w_full()
        .h(60.0)
        .px(22.0)
        .gap(12.0)
        .items_center()
        .child(ui_icon_el(&icons::SEARCH, 18.0, p.muted))
        .child(
            text_input(&s.picker_search, ty::HEADING)
                .key("picker-search")
                .label("Search champions")
                .placeholder(
                    match mode {
                        PickerMode::Champion => "Find a champion",
                        PickerMode::Matchup => "Who are you against?",
                    },
                    p.faint,
                )
                .color(p.text)
                .grow(1.0)
                .shrink()
                .autofocus()
                .on_edit(|s: &mut State| &mut s.picker_search)
                .on_input_change(|s: &mut State, _| s.picker_cursor = 0)
                .on_input_key(move |s: &mut State, ev, tx| on_key(s, mode, ev, tx)),
        )
        .child(text("Esc").font(ty::LABEL).color(p.faint));
    let all = segment("class", "class-all", None, Some("All"), s.picker_tag.is_none(), p, |s: &mut State| {
        s.picker_tag = None;
        s.picker_cursor = 0;
    });
    let classes = segments(std::iter::once(all).chain(CLASSES.map(|tag| {
        segment("class", &format!("class-{tag}"), None, Some(tag), s.picker_tag == Some(tag), p, move |s: &mut State| {
            s.picker_tag = Some(tag);
            s.picker_cursor = 0;
        })
    })));
    let results = if found.is_empty() {
        let message = if s.dd.is_none() { "Champions are still loading." } else { "No champion by that name." };
        el().w_full().py(80.0).center().child(text(message).font(ty::BODY).color(p.muted))
    } else {
        el().w_full()
            .equal_columns(COLUMNS)
            .gap(4.0)
            .children(found.iter().enumerate().map(|(i, champ)| tile(c, champ, i == cursor, mode)))
    };
    let content = col()
        .h_full()
        .max_h(620.0)
        .child(search)
        .child(el().w_full().h(1.0).fill(p.line))
        .child(row().px(20.0).py(12.0).child(classes))
        .child(
            col()
                .key("picker-results")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(16.0)
                .pb(16.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(20.0)
                .child(results),
        );
    dialog("picker", 820.0, p, |s| s.picker_open = None, content)
}

fn tile(c: &Ctx, champ: &ChampMeta, on: bool, mode: PickerMode) -> El {
    let p = &c.p;
    let (name, key) = (champ.name.clone(), champ.key.clone());
    pressable(
        col()
            .key(format!("pick-{}", champ.key))
            .w_full()
            .py(9.0)
            .gap(7.0)
            .items_center()
            .radius(14.0)
            .fill(if on { Color::srgba(0xFFFFFF17) } else { Color::TRANSPARENT }),
        p,
        move |s: &mut State| choose_champion(s, mode, &name, &key),
    )
    .label(&champ.name)
    .child(c.portrait(&champ.key, &champ.name, 54.0))
    .child(
        text(&champ.name)
            .font(ty::SMALL)
            .color(if on { p.text } else { p.muted })
            .truncate()
            .help_when_truncated(&champ.name),
    )
}

fn on_key(s: &mut State, mode: PickerMode, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let count = matches(s).len();
    if count == 0 {
        return false;
    }
    let last = count - 1;
    let at = s.picker_cursor.min(last);
    s.picker_cursor = match ev.key {
        Key::Down => (at + COLUMNS).min(last),
        Key::Up => at.saturating_sub(COLUMNS),
        // Left and right belong to the caret until there is nothing left to edit.
        Key::Right if s.picker_search.text.is_empty() => (at + 1).min(last),
        Key::Left if s.picker_search.text.is_empty() => at.saturating_sub(1),
        Key::Enter => {
            let champ = matches(s)[at];
            let (name, key) = (champ.name.clone(), champ.key.clone());
            tx.instant();
            choose_champion(s, mode, &name, &key);
            return true;
        }
        _ => return false,
    };
    let key = format!("pick-{}", matches(s)[s.picker_cursor].key);
    tx.instant();
    tx.scroll_into_view(key);
    true
}
