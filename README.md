# Coachless Rune

A native, GPU-rendered League of Legends companion desktop app written in **Rust** with **[Rune](https://github.com/anomalyco/rune)** (`wgpu` + Taffy + `rune-kit` — zero Electron, zero WebView, zero Chromium overhead).

Powered directly by live [Coachless.gg](https://coachless.gg) Win Probability Added (WPA) data, Riot Data Dragon & CommunityDragon assets, and read-only local League Client (`LCU`) Champ Select sync.

## Features

- **Native GPU Rendering (`wgpu` + Taffy)** — Instant startup, `#![forbid(unsafe_code)]`, crisp vector text and inline SVG icons, zero UI-thread file/network I/O, zero idle redraws, and built-in headless PNG verification (`--snap`).
- **Real Riot Assets & Disk Cache (`src/assets.rs`)** — Automatically downloads, decodes off-thread, and caches Riot Data Dragon & CommunityDragon imagery under `%LOCALAPPDATA%\coachless-rune\cache` (centered champion splash art, square portraits, item icons, keystones, sub-runes, rune trees, stat shards, and summoner spells) alongside crisp GPU-rasterized inline SVG lane & UI icons.
- **Builds & Matchups (`src/ui/builds.rs`)** — Full-bleed champion splash art hero banner with directional scrim, summoner spell duos with WPA, starting items → 1st/2nd core item icons, glowing circular keystone + full primary/secondary rune icons & stat shards, proportional WPA rune bars, optional `vs` enemy matchup filtering, automatic All-Ranks fallback, and 1-click viable role pivots when single-patch builds are empty.
- **Visual Champion & Matchup Picker (`src/ui/picker.rs`)** — Press `/` or `Ctrl+K` (or click the active champion / matchup selector) to open a searchable modal grid of all champions with real portraits, titles, LoL shorthand aliases (`kog`, `j4`, `asol`, `k6`, `tf`, `ww`, etc.), and class tag filters (`Marksman`, `Mage`, `Fighter`, `Tank`, `Assassin`, `Support`).
- **Off-Meta Roulette (`src/ui/roulette.rs`)** — Discovers high-winrate, low-pickrate picks (`≥51% WR`, `≤2.5% PR`), enriches the top 10 picks in parallel with real keystones + 1st/2nd core items + build winrate, and features an animated **Spin Roulette** spotlight with splash-art cards and 1-click **Play This Build**.
- **Champion Tier List (`src/ui/tierlist.rs`)** — Dense, scannable table with real champion portraits, lane SVG icons, semantic `S+`/`S`/`A`/`B` tier badges, inline winrate bars, live instant search, and an **Off-Meta Only** filter; click any row to open its full build.
- **Auto-Polling Live Champ Select (`src/ui/lcu_view.rs`, `src/lcu.rs`)** — Read-only local Riot `lockfile` sync that auto-polls every 3s while active, renders a 5v5 Blue vs Red portrait arena highlighting your slot in gold, auto-loads your champion + lane opponent build, and lets you click any enemy portrait to immediately pivot `vs <Enemy>`.

## Quick Start

Requires Rust (`x86_64-pc-windows-msvc` with Visual Studio C++ Build Tools on Windows).

```powershell
cargo run --release
```

Run tests:

```powershell
cargo test
```

### Optional Coachless Pro Auth

Multi-patch queries (`patch_additions > 0`) support optional Coachless Pro credentials via environment variables or a local `.env` file (gracefully falling back to the current patch on HTTP 401/403):

```env
COACHLESS_COOKIE=...
COACHLESS_AUTH_HEADER=...
```

### Headless PNG Verification (`--scene`)

All 5 visual scenes pre-fetch real cached Riot assets via `AssetStore::prefetch_demo_blocking` and wait for decode readiness via `--settle`:

```powershell
cargo run -- --snap demo.png     --scene demo     --settle --size 1280x820 --scale 2
cargo run -- --snap roulette.png --scene roulette --settle --size 1280x820 --scale 2
cargo run -- --snap tierlist.png --scene tierlist --settle --size 1280x820 --scale 2
cargo run -- --snap lcu.png      --scene lcu      --settle --size 1280x820 --scale 2
cargo run -- --snap picker.png   --scene picker   --settle --size 1280x820 --scale 2
```

Live end-to-end network snapshot (no `--scene`):

```powershell
cargo run -- --snap live.png --realtime --at 6 --size 1280x820 --scale 2
```

## Architecture

- `src/main.rs` — App entrypoint, Rune `AppSpec` lifecycle, keyboard shortcuts, and headless `--scene` presets
- `src/assets.rs` — Non-blocking disk + memory `AssetStore`, Riot CDN URL helpers, and inline SVG role/UI icons
- `src/coachless.rs` — Coachless.gg + Riot Data Dragon API client, champion alias resolver, parallel Off-Meta enrichment, and optional Pro auth
- `src/lcu.rs` — Read-only League Client (`lockfile`) session parser & draft state
- `src/ui/` — Modular GPU UI (`theme.rs`, `mod.rs`, `builds.rs`, `roulette.rs`, `tierlist.rs`, `lcu_view.rs`, `picker.rs`)

## License

MIT
