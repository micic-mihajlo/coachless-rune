//! Modular UI architecture for Coachless Rune.
//!
//! Organizes the application into cohesive view modules (`builds`, `roulette`, `tierlist`,
//! `lcu_view`, `picker`, `theme`) sharing a single state machine and zero-UI-thread-I/O
//! Riot asset store.

pub mod builds;
pub mod lcu_view;
pub mod picker;
pub mod roulette;
pub mod theme;
pub mod tierlist;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rune::tok::motion;
use rune::{Align, Color, Cursor, Cx, El, Latest, ScrollSpec, SurfaceFit, TextEdit, Tx, col, el, row, text};
use rune_kit::Kit;

use crate::assets::{self, AssetStore};
use crate::coachless::{
    BuildReport, DDragonData, FunBuildEntry, RankBracket, Role, TierEntry, fetch_builds,
    fetch_fun_builds, fetch_tier_list, load_metadata,
};
use crate::lcu::{LcuState, poll_lcu};
use theme::{Palette, micro_pill, palette, ty};

/// Top-level navigation tabs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Builds,
    OffMeta,
    TierList,
    ChampSelect,
}

/// Which slot the Visual Champion Picker overlay is selecting for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickerMode {
    Champion,
    Matchup,
}

/// Explicit state machine for the Off-Meta Roulette spin animation, driven via `Tx::wake_at`.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum RouletteAnim {
    #[default]
    Idle,
    Spinning {
        steps_left: usize,
        next_at: f64,
        target_idx: usize,
    },
}

/// Results delivered off-thread from background Coachless / Data Dragon / LCU workers.
pub enum WorkerResult {
    Meta(Result<DDragonData, String>),
    Builds(Result<BuildReport, String>),
    TierList(Result<Vec<TierEntry>, String>),
    FunBuilds(Result<Vec<FunBuildEntry>, String>),
    Lcu(LcuState, Option<BuildReport>),
}

/// Complete reactive application state.
pub struct State {
    pub tab: Tab,
    pub rank: RankBracket,
    pub role: Role,
    pub fun_role: Role,
    pub tl_role: Role,
    pub off_meta_only: bool,
    pub tl_search: TextEdit,
    pub champ_name: String,
    pub champ_key: String,
    pub vs_name: String,
    pub vs_key: String,
    pub picker_open: Option<PickerMode>,
    pub picker_search: TextEdit,
    pub picker_tag: Option<&'static str>,
    pub dd: Option<DDragonData>,
    pub loading: bool,
    pub error: Option<String>,
    pub builds: Option<BuildReport>,
    pub tier_list: Vec<TierEntry>,
    pub fun_builds: Vec<FunBuildEntry>,
    pub roulette_pick: Option<usize>,
    pub roulette_anim: RouletteAnim,
    pub roulette_seed: usize,
    pub lcu: LcuState,
    pub lcu_next_poll: Option<f64>,
    pub is_scene: bool,
    pub assets: AssetStore,
    pub assets_dirty: Arc<AtomicBool>,
    pub worker: Latest<WorkerResult>,
    pub kit: Kit,
}

impl Default for State {
    fn default() -> Self {
        Self {
            tab: Tab::Builds,
            rank: RankBracket::EmeraldPlus,
            role: Role::Bot,
            fun_role: Role::All,
            tl_role: Role::All,
            off_meta_only: false,
            tl_search: TextEdit::new(""),
            champ_name: "Kog'Maw".into(),
            champ_key: "KogMaw".into(),
            vs_name: "Draven".into(),
            vs_key: "Draven".into(),
            picker_open: None,
            picker_search: TextEdit::new(""),
            picker_tag: None,
            dd: None,
            loading: true,
            error: None,
            builds: None,
            tier_list: Vec::new(),
            fun_builds: Vec::new(),
            roulette_pick: None,
            roulette_anim: RouletteAnim::Idle,
            roulette_seed: 1,
            lcu: LcuState::default(),
            lcu_next_poll: None,
            is_scene: false,
            assets: AssetStore::default(),
            assets_dirty: Arc::new(AtomicBool::new(false)),
            worker: Latest::default(),
            kit: theme::build_kit(),
        }
    }
}

