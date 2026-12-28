#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod api;
mod assets;
mod coachless;
mod draft;
mod explore;
mod lcu;
mod pairings;
mod proplay;
mod recent;
mod review;
mod saved;
mod scenes;
mod shell;
mod ui;

use std::time::Duration;

use rune::{App, AppSpec, ColorScheme, Key, KeyEvent, Titlebar, Tx};

use ui::chrome::TITLEBAR_H;
use ui::{PickerMode, State, Tab, open_picker, open_tab, poll, request_meta, view};

/// Shortcuts are used constantly, so their results appear at once with no animation.
/// Ctrl with a number opens the tab at that place in the titlebar.
fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let modal = s.picker_open.is_some() || s.account_open;
    match &event.key {
        Key::Text(t) if t == "/" && !modal => open_picker(s, PickerMode::Champion),
        Key::Command('k' | 'K') if s.picker_open.is_some() => s.picker_open = None,
        Key::Command('k' | 'K') if !modal => open_picker(s, PickerMode::Champion),
        Key::Command(digit @ '1'..='9') if !modal => {
            let Some(&tab) = Tab::NAV.get(*digit as usize - '1' as usize) else {
                return false;
            };
            s.menu = None;
            open_tab(s, tab);
        }
        _ => return false,
    }
    tx.instant();
    true
}

fn main() {
    if !shell::start() {
        return;
    }
    let mut spec = AppSpec::new("Coachless", (1280.0, 820.0), State::default, view);
    spec.min_size = Some((980.0, 660.0));
    spec.scenes = scenes::ALL;
    spec.setup = Some(|s, waker| s.attach_waker(waker));
    spec.poll = Some(poll);
    spec.on_key = Some(on_key);

    let app = App::new(spec)
        .titlebar(Titlebar::new(TITLEBAR_H))
        // The app is always dark. Following Windows' light mode would draw black window buttons.
        .color_scheme(ColorScheme::Dark)
        .settle_ready(Duration::from_secs(15), State::settled)
        .on_quit(ui::saved::on_quit)
        .on_quit_cleanup(Duration::from_secs(5), ui::saved::on_quit_cleanup);
    let handle = app.handle();
    shell::run(app.on_ready(move |_| {
        handle.update(|s, tx| {
            tx.instant();
            if !s.is_scene && s.dd.is_none() {
                request_meta(s);
            }
        });
    }));
}
