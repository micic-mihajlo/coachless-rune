# Coachless Rune

A native, GPU-rendered League of Legends companion desktop app written in **Rust** with **[Rune](https://github.com/anomalyco/rune)** (`wgpu` + Taffy + `rune-kit` — zero Electron, zero WebView, zero Chromium overhead).

Powered directly by live [Coachless.gg](https://coachless.gg) WPA data, Riot Data Dragon, and read-only local League Client (`LCU`) Champ Select sync.

## Features

- **Native GPU Rendering (`wgpu` + Taffy)** — Instant startup, crisp vector text, zero browser RAM bloat while League is running, and built-in headless PNG verification (`--snap`).
- **Builds & Matchups** — Live Coachless WPA builds, core item paths, full rune pages, shards, summoner spell duos, and proportional WPA rune bars — with optional `vs` enemy matchup filtering and automatic All-Ranks fallback.
- **Off-Meta Roulette** — High-winrate, low-pickrate off-meta discovery (`≥51% WR`, `≤2.5% PR`) with a one-click **Random Pick** spotlight.
- **Champion Tier List** — Role-filtered tier list with an **Off-Meta Only** toggle; click any row to jump directly into its build.
- **Live Champ Select Sync (LCU)** — Read-only local `lockfile` sync showing allies, enemies, and auto-loaded Coachless builds for your hovered/locked champion + lane opponent.

## Quick Start

Requires Rust (`x86_64-pc-windows-msvc` with Visual Studio C++ Build Tools on Windows).

```powershell
cargo run --release
```

### Headless PNG Verification

```powershell
cargo run -- --snap demo.png --scene demo --settle --size 1220x800 --scale 2
```

## License

MIT