impl State {
    /// Active Data Dragon version string (falling back cleanly before metadata arrives).
    pub fn dd_ver(&self) -> &str {
        self.dd
            .as_ref()
            .map(|d| d.ddragon_version.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or(assets::DEFAULT_DDRAGON_VERSION)
    }
}

/// Fetches Riot Data Dragon & Coachless patch metadata off-thread.
pub fn request_meta(s: &mut State) {
    s.loading = true;
    s.error = None;
    s.worker.request((), |_| WorkerResult::Meta(load_metadata()));
}

/// Fetches Coachless WPA recommended builds for the active champion, role, rank, and optional matchup.
pub fn request_builds(s: &mut State) {
    let Some(dd) = s.dd.clone() else {
        request_meta(s);
        return;
    };
    let champ = s.champ_name.trim().to_string();
    if champ.is_empty() {
        return;
    }
    let vs = s.vs_name.trim().to_string();
    let role = s.role;
    let rank = s.rank;
    s.loading = true;
    s.error = None;
    s.worker.request((dd, champ, role, rank, vs), |(dd, c, r, rk, v)| {
        WorkerResult::Builds(fetch_builds(&dd, &c, r, rk, &v))
    });
}

/// Fetches the Champion Tier List for the active role, rank, and off-meta filter.
pub fn request_tier_list(s: &mut State) {
    let Some(dd) = s.dd.clone() else {
        request_meta(s);
        return;
    };
    let role = s.tl_role;
    let rank = s.rank;
    let off_meta = s.off_meta_only;
    s.loading = true;
    s.error = None;
    s.worker.request((dd, role, rank, off_meta), |(dd, r, rk, om)| {
        WorkerResult::TierList(fetch_tier_list(&dd, r, rk, om))
    });
}

/// Fetches enriched Off-Meta Roulette builds off-thread.
pub fn request_fun_builds(s: &mut State) {
    let Some(dd) = s.dd.clone() else {
        request_meta(s);
        return;
    };
    let role = s.fun_role;
    let rank = s.rank;
    s.loading = true;
    s.error = None;
    s.worker.request((dd, role, rank), |(dd, r, rk)| {
        WorkerResult::FunBuilds(fetch_fun_builds(&dd, r, rk))
    });
}

/// Polls the local League Client (LCU) off-thread and auto-loads the locked champion's matchup build.
pub fn request_lcu(s: &mut State) {
    let Some(dd) = s.dd.clone() else {
        request_meta(s);
        return;
    };
    let rank = s.rank;
    let active_vs = s.vs_name.trim().to_string();
    s.loading = true;
    s.worker.request((dd, rank, active_vs), |(dd, rk, existing_vs)| {
        let lcu = poll_lcu(&dd);
        let auto_build = if lcu.in_champ_select
            && let Some(ref champ) = lcu.local_champion
        {
            let enemy = if !existing_vs.is_empty() {
                existing_vs.as_str()
            } else {
                lcu.lane_opponent.as_deref().unwrap_or("")
            };
            fetch_builds(&dd, champ, lcu.local_role.unwrap_or(Role::Top), rk, enemy).ok()
        } else {
            None
        };
        WorkerResult::Lcu(lcu, auto_build)
    });
}

/// Jumps directly to the Builds tab for a chosen champion and role.
pub fn open_build_for(s: &mut State, champion: String, champ_key: String, role: Role) {
    s.champ_name = champion;
    s.champ_key = if champ_key.is_empty() {
        assets::normalize_champion_key(&s.champ_name)
    } else {
        champ_key
    };
    s.vs_name.clear();
    s.vs_key.clear();
    s.role = if role == Role::All { Role::Top } else { role };
    s.tab = Tab::Builds;
    s.picker_open = None;
    request_builds(s);
}

/// Pivots the active build (or LCU live build) to filter against a specific enemy champion.
pub fn set_matchup_vs(s: &mut State, enemy_name: String, enemy_key: String) {
    s.vs_name = enemy_name;
    s.vs_key = if enemy_key.is_empty() {
        assets::normalize_champion_key(&s.vs_name)
    } else {
        enemy_key
    };
    s.picker_open = None;
    if s.tab == Tab::ChampSelect {
        if let Some(ref local) = s.lcu.local_champion {
            s.champ_name = local.clone();
            s.champ_key = assets::normalize_champion_key(local);
        }
        if let Some(r) = s.lcu.local_role {
            s.role = r;
        }
    }
    request_builds(s);
}

/// Opens the Visual Champion Picker overlay.
pub fn open_picker(s: &mut State, mode: PickerMode) {
    s.picker_open = Some(mode);
    s.picker_search = TextEdit::new("");
    s.picker_tag = None;
}

/// Starts a joyful multi-step decelerating roulette spin driven by `Tx::wake_at`.
pub fn start_roulette_spin(s: &mut State, tx: &mut Tx) {
    let len = s.fun_builds.len();
    if len == 0 {
        return;
    }
    if len == 1 {
        s.roulette_pick = Some(0);
        s.roulette_anim = RouletteAnim::Idle;
        return;
    }
    // Deterministic-feeling pseudo-random jump that always lands on a fresh champion.
    let current = s.roulette_pick.unwrap_or(0);
    s.roulette_seed = s.roulette_seed.wrapping_mul(1103515245).wrapping_add(12345);
    let mut target = (s.roulette_seed / 17) % len;
    if target == current {
        target = (target + 1) % len;
    }
    let steps = 11usize;
    let start_idx = (target + len * 16 - steps) % len;
    s.roulette_pick = Some(start_idx);
    let due = tx.clock() + 0.055;
    s.roulette_anim = RouletteAnim::Spinning {
        steps_left: steps,
        next_at: due,
        target_idx: target,
    };
    tx.wake_at(due);
}

/// Advances the roulette spin state machine on `poll` wakes.
pub fn tick_roulette(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let RouletteAnim::Spinning {
        steps_left,
        next_at,
        target_idx,
    } = s.roulette_anim
    else {
        return false;
    };
    if now + 0.002 < next_at {
        tx.wake_at(next_at);
        return false;
    }
    let len = s.fun_builds.len();
    if len == 0 || steps_left <= 1 {
        s.roulette_pick = (len > 0).then_some(target_idx.min(len.saturating_sub(1)));
        s.roulette_anim = RouletteAnim::Idle;
        return true;
    }
    let next_left = steps_left - 1;
    let next_idx = (s.roulette_pick.unwrap_or(0) + 1) % len;
    s.roulette_pick = Some(next_idx);
    // Ease-out deceleration curve: crisp 55ms ticks slowing dramatically to 240ms at landing.
    let progress = 1.0 - (next_left as f64 / 11.0);
    let delay = 0.055 + 0.195 * progress * progress;
    let due = now + delay;
    s.roulette_anim = RouletteAnim::Spinning {
        steps_left: next_left,
        next_at: due,
        target_idx,
    };
    tx.wake_at(due);
    true
}

/// Handles periodic LCU auto-polling cleanly via `Tx::wake_at` ONLY while on the Live Champ Select tab.
pub fn tick_lcu_poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if s.is_scene || s.tab != Tab::ChampSelect {
        s.lcu_next_poll = None;
        return false;
    }
    let due = match s.lcu_next_poll {
        Some(d) => d,
        None => {
            let next = now + 3.0;
            s.lcu_next_poll = Some(next);
            tx.wake_at(next);
            return false;
        }
    };
    if now + 0.01 < due {
        tx.wake_at(due);
        return false;
    }
    let next = now + 3.0;
    s.lcu_next_poll = Some(next);
    tx.wake_at(next);
    if !s.loading {
        request_lcu(s);
    }
    false
}

