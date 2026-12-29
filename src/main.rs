#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod api;
mod assets;
mod cache;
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

use rune::{App, AppSpec, ColorScheme, FontFace, Key, KeyEvent, Titlebar, Tx};

use ui::chrome::{Place, TITLEBAR_H};
use ui::{PickerMode, State, Tab, home, open_picker, poll, request_meta, view};

/// Inter's heaviest weights, for headlines and champion names. Rune brings the lighter ones.
const BOLD: &[u8] = include_bytes!("../assets/fonts/Inter-Bold.ttf");
const BLACK: &[u8] = include_bytes!("../assets/fonts/Inter-Black.ttf");

/// Shortcuts are used constantly, so their results appear at once with no animation.
/// Ctrl with a number opens the link at that place in the sidebar.
fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let modal = s.picker_open.is_some() || s.account_open || s.filters.is_some();
    match &event.key {
        Key::Text(t) if t == "/" && !modal => open_picker(s, PickerMode::Champion),
        Key::Command('k' | 'K') if s.picker_open.is_some() => s.picker_open = None,
        Key::Command('k' | 'K') if !modal => open_picker(s, PickerMode::Champion),
        Key::Command(digit @ '1'..='9') if !modal => {
            let Some(place) = Place::ALL.get(*digit as usize - '1' as usize) else {
                return false;
            };
            place.open(s, tx);
        }
        // The cards turn, so this one does animate.
        key @ (Key::Left | Key::Right) if !modal && s.tab == Tab::Home => {
            home::turn(s, if *key == Key::Left { -1 } else { 1 });
            return true;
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
    spec.min_size = Some((1080.0, 680.0));
    spec.scenes = scenes::ALL;
    spec.setup = Some(|s, waker| s.attach_waker(waker));
    spec.poll = Some(poll);
    spec.on_key = Some(on_key);

    let app = App::new(spec)
        // On macOS the buttons sit inside the sidebar's own corner.
        .titlebar(Titlebar::new(TITLEBAR_H).traffic_lights(26.0, 24.0))
        .add_static_font_with(BOLD, FontFace::default())
        .add_static_font_with(BLACK, FontFace::default())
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
