//! Champion search. Typing filters, Up and Down move, Return opens: the whole thing works without a
//! mouse, so it appears instantly instead of animating.

use rune::tok::{TextStyle, motion};
use rune::{Color, El, Key, KeyEvent, ScrollSpec, Transition, Tx, col, el, row, text, text_input};

use super::explore::Topic;
use super::parts::Ctx;
use super::theme::{Palette, icon_button, pressable, segment, segments, ty};
use super::{PickerMode, Section, State, Tab, choose_champion};
use crate::assets::{icons, ui_icon_el};
use crate::coachless::ChampMeta;

const CLASSES: [&str; 6] = ["Fighter", "Mage", "Assassin", "Marksman", "Tank", "Support"];
/// Where the selected champion can open. Return goes to the first.
const PARTS: [(&str, Section); 6] = [
    ("Builds", Section::Build),
    ("Matchups", Section::Matchups),
    ("Items", Section::Topic(Topic::Items)),
    ("Runes", Section::Topic(Topic::Runes)),
    ("Abilities", Section::Topic(Topic::Abilities)),
    ("Spells", Section::Topic(Topic::Spells)),
];

pub const SEARCH: TextStyle = TextStyle::new(18.0, 500.0);
const PART_FIRST: TextStyle = TextStyle::new(12.0, 600.0).tracking(0.2);

/// Every row in order, and how many of them, at the top, are the champions opened last.
fn rows(s: &State) -> (Vec<&ChampMeta>, usize) {
    let found = s
        .dd
        .as_ref()
        .map(|d| d.search_champions(&s.picker_search.text, s.picker_tag))
        .unwrap_or_default();
    if !s.picker_search.text.trim().is_empty() {
        return (found, 0);
    }
    let mut rows: Vec<&ChampMeta> =
        s.recent.iter().filter_map(|r| found.iter().copied().find(|champ| champ.key == r.key)).collect();
    let recent = rows.len();
    rows.extend(found);
    (rows, recent)
}

/// A recent champion is listed again among everyone, so its two rows need keys of their own.
fn row_key(champ: &ChampMeta, recent: bool) -> String {
    format!("pick-{}{}", if recent { "recent-" } else { "" }, champ.key)
}

/// Dialog surface in the middle of the window.
pub fn dialog(key: &str, w: f32, p: &Palette, close: fn(&mut State), content: El) -> El {
    scrim(key).center().child(surface(key, w, p, close, content))
}

/// A [`dialog`] near the top of a window `h` tall, so it stays put while its results come and go.
pub fn dialog_near_top(key: &str, w: f32, h: f32, p: &Palette, close: fn(&mut State), content: El) -> El {
    scrim(key).pt(h * 0.08).justify_center().items_start().child(surface(key, w, p, close, content))
}