/// Renders a real Riot square champion portrait with subtle rim border and graceful initials fallback.
pub fn champ_portrait(
    store: &AssetStore,
    dd_ver: &str,
    champ_key: &str,
    champ_name: &str,
    size: f32,
    radius: f32,
    border_color: Color,
    p: &Palette,
) -> El {
    let img = store.champion_portrait(dd_ver, champ_key);
    let inner = if let Some(px) = assets::ready_pixels(&img) {
        el().w_full()
            .h_full()
            .radius(radius)
            .pixels_fit(px, SurfaceFit::Fill)
    } else {
        el().w_full()
            .h_full()
            .radius(radius)
            .fill(p.surface2)
            .center()
            .child(
                text(theme::initials(champ_name))
                    .font(if size >= 44.0 { ty::CARD_TITLE } else { ty::LABEL_STRONG })
                    .color(p.text_muted),
            )
    };
    el().size(size, size)
        .radius(radius)
        .clip_rounded(radius)
        .fill(p.surface2)
        .border(1.0, border_color)
        .child(inner)
}

/// Renders a real Riot item icon inside a sleek obsidian socket frame.
pub fn item_icon_tile(
    store: &AssetStore,
    dd_ver: &str,
    item_id: i64,
    item_name: &str,
    size: f32,
    border_color: Color,
    p: &Palette,
) -> El {
    let radius = (size * 0.22).clamp(6.0, 10.0);
    let img = store.item_icon(dd_ver, item_id);
    let inner = if let Some(px) = assets::ready_pixels(&img) {
        el().w_full()
            .h_full()
            .radius(radius)
            .pixels_fit(px, SurfaceFit::Fill)
    } else {
        el().w_full()
            .h_full()
            .radius(radius)
            .fill(p.surface2)
            .center()
            .child(text(theme::initials(item_name)).font(ty::MICRO).color(p.text_muted))
    };
    el().size(size, size)
        .radius(radius)
        .clip_rounded(radius)
        .fill(p.bg)
        .border(1.0, border_color)
        .shadow(3.0, 10.0, p.shadow)
        .child(inner)
}

