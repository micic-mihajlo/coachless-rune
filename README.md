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
- **Champ select**: who to ban, what to pick and how to play it. Picks are ranked by estimated win rate from lane strength, matchup, teammates and your own mastery, each with its reasons. Enemy roles are worked out from where each champion is usually played, and you can override your lane opponent. It never picks or bans for you.
- **Matchups**: the hardest and easiest lanes, and the best teammates by role, for any champion.
- **Stats**: items, runes, summoner spells and skill orders by WPA, for one champion or all of them. An item shows when it's worth buying: behind or ahead, and against which kind of team.
- **Review**: your recent games from the League client, with what went right and wrong, the gold lead and your items against the best choices. Sign in with a linked Riot account to add win probability.
- **Pro play**: every Worlds game with a win probability replay, and the Coachless 100 games leaderboard.
- **My builds**: save, edit and import your own builds. They stay on this PC, and need no account.
- **Patches**: any recent patch, or the last two or three combined (Pro).
- **Tray**: closing the window keeps the app in the system tray. Quit from the tray menu.

| Shortcut | Action |
| --- | --- |
| `/` or `Ctrl+K` | Find a champion (arrows and `Enter` to choose) |
| `Ctrl+1` to `Ctrl+7` | Home, Builds, Tier list, Stats, Champ select, Review, Pro play |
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
- `src/lcu.rs`: League client (draft state, mastery, rune and spell import)
- `src/draft.rs`, `src/pairings.rs`: pick and ban advice, enemy roles, matchup and teammate data
- `src/explore.rs`, `review.rs`, `proplay.rs`, `saved.rs`: data for the Stats, Review, Pro play and My builds screens
- `src/assets.rs`: Riot image cache, champion tint, vector icons
- `src/scenes.rs`, `src/fixtures/`: recorded data for snapshots and tests
- `src/ui/mod.rs`: state, actions, background workers
- `src/ui/theme.rs`, `parts.rs`, `chrome.rs`: design system, artwork, titlebar and menus
- `src/ui/`: one file per screen, such as `home.rs`, `builds.rs`, `draft.rs` and `review.rs`

## License

MIT