fn scrim(key: &str) -> El {
    el().key(format!("{key}-scrim"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .padding(24.0)
        .fill(Color::srgba(0x050506B8))
        .backdrop_blur(5.0)
}

fn surface(key: &str, w: f32, p: &Palette, close: fn(&mut State), content: El) -> El {
    content
        .key(key)
        .role("dialog")
        .w_full()
        .max_w(w)
        .radius(18.0)
        .clip_rounded(18.0)
        .fill(p.panel)
        .border(1.0, p.outline)
        .shadow(30.0, 80.0, Color::srgba(0x00000099))
        .transition(Transition::scale(0.97).springs(motion::pair::SETTLE))
        .modal(true, close)
}

/// The field at the top of a champion search.
pub fn search_field(input: El, close_key: &str, p: &Palette, close: fn(&mut State)) -> El {
    row()
        .w_full()
        .h(62.0)
        .shrink_by(0.0)
        .pl(20.0)
        .pr(12.0)
        .gap(12.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.line)
        .child(ui_icon_el(&icons::SEARCH, 22.0, p.muted))
        .child(input.label("Search champions").color(p.text).grow(1.0).shrink().autofocus())
        .child(icon_button(close_key, &icons::CLOSE, "Close", p, close))
}

/// One champion in a search's results. `on` is where the arrow keys are.
pub fn champion_row(c: &Ctx, champ: &ChampMeta, on: bool) -> El {
    let p = &c.p;
    row()
        .w_full()
        .h(48.0)
        .shrink_by(0.0)
        .px(10.0)
        .gap(12.0)
        .items_center()
        .radius(8.0)
        .fill(if on { p.raised } else { Color::TRANSPARENT })
        .child(c.portrait(&champ.key, &champ.name, 34.0))
        .child(text(&champ.name).font(ty::BODY_STRONG).color(p.text).truncate().grow(1.0).shrink())
}

pub fn no_results(c: &Ctx) -> El {
    let message = if c.s.dd.is_none() { "Champions are still loading." } else { "No champion by that name." };
    el().w_full().px(16.0).py(32.0).center().child(text(message).font(ty::BODY).color(c.p.faint))
}

pub fn results(key: &str) -> El {
    col()
        .key(key)
        .w_full()
        .h(460.0)
        .shrink_by(1.0)
        .min_h(0.0)
        .padding(8.0)
        .scroll(ScrollSpec { stick_bottom: false })
        // Leaves a heading in sight above the first row under it.
        .scroll_margin_sides([40.0, 0.0, 8.0, 0.0])
}

pub fn view(c: &Ctx, mode: PickerMode) -> El {
    let (s, p) = (c.s, &c.p);
    let (rows, recent) = rows(s);
    let cursor = s.picker_cursor.min(rows.len().saturating_sub(1));
    let prompt = match mode {
        PickerMode::Champion => "Search a champion",
        PickerMode::Matchup => "Who are you against?",
    };
    let input = text_input(&s.picker_search, SEARCH)
        .key("picker-search")
        .placeholder(prompt, p.faint)
        .on_edit(|s: &mut State| &mut s.picker_search)
        .on_input_change(|s: &mut State, _| s.picker_cursor = 0)
        .on_input_key(move |s: &mut State, ev, tx| on_key(s, mode, ev, tx));
    let class = |key: &str, label: &str, tag: Option<&'static str>| {
        segment("class", key, None, Some(label), s.picker_tag == tag, p, move |s: &mut State| {
            s.picker_tag = tag;
            s.picker_cursor = 0;
        })
        .grow(1.0)
    };
    let all = class("class-all", "All", None);
    let classes = std::iter::once(all).chain(CLASSES.map(|tag| class(&format!("class-{tag}"), tag, Some(tag))));

    let group = |label: &str| {
        el().px(10.0).pt(10.0).pb(4.0).shrink_by(0.0).child(text(label).font(ty::SMALL).color(p.faint))
    };
    let mut list = results("picker-results");
    if rows.is_empty() {
        list = list.child(no_results(c));
    }
    for (i, champ) in rows.iter().enumerate() {
        if i == 0 && recent > 0 {
            list = list.child(group("Recent"));
        } else if i == recent && recent > 0 {
            list = list.child(group("All champions"));
        }
        list = list.child(result(c, champ, i, i < recent, i == cursor, mode));
    }
    let content = col()
        .max_h(c.h * 0.92 - 24.0)
        .child(search_field(input, "close-picker", p, close))
        .child(el().w_full().shrink_by(0.0).px(12.0).pt(12.0).child(segments(classes).w_full().fill(p.bg)))
        .child(list);
    dialog_near_top("picker", 680.0, c.h, p, close, content)
}

fn close(s: &mut State) {
    s.picker_open = None;
}

/// Whether the parts of a champion's page are on offer. Picking an opponent only fills the matchup,
/// and in champ select the draft decides what opens.
fn offers_parts(s: &State, mode: PickerMode) -> bool {
    mode == PickerMode::Champion && !(s.tab == Tab::ChampSelect && s.lcu.in_champ_select)
}

/// Opens a champion on one part of its page. The part is set first, so only its data loads.
fn choose(s: &mut State, mode: PickerMode, name: &str, key: &str, part: Section) {
    if offers_parts(s, mode) {
        s.section = part;
    }
    choose_champion(s, mode, name, key);
}

fn result(c: &Ctx, champ: &ChampMeta, i: usize, recent: bool, on: bool, mode: PickerMode) -> El {
    let p = &c.p;
    let open = |part: Section| {
        let (name, key) = (champ.name.clone(), champ.key.clone());
        move |s: &mut State| choose(s, mode, &name, &key, part)
    };
    let parts = (on && offers_parts(c.s, mode)).then(|| {
        row().gap(2.0).shrink_by(0.0).children(PARTS.iter().enumerate().map(|(n, &(label, part))| {
            let first = n == 0;
            let chip = el().key(format!("part-{label}")).h(26.0).px(8.0).radius(12.0).center();
            let chip = pressable(chip, p, open(part)).label(format!("{} {}", champ.name, label.to_lowercase()));
            if first {
                chip.fill(p.good)
                    .hover(Color::TRANSPARENT)
                    .hover_fill(p.mint)
                    .child(text(label).font(PART_FIRST).color(p.ink))
            } else {
                chip.child(text(label).font(ty::SMALL).color(p.muted))
            }
        }))
    });
    pressable(champion_row(c, champ, on).key(row_key(champ, recent)), p, open(Section::Build))
        .press_scale(1.0)
        .hover(Color::TRANSPARENT)
        .label(&champ.name)
        // The pointer and the arrow keys move the same mark.
        .on_pointer_move_local(move |s: &mut State, _, tx| {
            if s.picker_cursor == i {
                tx.live_only();
            } else {
                s.picker_cursor = i;
                tx.instant();
            }
        })
        .children(parts)
}

fn on_key(s: &mut State, mode: PickerMode, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let (rows, recent) = rows(s);
    let Some(last) = rows.len().checked_sub(1) else { return false };
    let at = s.picker_cursor.min(last);
    let to = match ev.key {
        Key::Down => (at + 1).min(last),
        Key::Up => at.saturating_sub(1),
        Key::Enter => {
            let (name, key) = (rows[at].name.clone(), rows[at].key.clone());
            tx.instant();
            choose(s, mode, &name, &key, Section::Build);
            return true;
        }
        _ => return false,
    };
    let key = row_key(rows[to], to < recent);
    s.picker_cursor = to;
    tx.instant();
    tx.scroll_into_view(key);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coachless::Role;
    use crate::{recent, scenes};
    use rune::TextEdit;

    fn keys(s: &State) -> Vec<&str> {
        rows(s).0.iter().map(|champ| champ.key.as_str()).collect()
    }

    #[test]
    fn recent_champions_come_first_until_something_is_typed() {
        let mut s = State::default();
        scenes::builds(&mut s);
        recent::remember(&mut s.recent, "Jax", "Jax", Role::Top);
        recent::remember(&mut s.recent, "Ahri", "Ahri", Role::Mid);
        assert_eq!(rows(&s).1, 2);
        assert_eq!(keys(&s)[..2], ["Ahri", "Jax"]);
        // Everyone is still listed below, each under a key of its own.
        assert_eq!(keys(&s).iter().filter(|key| **key == "Jax").count(), 2);
        assert_ne!(row_key(rows(&s).0[0], true), row_key(rows(&s).0[0], false));

        s.picker_tag = Some("Mage");
        assert_eq!((rows(&s).1, keys(&s)[0]), (1, "Ahri"));
        s.picker_tag = None;
        s.picker_search = TextEdit::new("jax");
        assert_eq!((rows(&s).1, keys(&s)[0]), (0, "Jax"));
    }

    #[test]
    fn a_part_opens_with_the_champion_but_not_for_an_opponent() {
        let mut s = State::default();
        scenes::builds(&mut s);
        choose(&mut s, PickerMode::Champion, "Jax", "Jax", Section::Matchups);
        assert_eq!((s.champ_key.as_str(), s.section), ("Jax", Section::Matchups));
        choose(&mut s, PickerMode::Matchup, "Ahri", "Ahri", Section::Build);
        assert_eq!((s.vs_key.as_str(), s.section), ("Ahri", Section::Matchups));
    }
}