/// Renders a real Riot rune or keystone icon in a crisp circular frame (with optional gold glow for keystones).
pub fn rune_icon_circle(
    store: &AssetStore,
    icon_path: &str,
    name: &str,
    size: f32,
    is_keystone: bool,
    p: &Palette,
) -> El {
    let r = size * 0.5;
    let img = store.rune_icon(icon_path);
    let pad = if is_keystone { 3.0 } else { 2.0 };
    let inner = if let Some(px) = assets::ready_pixels(&img) {
        el().w_full()
            .h_full()
            .pixels_fit(px, SurfaceFit::Fit)
    } else {
        el().w_full()
            .h_full()
            .center()
            .child(text(theme::initials(name)).font(ty::MICRO).color(p.gold))
    };

    let mut frame = el()
        .size(size, size)
        .radius(r)
        .padding(pad)
        .center()
        .fill(if is_keystone { p.surface2 } else { p.bg })
        .border(if is_keystone { 1.5 } else { 1.0 }, if is_keystone { p.gold_border } else { p.border_strong })
        .child(inner);

    if is_keystone {
        frame = frame
            .radial_gradient(
                [0.5, 0.5],
                size * 0.65,
                [(0.0, Color::srgba(0xD4AF6A38)), (1.0, Color::TRANSPARENT)],
            )
            .shadow(4.0, 14.0, Color::srgba(0xD4AF6A28));
    }
    frame
}

/// Renders a real Riot summoner spell icon in a clean rounded socket.
pub fn spell_icon_tile(
    store: &AssetStore,
    dd_ver: &str,
    spell_key: &str,
    spell_name: &str,
    size: f32,
    p: &Palette,
) -> El {
    let radius = (size * 0.22).clamp(5.0, 8.0);
    let img = store.summoner_spell_icon(dd_ver, spell_key);
    let inner = if let Some(px) = assets::ready_pixels(&img) {
        el().w_full()
            .h_full()
            .radius(radius)
            .pixels_fit(px, SurfaceFit::Fill)
    } else {
        el().w_full()
            .h_full()
            .radius(radius)
            .fill(p.surface2)
            .center()
            .child(text(theme::initials(spell_name)).font(ty::MICRO).color(p.text_muted))
    };
    el().size(size, size)
        .radius(radius)
        .clip_rounded(radius)
        .fill(p.surface2)
        .border(1.0, p.border_strong)
        .child(inner)
}

