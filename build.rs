//! Embeds the icon, version info and application manifest into the Windows executable.

use std::path::Path;

use rune_update::win_install::resources::{Resources, embed};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let resources = Resources::new(
        Path::new("assets/icon.ico"),
        Path::new("assets/app.manifest"),
        "coachless-rune.exe",
        env!("CARGO_PKG_VERSION"),
    )
    .names("Coachless Rune", "Coachless Rune", "Coachless Rune");
    if let Err(err) = embed(&resources) {
        panic!("{err}");
    }
}
