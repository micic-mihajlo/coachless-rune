//! Desktop shell integration: the per-user installer entry points, one running instance, the
//! window icon and the system tray.
//!
//! `main` calls [`start`] first and [`run`] last.

use std::sync::{Mutex, MutexGuard, PoisonError};

use rune::{App, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx};

const NAME: &str = "Coachless Rune";
/// Identifies the install, its uninstall entry and the running instance. Must match `id` in
/// `Cargo.toml`'s `[package.metadata.rune.bundle]`, and must never change once released.
const APP_ID: &str = "com.coachless-rune.app";
/// Names the running instance and its saved sign-in. Debug builds keep both apart from an
/// installed copy.
pub const INSTANCE_ID: &str =
    if cfg!(debug_assertions) { "com.coachless-rune.app.debug" } else { APP_ID };

/// Flags that ask for output rather than a window. `rune::is_headless` covers all of them, but
/// release builds parse no Rune flags and always answer `false`.
const HEADLESS_FLAGS: &[&str] = &[
    "snap", "plan", "tree", "html", "script", "trace", "frames", "duration", "out", "video",
    "strip", "list-scenes", "list-stories", "list-windows", "until-idle", "max-duration",
    "clip-out", "first-pixels", "desktop",
];

/// The live tray icon; `None` when headless or when the tray could not be created.
static TRAY: Mutex<Option<Tray>> = Mutex::new(None);

/// Handles setup and uninstall launches (which exit the process), then claims the single running
/// instance. Returns `false` when another instance took this launch and `main` should return.
pub fn start() -> bool {
    #[cfg(windows)]
    {
        rune_update::win_install::run_if_asked_with_product(|| Some(product()), data_dir);
        rune::set_app_icon_resource(1);
    }
    headless() || rune::single_instance(INSTANCE_ID)
}

/// Runs the app. With a tray icon, closing the window leaves the app in the tray; without one,
/// closing the window quits.
pub fn run<S: 'static>(mut app: App<S>) {
    if !headless() {
        let handle = app.handle();
        let spec = TraySpec::new(APP_ID, NAME, tray_icon()).tooltip(NAME).menu(vec![
            TrayItem::action("open", "Open Coachless"),
            TrayItem::Separator,
            TrayItem::action("quit", "Quit"),
        ]);
        let tray = Tray::new(spec, move |event| match event {
            TrayEvent::Activate { .. } => handle.open(),
            TrayEvent::Menu(id) if id == "open" => handle.open(),
            TrayEvent::Menu(id) if id == "quit" => handle.quit(),
            // The taskbar lost the icon while the window was hidden: nothing else could reopen it.
            TrayEvent::HostChanged(false) if !handle.is_visible() => handle.open(),
            _ => {}
        });
        match tray {
            Ok(tray) => {
                *lock_tray() = Some(tray);
                app = app.keep_running().on_close(quit_without_tray);
            }
            Err(err) => eprintln!("coachless-rune: tray unavailable: {err}"),
        }
    }
    app.run();
    let tray = lock_tray().take();
    drop(tray);
}

/// `Tray::new` also succeeds while Explorer is down, with the icon still pending; closing the
/// window then would leave a process nobody can see.
fn quit_without_tray<S>(_: &mut S, tx: &mut Tx) {
    if lock_tray().as_ref().and_then(Tray::host_shown) != Some(true) {
        tx.quit();
    }
}

fn lock_tray() -> MutexGuard<'static, Option<Tray>> {
    TRAY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether this run is for output rather than a player, so it must leave their files and their
/// League client alone. Unlike `rune::is_headless`, it also recognises such a run of a release build.
pub fn headless() -> bool {
    rune::is_headless() || std::env::args().skip(1).any(|arg| is_headless_flag(&arg))
}

fn is_headless_flag(arg: &str) -> bool {
    let Some(flag) = arg.strip_prefix("--") else { return false };
    let flag = flag.split_once('=').map_or(flag, |(name, _)| name);
    HEADLESS_FLAGS.contains(&flag.strip_prefix("rune-").unwrap_or(flag))
}

/// Every bitmap in the app icon up to 64 px, so the taskbar gets an exact size at each DPI.
fn tray_icon() -> TrayIcon {
    const ICO: &[u8] = include_bytes!("../assets/icon.ico");
    const DIB_HEADER: usize = 40;
    let offset = |entry: &[u8]| u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]);
    let mut bitmaps = ICO[6..]
        .chunks_exact(16)
        .take(usize::from(ICO[4]))
        .filter(|entry| matches!(entry[0], 1..=64))
        .map(|entry| {
            let size = usize::from(entry[0]);
            let start = offset(entry) as usize + DIB_HEADER;
            // Rows are stored bottom-up as BGRA.
            let rgba = ICO[start..start + size * size * 4]
                .chunks_exact(size * 4)
                .rev()
                .flat_map(|row| row.chunks_exact(4))
                .flat_map(|px| [px[2], px[1], px[0], px[3]])
                .collect();
            TrayIcon::rgba(size as u32, size as u32, rgba)
        });
    let first = bitmaps.next().expect("icon.ico has small bitmaps");
    bitmaps.fold(first, TrayIcon::with_representation)
}

/// The identity `rune bundle` writes into the setup executable, for the installed copy's own
/// `--uninstall`.
#[cfg(windows)]
fn product() -> rune_update::win_install::ProductSpec {
    rune_update::win_install::ProductSpec::new(
        NAME,
        APP_ID,
        "coachless-rune.exe",
        env!("CARGO_PKG_VERSION"),
    )
    // The default is a URL scheme named after the app; it has no links to open.
    .with_scheme("")
    .with_protected_data_dirs(data_dir().into_iter().collect())
}

/// The folder holding the image cache, removed by `--uninstall --purge`.
#[cfg(windows)]
fn data_dir() -> Option<std::path::PathBuf> {
    crate::assets::default_cache_dir().parent().map(std::path::Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::{is_headless_flag, tray_icon};

    #[test]
    fn headless_flags_match_every_spelling() {
        for arg in ["--snap", "--rune-snap", "--snap=out.png", "--list-scenes", "--strip"] {
            assert!(is_headless_flag(arg), "{arg}");
        }
        for arg in ["--scene", "--snapshot", "snap", "--", "--uninstall"] {
            assert!(!is_headless_flag(arg), "{arg}");
        }
    }

    #[test]
    fn tray_icon_decodes_upright_rgba() {
        let icon = tray_icon();
        assert_eq!((icon.width, icon.height, icon.rgba.len()), (16, 16, 16 * 16 * 4));
        let px = |x: usize, y: usize| &icon.rgba[(y * 16 + x) * 4..][..4];
        assert_eq!(px(0, 0)[3], 0, "corners are transparent");
        assert_eq!(px(10, 5), [0xFF, 0x8A, 0x5B, 0xFF], "ember facet is top right");
        assert_eq!(px(8, 11), [0xF4, 0xF1, 0xEA, 0xFF], "base facet is at the bottom");
    }
}