/// Renders a real Riot StatMod shard icon by its display name.
pub fn shard_icon_circle(store: &AssetStore, shard_name: &str, size: f32, p: &Palette) -> El {
    let r = size * 0.5;
    let img = store.stat_shard_icon_by_name(shard_name);
    let inner = if let Some(px) = assets::ready_pixels(&img) {
        el().w_full()
            .h_full()
            .pixels_fit(px, SurfaceFit::Fit)
    } else {
        el().w_full()
            .h_full()
            .center()
            .child(text(theme::initials(shard_name)).font(ty::MICRO).color(p.gold))
    };
    el().size(size, size)
        .radius(r)
        .padding(2.0)
        .fill(p.surface2)
        .border(1.0, p.gold_border)
        .center()
        .child(inner)
}

/// Horizontal segmented lane/role bar with crisp native SVG role icons.
pub fn role_segmented_bar(
    prefix: &str,
    roles: &[Role],
    active_role: Role,
    p: &Palette,
    on_select: impl Fn(&mut State, Role) + Clone + 'static,
) -> El {
    let mut bar = row()
        .gap(3.0)
        .padding(3.0)
        .radius(10.0)
        .fill(p.surface1)
        .border(1.0, p.border);

    for &r in roles {
        let active = active_role == r;
        let cb = on_select.clone();
        let fg = if active { p.text } else { p.text_muted };
        let ic_col = if active { p.gold } else { p.text_faint };
        bar = bar.child(
            row()
                .key(format!("{prefix}-{}", r.label()))
                .role("button")
                .items_center()
                .gap(6.0)
                .px(10.0)
                .py(6.5)
                .radius(7.0)
                .fill(if active { p.surface3 } else { Color::TRANSPARENT })
                .border(1.0, if active { p.border_strong } else { Color::TRANSPARENT })
                .hover(if active { Color::TRANSPARENT } else { p.hover })
                .press(p.press)
                .cursor(Cursor::Pointer)
                .on_press(move |st: &mut State| cb(st, r))
                .child(assets::role_icon_el(r, 14.0, ic_col))
                .child(text(r.label()).font(if active { ty::LABEL_STRONG } else { ty::LABEL }).color(fg)),
        );
    }
    bar
}

fn nav_item(
    key: &str,
    label: &str,
    ic: &'static rune::Icon,
    active: bool,
    badge: Option<El>,
    p: &Palette,
    on_click: impl Fn(&mut State) + 'static,
) -> El {
    let mut content = row()
        .key(key)
        .role("button")
        .w_full()
        .items_center()
        .gap(10.0)
        .px(11.0)
        .py(9.5)
        .radius(9.0)
        .fill(if active { p.surface2 } else { Color::TRANSPARENT })
        .border(1.0, if active { p.border_strong } else { Color::TRANSPARENT })
        .hover(if active { Color::TRANSPARENT } else { p.hover })
        .press(p.press)
        .cursor(Cursor::Pointer)
        .on_press(on_click)
        .child(
            el().w(3.0)
                .h(16.0)
                .radius(2.0)
                .fill(if active { p.gold } else { Color::TRANSPARENT }),
        )
        .child(assets::ui_icon_el(
            ic,
            16.0,
            if active { p.gold } else { p.text_faint },
        ))
        .child(
            text(label)
                .font(if active { ty::LABEL_STRONG } else { ty::LABEL })
                .color(if active { p.text } else { p.text_muted })
                .grow(1.0)
                .truncate(),
        );
    if let Some(b) = badge {
        content = content.child(b);
    }
    content
}

