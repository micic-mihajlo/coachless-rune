# Coachless Rune

A native, GPU-rendered League of Legends companion desktop app written in **Rust** with **[Rune](https://github.com/anomalyco/rune)**: no Electron, no WebView.

Live [Coachless.gg](https://coachless.gg) Win Probability Added (WPA) data, Riot artwork, and a direct line to your League client.

## Features

- **Home**: champion search, the champions you opened last, the strongest pick in each lane, rare picks that win, and the most banned.
- **Builds**: the recommended path from starter to fourth item, the rune page as the client lays it out, summoner spells, and every well-sampled item per slot ranked by WPA. The interface takes its accent colour from the champion's splash art.
- **Import to League**: one click writes the rune page to your client, and your summoner spells during champ select. It only ever replaces its own page (named `Coachless: …`) and leaves Flash on the key you use.
- **Compare**: two builds side by side, for one champion or across champions, roles and patches.
- **Tier list**: every champion and role with enough games, sortable by win rate, pick rate, ban rate or games.
- **Roulette**: spin through picks that win but almost nobody plays.
- **Champ select**: follows your draft, lane opponent and build while its tab is open. Choose an enemy to set the matchup.
- **Patches**: any recent patch, or the last two or three combined (Pro).
- **Tray**: closing the window keeps the app in the system tray. Quit from the tray menu.

| Shortcut | Action |
| --- | --- |
| `/` or `Ctrl+K` | Find a champion (arrows and `Enter` to choose) |
| `Ctrl+1` to `Ctrl+5` | Home, Builds, Tier list, Roulette, Champ select |
| `Esc` | Close a dialog or menu |

## Quick Start

Requires Rust (`x86_64-pc-windows-msvc` with Visual Studio C++ Build Tools on Windows).

```powershell
cargo run --release
```

Run tests:

```powershell
cargo test
```

### Build the installer

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package.ps1
```

Writes a per-user installer and a portable zip to `target/bundle`. They are unsigned unless you pass `-Sign`.

### Coachless Pro

Matchup stats, skill orders and combined patches need your own Coachless Pro plan. Choose **Sign in** in the titlebar and use your Coachless email and password. The password goes only to Coachless and is never saved. With **Keep me signed in**, a sign-in token is kept in Windows Credential Manager until you sign out; without it, closing the app signs you out.

### Headless PNG Verification (`--scene`)

Scenes are built from recorded API responses in `src/fixtures`. `--settle` waits for every image. `cargo run -- --list-scenes` prints all of them.

```powershell
cargo run -- --snap demo.png --scene demo --settle --size 1280x820 --scale 2
```

Live end-to-end network snapshot (no `--scene`):

```powershell
cargo run -- --snap live.png --realtime --at 6 --size 1280x820 --scale 2
```

## Architecture

- `src/main.rs`: entry point and keyboard shortcuts
- `src/shell.rs`: tray, single instance, installer hooks
- `src/coachless.rs`: domain types and champion lookup
- `src/account.rs`: Coachless sign-in and token refresh
- `src/recent.rs`: recently opened champions
- `src/api.rs`: Coachless.gg and Data Dragon client
- `src/lcu.rs`: League client (draft state, rune and spell import)
- `src/assets.rs`: Riot image cache, champion tint, vector icons
- `src/scenes.rs`, `src/fixtures/`: recorded data for snapshots and tests
- `src/ui/mod.rs`: state, actions, background workers
- `src/ui/theme.rs`, `parts.rs`, `chrome.rs`: design system, artwork, titlebar and menus
- `src/ui/home.rs`, `builds.rs`, `compare.rs`, `tierlist.rs`, `roulette.rs`, `lcu_view.rs`, `picker.rs`, `account.rs`: screens

## License

MIT