fn view_sidebar(s: &State, p: &Palette) -> El {
    let patch_str = s
        .dd
        .as_ref()
        .map(|d| format!("v{}", d.patch_label))
        .unwrap_or_else(|| "Sync...".into());

    let (lcu_dot, lcu_label, lcu_fg) = if s.lcu.in_champ_select {
        (p.gold, "In Champ Select", p.gold_bright)
    } else if s.lcu.connected {
        (p.emerald, "League Connected", p.emerald)
    } else {
        (p.text_faint, "League Offline", p.text_faint)
    };

    let lcu_nav_badge = s
        .lcu
        .in_champ_select
        .then(|| micro_pill("LIVE", p.gold_bright, p.gold_soft, p.gold_border));

    let mut rank_row = row()
        .w_full()
        .gap(3.0)
        .padding(3.0)
        .radius(9.0)
        .fill(p.surface1)
        .border(1.0, p.border);

    for rk in RankBracket::ALL_OPTS {
        let active = s.rank == rk;
        rank_row = rank_row.child(
            el().key(format!("rk-{}", rk.label()))
                .role("button")
                .grow(1.0)
                .py(6.0)
                .center()
                .radius(6.5)
                .fill(if active { p.surface3 } else { Color::TRANSPARENT })
                .border(1.0, if active { p.gold_border } else { Color::TRANSPARENT })
                .hover(if active { Color::TRANSPARENT } else { p.hover })
                .cursor(Cursor::Pointer)
                .on_press(move |st: &mut State| {
                    st.rank = rk;
                    match st.tab {
                        Tab::Builds => request_builds(st),
                        Tab::TierList => request_tier_list(st),
                        Tab::OffMeta => request_fun_builds(st),
                        Tab::ChampSelect => request_lcu(st),
                    }
                })
                .child(
                    text(match rk {
                        RankBracket::EmeraldPlus => "Em+",
                        RankBracket::DiamondPlus => "Dia+",
                        RankBracket::All => "All",
                    })
                    .font(if active { ty::LABEL_STRONG } else { ty::LABEL })
                    .color(if active { p.gold_bright } else { p.text_muted }),
                ),
        );
    }

    col()
        .w(224.0)
        .h_full()
        .px(12.0)
        .py(18.0)
        .gap(16.0)
        .fill(p.sidebar)
        .border_sides([0.0, 1.0, 0.0, 0.0], p.border)
        // Brand Header
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .px(4.0)
                .child(
                    row()
                        .items_center()
                        .gap(9.0)
                        .child(
                            el().size(28.0, 28.0)
                                .radius(8.0)
                                .fill(p.gold)
                                .gradient(p.gold_bright, p.gold)
                                .shadow(3.0, 12.0, Color::srgba(0xD4AF6A44))
                                .center()
                                .child(
                                    text("C")
                                        .font(ty::CARD_TITLE)
                                        .color(Color::srgb(0x0A0B0F)),
                                ),
                        )
                        .child(
                            col()
                                .gap(1.0)
                                .child(text("Coachless").font(ty::CARD_TITLE).color(p.text))
                                .child(text("League WPA").font(ty::MICRO).color(p.text_faint)),
                        ),
                )
                .child(micro_pill(patch_str, p.gold, p.gold_soft, p.gold_border)),
        )
        // Quick Champion Picker Launcher
        .child(
            row()
                .key("sidebar-browse-champs")
                .role("button")
                .w_full()
                .items_center()
                .justify_between()
                .px(11.0)
                .py(8.5)
                .radius(9.0)
                .fill(p.surface1)
                .border(1.0, p.border_strong)
                .hover(p.hover)
                .hover_border(p.gold_border)
                .press(p.press)
                .cursor(Cursor::Pointer)
                .on_press(|st: &mut State| open_picker(st, PickerMode::Champion))
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(assets::ui_icon_el(&assets::icons::SEARCH, 14.0, p.text_muted))
                        .child(text("Browse Champions").font(ty::LABEL).color(p.text_muted)),
                )
                .child(micro_pill("/", p.text_faint, p.surface2, p.border)),
        )
        // Main Navigation
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(
                    el().px(6.0)
                        .pb(4.0)
                        .child(text("NAVIGATION").font(ty::MICRO).color(p.text_faint)),
                )
                .child(nav_item(
                    "nav-builds",
                    "Builds & Matchups",
                    &assets::icons::SWORDS,
                    s.tab == Tab::Builds,
                    None,
                    p,
                    |st| {
                        st.tab = Tab::Builds;
                        if st.builds.is_none() && !st.is_scene {
                            request_builds(st);
                        }
                    },
                ))
                .child(nav_item(
                    "nav-fun",
                    "Off-Meta Roulette",
                    &assets::icons::DICE,
                    s.tab == Tab::OffMeta,
                    None,
                    p,
                    |st| {
                        st.tab = Tab::OffMeta;
                        if st.fun_builds.is_empty() && !st.is_scene {
                            request_fun_builds(st);
                        }
                    },
                ))
                .child(nav_item(
                    "nav-tl",
                    "Tier List",
                    &assets::icons::TROPHY,
                    s.tab == Tab::TierList,
                    None,
                    p,
                    |st| {
                        st.tab = Tab::TierList;
                        if st.tier_list.is_empty() && !st.is_scene {
                            request_tier_list(st);
                        }
                    },
                ))
                .child(nav_item(
                    "nav-lcu",
                    "Champ Select",
                    &assets::icons::BOLT,
                    s.tab == Tab::ChampSelect,
                    lcu_nav_badge,
                    p,
                    |st| {
                        st.tab = Tab::ChampSelect;
                        if !st.is_scene {
                            request_lcu(st);
                        }
                    },
                )),
        )
        .child(el().grow(1.0))
        // Footer: LCU Beacon & Rank Bracket
        .child(
            col()
                .w_full()
                .gap(10.0)
                .pt(14.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], p.border)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(8.0)
                        .px(9.0)
                        .py(7.0)
                        .radius(8.0)
                        .fill(p.surface1)
                        .border(1.0, p.border)
                        .child(el().size(7.0, 7.0).radius(4.0).fill(lcu_dot))
                        .child(text(lcu_label).font(ty::LABEL).color(lcu_fg).truncate()),
                )
                .child(
                    el().px(4.0)
                        .child(text("RANK BRACKET").font(ty::MICRO).color(p.text_faint)),
                )
                .child(rank_row),
        )
}

/// Top-level Rune view function composing the sidebar, active stage, and optional Champion Picker modal.
pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let p = palette();

    let stage_content = match s.tab {
        Tab::Builds => builds::view_builds_tab(s, &p),
        Tab::OffMeta => roulette::view_roulette_tab(s, &p),
        Tab::TierList => tierlist::view_tierlist_tab(s, &p),
        Tab::ChampSelect => lcu_view::view_lcu_tab(s, &p),
    };

    let mut root = el()
        .key("app-root")
        .w_full()
        .h_full()
        .fill(p.bg)
        .motion(motion::SNAPPY)
        .child(
            row()
                .w_full()
                .h_full()
                .child(view_sidebar(s, &p))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .h_full()
                        .px(24.0)
                        .py(20.0)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(stage_content),
                ),
        );

    if let Some(mode) = s.picker_open {
        root = root.child(picker::view_picker_overlay(s, mode, &p));
    }

    root
}

/// Helper for rendering an iconic splash art backdrop with directional obsidian gradient scrim.
pub fn splash_backdrop(
    store: &AssetStore,
    champ_key: &str,
    radius: f32,
    p: &Palette,
) -> El {
    let splash = store.champion_centered_splash(champ_key);
    let mut layer = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(radius)
        .clip_rounded(radius)
        .fill(p.surface2);

    if let Some(px) = assets::ready_pixels(&splash) {
        layer = layer.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels_fit(px, SurfaceFit::Fill)
                .surface_anchor(Align::Center, Align::Center),
        );
    }

    // Left-to-right directional obsidian scrim (PI/2 = left-to-right in CSS angle convention)
    // keeps foreground text >10:1 contrast on the left while letting Riot splash art shine vibrantly.
    layer
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .linear_gradient(
                    std::f32::consts::FRAC_PI_2,
                    [
                        (0.0, Color::srgba(0x090A0FE8)),
                        (0.34, Color::srgba(0x090A0FAD)),
                        (0.66, Color::srgba(0x090A0F38)),
                        (1.0, Color::srgba(0x090A0F24)),
                    ],
                ),
        )
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .gradient(Color::srgba(0x090A0F00), Color::srgba(0x090A0F88)),
        )
}
