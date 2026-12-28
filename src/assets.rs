//! Riot Data Dragon / CommunityDragon image caching and native Rune GPU SVG icon system.
//!
//! # Architecture & Rune Invariants
//! - **Zero UI-thread I/O**: Every getter on [`AssetStore`] (`champion_portrait`, `champion_splash`,
//!   `champion_centered_splash`, `item_icon`, `rune_icon`, `summoner_spell_icon`, `stat_shard_icon`)
//!   is O(1) in-memory and never touches the filesystem or network on the calling thread. Cache
//!   misses dispatch onto Rune's dedicated background fetch pool (`ImageCache::fetch_keyed`),
//!   which checks `%LOCALAPPDATA%\coachless-rune\cache` (or temp dir fallback), downloads on a
//!   disk miss via a pooled `reqwest::blocking::Client`, atomically writes to disk, and hands the
//!   encoded bytes to Rune's decoder workers before invoking the app's `Waker`.
//! - **Strong handle retention**: [`AssetStore`] retains strong [`rune::Image`] handles so
//!   switching tabs or scrolling never evicts decoded textures unnecessarily.
//! - **Headless deterministic renders**: [`AssetStore::prefetch_demo_blocking`] and
//!   [`AssetStore::prefetch_bundle_blocking`] warm the disk cache in parallel and decode every
//!   fixture image before frame 1, and [`AssetStore::all_ready`] plugs directly into
//!   `App::settle_ready`.
//! - **Crisp native vector icons**: [`icons`] exposes static [`rune::Icon`] definitions rendered
//!   directly by Rune's GPU SVG engine via [`rune::icon`] at any DPI.

use reqwest::blocking::Client;
use rune::tok::type_;
use rune::{
    Align, Color, El, Icon, Image, ImageCache, ImageError, ImageId, Pixels, SurfaceFit, TextStyle,
    Waker, el, icon, text,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::coachless::Role;

/// Fallback Riot Data Dragon version when metadata has not loaded yet.
pub const DEFAULT_DDRAGON_VERSION: &str = "16.24.1";

const DDRAGON_CDN: &str = "https://ddragon.leagueoflegends.com/cdn";
const CDRAGON_GAME_ASSETS: &str =
    "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/v1";

static HTTP_CLIENT: OnceLock<Client> = OnceLock::new();
static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

fn shared_http_client() -> Result<&'static Client, ImageError> {
    if let Some(c) = HTTP_CLIENT.get() {
        return Ok(c);
    }
    let built = Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .pool_max_idle_per_host(8)
        .user_agent("coachless-rune/0.1.0")
        .build()
        .map_err(|e| ImageError(format!("asset HTTP client init failed: {e}")))?;
    Ok(HTTP_CLIENT.get_or_init(|| built))
}

/// Resolves the default disk cache directory: `%LOCALAPPDATA%\coachless-rune\cache` on Windows
/// (or `$XDG_CACHE_HOME/coachless-rune` on Unix), falling back to `<temp_dir>/coachless-rune/cache`.
///
/// Pure env-var lookup; performs no filesystem I/O.
pub fn default_cache_dir() -> PathBuf {
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA")
        && !local_app_data.is_empty()
    {
        return PathBuf::from(local_app_data)
            .join("coachless-rune")
            .join("cache");
    }
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("coachless-rune");
    }
    std::env::temp_dir().join("coachless-rune").join("cache")
}

/// Normalizes a champion display name or Data Dragon key into the exact Riot Data Dragon asset key.
///
/// Examples: `"Cho'Gath"` -> `"Chogath"`, `"Kog'Maw"` -> `"KogMaw"`, `"Wukong"` -> `"MonkeyKing"`,
/// `"Lee Sin"` -> `"LeeSin"`, `"Dr. Mundo"` -> `"DrMundo"`, `"K'Sante"` -> `"KSante"`.
/// Already-valid Data Dragon keys like `"KogMaw"`, `"Chogath"`, `"Draven"` pass through cleanly.
pub fn normalize_champion_key(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lowered: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match lowered.as_str() {
        "aurelionsol" | "asol" => "AurelionSol".into(),
        "belveth" => "Belveth".into(),
        "chogath" | "cho" => "Chogath".into(),
        "drmundo" | "mundo" => "DrMundo".into(),
        "fiddlesticks" => "Fiddlesticks".into(),
        "jarvaniv" | "j4" => "JarvanIV".into(),
        "kaisa" => "Kaisa".into(),
        "khazix" => "Khazix".into(),
        "kogmaw" | "kog" => "KogMaw".into(),
        "ksante" => "KSante".into(),
        "leblanc" | "lb" => "Leblanc".into(),
        "leesin" => "LeeSin".into(),
        "masteryi" | "yi" => "MasterYi".into(),
        "missfortune" | "mf" => "MissFortune".into(),
        "monkeyking" | "wukong" => "MonkeyKing".into(),
        "nunu" | "nunuwillump" => "Nunu".into(),
        "reksai" => "RekSai".into(),
        "renata" | "renataglasc" => "Renata".into(),
        "tahmkench" | "tk" => "TahmKench".into(),
        "twistedfate" | "tf" => "TwistedFate".into(),
        "velkoz" | "vel" => "Velkoz".into(),
        "xinzhao" | "xin" => "XinZhao".into(),
        _ => trimmed
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect(),
    }
}

fn effective_dd_ver(dd_ver: &str) -> &str {
    let trimmed = dd_ver.trim();
    if trimmed.is_empty() {
        DEFAULT_DDRAGON_VERSION
    } else {
        trimmed
    }
}

/// Riot Data Dragon URL for a champion square portrait (`120x120` PNG).
pub fn champion_portrait_url(dd_ver: &str, champ_key: &str) -> String {
    let ver = effective_dd_ver(dd_ver);
    let key = normalize_champion_key(champ_key);
    format!("{DDRAGON_CDN}/{ver}/img/champion/{key}.png")
}

/// Riot Data Dragon URL for a champion splash art (`1215x717` JPEG).
pub fn champion_splash_url(champ_key: &str, skin: u32) -> String {
    let key = normalize_champion_key(champ_key);
    format!("{DDRAGON_CDN}/img/champion/splash/{key}_{skin}.jpg")
}

/// Riot Data Dragon URL for a centered champion splash art (ideal for hero banners and cards).
pub fn champion_centered_splash_url(champ_key: &str, skin: u32) -> String {
    let key = normalize_champion_key(champ_key);
    format!("{DDRAGON_CDN}/img/champion/centered/{key}_{skin}.jpg")
}

/// Riot Data Dragon URL for an item icon (`64x64` PNG).
pub fn item_icon_url(dd_ver: &str, item_id: i64) -> String {
    let ver = effective_dd_ver(dd_ver);
    format!("{DDRAGON_CDN}/{ver}/img/item/{item_id}.png")
}

/// Riot Data Dragon URL for a rune, keystone, or tree icon (`icon_path` from `runesReforged.json`).
pub fn rune_icon_url(icon_path: &str) -> String {
    let clean = icon_path.trim().trim_start_matches('/');
    format!("{DDRAGON_CDN}/img/{clean}")
}

/// Riot Data Dragon URL for a summoner spell icon (`64x64` PNG).
pub fn summoner_spell_url(dd_ver: &str, spell_key: &str) -> String {
    let ver = effective_dd_ver(dd_ver);
    let clean = spell_key.trim().trim_end_matches(".png");
    format!("{DDRAGON_CDN}/{ver}/img/spell/{clean}.png")
}

/// Maps a Riot stat shard ID (e.g. `5008` Adaptive Force, `5005` Attack Speed) to its Data Dragon
/// `perk-images/StatMods/...` icon path.
pub fn stat_shard_icon_path(shard_id: i64) -> Option<&'static str> {
    match shard_id {
        5001 => Some("perk-images/StatMods/StatModsHealthScalingIcon.png"),
        5002 => Some("perk-images/StatMods/StatModsArmorIcon.png"),
        5003 => Some("perk-images/StatMods/StatModsMagicResIcon.png"),
        5005 => Some("perk-images/StatMods/StatModsAttackSpeedIcon.png"),
        5007 => Some("perk-images/StatMods/StatModsCDRScalingIcon.png"),
        5008 => Some("perk-images/StatMods/StatModsAdaptiveForceIcon.png"),
        5010 => Some("perk-images/StatMods/StatModsMovementSpeedIcon.png"),
        5011 => Some("perk-images/StatMods/StatModsHealthPlusIcon.png"),
        5013 => Some("perk-images/StatMods/StatModsTenacityIcon.png"),
        _ => None,
    }
}

/// Maps a stat shard display name (matching `RecommendedBuild::selected_shards`) to its shard ID.
pub fn stat_shard_id_by_name(name: &str) -> Option<i64> {
    match name.trim().to_ascii_lowercase().as_str() {
        "health scaling" => Some(5001),
        "armor" => Some(5002),
        "magic resist" => Some(5003),
        "attack speed" => Some(5005),
        "ability haste" => Some(5007),
        "adaptive force" => Some(5008),
        "move speed" => Some(5010),
        "health" => Some(5011),
        "tenacity & slow resist" | "tenacity" => Some(5013),
        _ => None,
    }
}

/// Riot Data Dragon URL for a stat shard icon, if the shard ID is recognized.
pub fn stat_shard_icon_url(shard_id: i64) -> Option<String> {
    stat_shard_icon_path(shard_id).map(rune_icon_url)
}

/// Canonical identifier for every remotely cached Riot image asset.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AssetKey {
    ChampionPortrait { dd_ver: String, key: String },
    ChampionSplash { key: String, skin: u32 },
    ChampionCenteredSplash { key: String, skin: u32 },
    ItemIcon { dd_ver: String, item_id: i64 },
    RuneIcon { icon_path: String },
    SummonerSpellIcon { dd_ver: String, key: String },
    StatShardIcon { shard_id: i64 },
}

impl AssetKey {
    /// Primary and fallback remote URLs for this asset.
    pub fn urls(&self) -> Vec<String> {
        match self {
            AssetKey::ChampionPortrait { dd_ver, key } => {
                vec![champion_portrait_url(dd_ver, key)]
            }
            AssetKey::ChampionSplash { key, skin } => {
                let mut urls = vec![champion_splash_url(key, *skin)];
                // Riot historically used mixed-case FiddleSticks on older splash assets.
                if key.eq_ignore_ascii_case("Fiddlesticks") {
                    urls.push(format!(
                        "{DDRAGON_CDN}/img/champion/splash/FiddleSticks_{skin}.jpg"
                    ));
                }
                urls.push(champion_centered_splash_url(key, *skin));
                urls
            }
            AssetKey::ChampionCenteredSplash { key, skin } => {
                let mut urls = vec![
                    champion_centered_splash_url(key, *skin),
                    champion_splash_url(key, *skin),
                ];
                if key.eq_ignore_ascii_case("Fiddlesticks") {
                    urls.push(format!(
                        "{DDRAGON_CDN}/img/champion/splash/FiddleSticks_{skin}.jpg"
                    ));
                }
                urls
            }
            AssetKey::ItemIcon { dd_ver, item_id } => {
                vec![item_icon_url(dd_ver, *item_id)]
            }
            AssetKey::RuneIcon { icon_path } => {
                let clean = icon_path.trim().trim_start_matches('/');
                if clean.is_empty() {
                    return Vec::new();
                }
                let mut urls = vec![rune_icon_url(clean)];
                // CommunityDragon lowercase fallback for edge-case rune paths.
                urls.push(format!(
                    "{CDRAGON_GAME_ASSETS}/{}",
                    clean.to_ascii_lowercase()
                ));
                urls
            }
            AssetKey::SummonerSpellIcon { dd_ver, key } => {
                if key.trim().is_empty() {
                    return Vec::new();
                }
                vec![summoner_spell_url(dd_ver, key)]
            }
            AssetKey::StatShardIcon { shard_id } => stat_shard_icon_url(*shard_id)
                .into_iter()
                .collect(),
        }
    }

    /// Relative path inside the disk cache root, sanitized against directory traversal.
    pub fn relative_cache_path(&self) -> PathBuf {
        match self {
            AssetKey::ChampionPortrait { dd_ver, key } => PathBuf::from("v")
                .join(sanitize_segment(effective_dd_ver(dd_ver)))
                .join("champion")
                .join(format!("{}.png", sanitize_segment(key))),
            AssetKey::ChampionSplash { key, skin } => PathBuf::from("splash")
                .join(format!("{}_{skin}.jpg", sanitize_segment(key))),
            AssetKey::ChampionCenteredSplash { key, skin } => PathBuf::from("centered")
                .join(format!("{}_{skin}.jpg", sanitize_segment(key))),
            AssetKey::ItemIcon { dd_ver, item_id } => PathBuf::from("v")
                .join(sanitize_segment(effective_dd_ver(dd_ver)))
                .join("item")
                .join(format!("{item_id}.png")),
            AssetKey::RuneIcon { icon_path } => {
                let mut p = PathBuf::from("img");
                let clean = icon_path.split('?').next().unwrap_or(icon_path);
                for seg in clean.split(['/', '\\']) {
                    let s = sanitize_segment(seg);
                    if !s.is_empty() {
                        p.push(s);
                    }
                }
                p
            }
            AssetKey::SummonerSpellIcon { dd_ver, key } => PathBuf::from("v")
                .join(sanitize_segment(effective_dd_ver(dd_ver)))
                .join("spell")
                .join(format!("{}.png", sanitize_segment(key.trim_end_matches(".png")))),
            AssetKey::StatShardIcon { shard_id } => {
                PathBuf::from("shards").join(format!("{shard_id}.png"))
            }
        }
    }

    /// Full path inside `cache_dir`.
    pub fn cache_path(&self, cache_dir: &Path) -> PathBuf {
        cache_dir.join(self.relative_cache_path())
    }

    /// Deterministic 32-byte [`ImageId`] for Rune's [`ImageCache::fetch_keyed`].
    pub fn image_id(&self) -> ImageId {
        let canonical = self.canonical_id_string();
        derive_image_id(canonical.as_bytes())
    }

    fn canonical_id_string(&self) -> String {
        match self {
            AssetKey::ChampionPortrait { dd_ver, key } => {
                format!("portrait:{}:{key}", effective_dd_ver(dd_ver))
            }
            AssetKey::ChampionSplash { key, skin } => format!("splash:{key}:{skin}"),
            AssetKey::ChampionCenteredSplash { key, skin } => format!("centered:{key}:{skin}"),
            AssetKey::ItemIcon { dd_ver, item_id } => {
                format!("item:{}:{item_id}", effective_dd_ver(dd_ver))
            }
            AssetKey::RuneIcon { icon_path } => format!("rune:{icon_path}"),
            AssetKey::SummonerSpellIcon { dd_ver, key } => {
                format!("spell:{}:{key}", effective_dd_ver(dd_ver))
            }
            AssetKey::StatShardIcon { shard_id } => format!("shard:{shard_id}"),
        }
    }
}

fn sanitize_segment(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        String::new()
    } else {
        cleaned.replace("..", "_")
    }
}

/// Derives a collision-resistant 32-byte key from `bytes` using four domain-separated 64-bit
/// FNV-1a + SplitMix64 lanes (no extra hashing crate required).
fn derive_image_id(bytes: &[u8]) -> ImageId {
    const SEEDS: [u64; 4] = [
        0xcbf29ce484222325,
        0x84222325cbf29ce4,
        0x9e3779b97f4a7c15,
        0xbf58476d1ce4e5b9,
    ];
    const PRIMES: [u64; 4] = [
        0x00000100000001b3,
        0x00000100000001b5,
        0x9e3779b97f4a7c15,
        0x94d049bb133111eb,
    ];

    let mut out = [0u8; 32];
    for lane in 0..4 {
        let mut h = SEEDS[lane] ^ (bytes.len() as u64).wrapping_mul(PRIMES[lane]);
        for (idx, &b) in bytes.iter().enumerate() {
            h ^= u64::from(b).wrapping_add((idx as u64).wrapping_mul(lane as u64 + 1));
            h = h.wrapping_mul(PRIMES[lane]);
            h = h.rotate_left(13);
        }
        // Final SplitMix64 avalanche
        h ^= h >> 30;
        h = h.wrapping_mul(0xbf58476d1ce4e5b9);
        h ^= h >> 27;
        h = h.wrapping_mul(0x94d049bb133111eb);
        h ^= h >> 31;
        out[lane * 8..(lane + 1) * 8].copy_from_slice(&h.to_le_bytes());
    }
    out
}

/// Checks image magic bytes so HTML 404/Cloudflare pages never poison the disk cache.
pub fn is_valid_image_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 8 {
        return false;
    }
    // PNG
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return true;
    }
    // JPEG
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return true;
    }
    // WebP
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return true;
    }
    // GIF
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return true;
    }
    // SVG
    if let Ok(head) = std::str::from_utf8(&bytes[..bytes.len().min(256)]) {
        let trimmed = head.trim_start();
        if trimmed.starts_with("<svg") || trimmed.contains("<svg") {
            return true;
        }
    }
    false
}

/// Runs on a background worker thread: reads from disk cache or downloads from Riot CDN and
/// atomically writes to disk. Never called on the UI thread.
fn fetch_or_load_cached(
    disk_path: &Path,
    urls: &[String],
    max_bytes: usize,
) -> Result<Arc<[u8]>, ImageError> {
    if let Ok(cached) = std::fs::read(disk_path)
        && cached.len() <= max_bytes
        && is_valid_image_bytes(&cached)
    {
        return Ok(Arc::from(cached));
    }

    if urls.is_empty() {
        return Err(ImageError("no URL configured for asset".into()));
    }

    let client = shared_http_client()?;
    let mut last_err = String::from("download failed");

    for url in urls {
        match client.get(url).send() {
            Ok(resp) if resp.status().is_success() => match resp.bytes() {
                Ok(body) => {
                    if body.len() > max_bytes {
                        last_err = format!("asset exceeds {max_bytes} byte limit");
                        continue;
                    }
                    if !is_valid_image_bytes(&body) {
                        last_err = format!("non-image response from {url}");
                        continue;
                    }
                    let slice = body.as_ref();
                    let _ = write_cache_file_atomic(disk_path, slice);
                    return Ok(Arc::from(slice));
                }
                Err(e) => {
                    last_err = format!("body read failed for {url}: {e}");
                }
            },
            Ok(resp) => {
                last_err = format!("HTTP {} for {url}", resp.status());
            }
            Err(e) => {
                last_err = format!("request failed for {url}: {e}");
            }
        }
    }

    Err(ImageError(last_err))
}

fn write_cache_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("asset");
    let tmp_path = path.with_file_name(format!(".{file_name}.{pid}.{seq}.tmp"));

    std::fs::write(&tmp_path, bytes)?;
    match std::fs::rename(&tmp_path, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            // On Windows, rename can fail if a concurrent worker already created `path`.
            let _ = std::fs::remove_file(&tmp_path);
            if path.exists() { Ok(()) } else { Err(err) }
        }
    }
}

struct StoreState {
    image_cache: Option<ImageCache>,
    handles: HashMap<AssetKey, Image>,
}

struct AssetStoreInner {
    cache_dir: PathBuf,
    state: Mutex<StoreState>,
}

/// Thread-safe, UI-thread-safe Riot image asset cache backed by local disk storage and Rune's
/// off-thread [`ImageCache`] fetch & decode workers.
///
/// Cloning [`AssetStore`] is cheap (`Arc` clone) and shares the same decoded texture handles.
#[derive(Clone)]
pub struct AssetStore {
    inner: Arc<AssetStoreInner>,
}

impl Default for AssetStore {
    fn default() -> Self {
        Self::unbound()
    }
}

impl AssetStore {
    /// Creates an [`AssetStore`] ready to fetch & decode immediately with `waker` (from
    /// `AppSpec::setup`).
    pub fn new(waker: Waker) -> Self {
        Self::with_cache_dir(waker, default_cache_dir())
    }

    /// Creates an unbound [`AssetStore`] safe for `State::default()`. Call [`Self::attach_waker`]
    /// inside `AppSpec::setup` before frames request images.
    pub fn unbound() -> Self {
        Self {
            inner: Arc::new(AssetStoreInner {
                cache_dir: default_cache_dir(),
                state: Mutex::new(StoreState {
                    image_cache: None,
                    handles: HashMap::new(),
                }),
            }),
        }
    }

    /// Creates an [`AssetStore`] with a no-op waker, ideal for headless `--scene` renders and tests.
    pub fn headless() -> Self {
        Self::new(Arc::new(|| {}))
    }

    /// Creates an [`AssetStore`] using a custom disk cache directory (useful for tests or custom
    /// data locations).
    pub fn with_cache_dir(waker: Waker, cache_dir: PathBuf) -> Self {
        Self {
            inner: Arc::new(AssetStoreInner {
                cache_dir,
                state: Mutex::new(StoreState {
                    image_cache: Some(ImageCache::new(waker)),
                    handles: HashMap::new(),
                }),
            }),
        }
    }

    /// Attaches the Rune `Waker` from `AppSpec::setup` if not already attached.
    ///
    /// Idempotent: if an `ImageCache` is already present (for example after headless preloading),
    /// existing decoded handles are preserved.
    pub fn attach_waker(&self, waker: Waker) {
        let mut st = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if st.image_cache.is_none() {
            st.image_cache = Some(ImageCache::new(waker));
        }
    }

    /// Returns `true` once a Rune [`ImageCache`] is attached.
    pub fn is_attached(&self) -> bool {
        let st = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.image_cache.is_some()
    }

    /// Returns the disk cache root path.
    pub fn cache_dir(&self) -> &Path {
        &self.inner.cache_dir
    }

    /// O(1) non-blocking lookup/dispatch for any [`AssetKey`].
    ///
    /// Performs **zero** file or network I/O on the calling thread. Returns `None` only if the
    /// store is still unbound (no waker attached yet) or the key resolves to no valid URL.
    pub fn get(&self, key: AssetKey) -> Option<Image> {
        let mut st = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = st.handles.get(&key) {
            return Some(existing.clone());
        }
        let cache = st.image_cache.as_ref()?;
        let urls = key.urls();
        if urls.is_empty() {
            return None;
        }
        let disk_path = key.cache_path(&self.inner.cache_dir);
        let id = key.image_id();
        let img = cache.fetch_keyed(id, move |max_bytes| {
            fetch_or_load_cached(&disk_path, &urls, max_bytes)
        });
        st.handles.insert(key, img.clone());
        Some(img)
    }

    /// Champion square portrait (`120x120` PNG). Accepts either a DDragon key (`"Chogath"`) or a
    /// display name (`"Cho'Gath"`).
    pub fn champion_portrait(&self, dd_ver: &str, champ_key: &str) -> Option<Image> {
        let key = normalize_champion_key(champ_key);
        if key.is_empty() {
            return None;
        }
        self.get(AssetKey::ChampionPortrait {
            dd_ver: effective_dd_ver(dd_ver).to_string(),
            key,
        })
    }

    /// Champion wide splash art (`splash/{key}_0.jpg`), with automatic fallback to centered splash.
    pub fn champion_splash(&self, champ_key: &str) -> Option<Image> {
        self.champion_splash_skin(champ_key, 0)
    }

    /// Champion splash art for a specific skin index.
    pub fn champion_splash_skin(&self, champ_key: &str, skin: u32) -> Option<Image> {
        let key = normalize_champion_key(champ_key);
        if key.is_empty() {
            return None;
        }
        self.get(AssetKey::ChampionSplash { key, skin })
    }

    /// Champion centered splash art (`centered/{key}_0.jpg`, falling back to `splash/{key}_0.jpg`),
    /// ideal for hero banners and Off-Meta Roulette cards where the champion stays framed cleanly.
    pub fn champion_centered_splash(&self, champ_key: &str) -> Option<Image> {
        let key = normalize_champion_key(champ_key);
        if key.is_empty() {
            return None;
        }
        self.get(AssetKey::ChampionCenteredSplash { key, skin: 0 })
    }

    /// Riot Data Dragon item icon (`64x64` PNG). Returns `None` for non-positive item IDs.
    pub fn item_icon(&self, dd_ver: &str, item_id: i64) -> Option<Image> {
        if item_id <= 0 {
            return None;
        }
        self.get(AssetKey::ItemIcon {
            dd_ver: effective_dd_ver(dd_ver).to_string(),
            item_id,
        })
    }

    /// Riot Data Dragon keystone, minor rune, or rune tree icon from `runesReforged.json`'s `icon`
    /// path (e.g. `"perk-images/Styles/Precision/LethalTempo/LethalTempoTemp.png"`).
    pub fn rune_icon(&self, icon_path: &str) -> Option<Image> {
        let clean = icon_path.trim().trim_start_matches('/');
        if clean.is_empty() {
            return None;
        }
        self.get(AssetKey::RuneIcon {
            icon_path: clean.to_string(),
        })
    }

    /// Riot Data Dragon summoner spell icon (e.g. `"SummonerFlash"`, `"SummonerBarrier"`).
    pub fn summoner_spell_icon(&self, dd_ver: &str, spell_key: &str) -> Option<Image> {
        let clean = spell_key.trim().trim_end_matches(".png");
        if clean.is_empty() {
            return None;
        }
        self.get(AssetKey::SummonerSpellIcon {
            dd_ver: effective_dd_ver(dd_ver).to_string(),
            key: clean.to_string(),
        })
    }

    /// Riot Data Dragon stat shard icon (e.g. `5008` Adaptive Force, `5005` Attack Speed).
    pub fn stat_shard_icon(&self, shard_id: i64) -> Option<Image> {
        stat_shard_icon_path(shard_id)?;
        self.get(AssetKey::StatShardIcon { shard_id })
    }

    /// Riot Data Dragon stat shard icon looked up by display name (e.g. `"Adaptive Force"`,
    /// `"Attack Speed"`, `"Health Scaling"` from `RecommendedBuild::selected_shards`).
    pub fn stat_shard_icon_by_name(&self, name: &str) -> Option<Image> {
        self.stat_shard_icon(stat_shard_id_by_name(name)?)
    }

    /// Number of currently tracked assets that have not finished fetching/decoding yet.
    pub fn pending_count(&self) -> usize {
        let st = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.handles
            .values()
            .filter(|img| !img.is_ready() && img.error().is_none())
            .count()
    }

    /// Number of currently tracked assets that decoded cleanly and are ready to draw.
    pub fn loaded_count(&self) -> usize {
        let st = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.handles
            .values()
            .filter(|img| img.is_ready() && img.error().is_none())
            .count()
    }

    /// Returns `true` when every requested asset has finished (either ready or errored).
    ///
    /// Pass directly to `App::settle_ready(Duration::from_secs(15), |s| s.assets.all_ready())`.
    pub fn all_ready(&self) -> bool {
        self.pending_count() == 0
    }

    /// Clears any failed image handles so the next view frame retries downloading them (e.g. after
    /// recovering from offline mode).
    pub fn retry_failed(&self) {
        let mut st = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let failed: Vec<AssetKey> = st
            .handles
            .iter()
            .filter_map(|(k, img)| img.error().is_some().then(|| k.clone()))
            .collect();
        for key in failed {
            st.handles.remove(&key);
        }
    }

    /// Non-blocking batch prefetch: queues every asset in `bundle` onto the background workers.
    /// Safe to call from UI handlers or state updates with zero UI-thread blocking.
    pub fn prefetch_bundle(&self, bundle: &AssetBundle) {
        for key in bundle.keys() {
            let _ = self.get(key);
        }
    }

    /// Blocks until every currently queued image in this store finishes fetching & decoding.
    ///
    /// **Headless / scene setup only** — never call on the interactive UI frame loop!
    pub fn wait_all(&self) {
        let handles: Vec<Image> = {
            let st = self
                .inner
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.handles.values().cloned().collect()
        };
        for img in &handles {
            let _ = img.wait();
        }
    }

    /// Warms the disk cache in parallel across worker threads, then queues and waits for Rune to
    /// decode every asset in `bundle`.
    ///
    /// Ideal for headless `--scene` renders so PNG captures show 100% real Riot art on frame 1.
    /// Never call from `view`.
    pub fn prefetch_bundle_blocking(&self, bundle: &AssetBundle) {
        if !self.is_attached() {
            self.attach_waker(Arc::new(|| {}));
        }
        let keys = bundle.keys();
        let cache_dir = self.inner.cache_dir.clone();

        // Warm disk cache in parallel (up to 8 concurrent workers) so cold runs finish fast.
        let worker_count = keys.len().clamp(1, 8);
        let chunk_size = keys.len().div_ceil(worker_count);
        std::thread::scope(|scope| {
            for chunk in keys.chunks(chunk_size) {
                let dir = cache_dir.clone();
                scope.spawn(move || {
                    for key in chunk {
                        let path = key.cache_path(&dir);
                        if path.exists() {
                            continue;
                        }
                        let urls = key.urls();
                        let _ = fetch_or_load_cached(&path, &urls, 16 * 1024 * 1024);
                    }
                });
            }
        });

        let handles: Vec<Image> = keys.into_iter().filter_map(|k| self.get(k)).collect();
        for img in &handles {
            let _ = img.wait();
        }
    }

    /// Convenience helper for headless `--scene` demo renders: pre-fetches & decodes all demo
    /// champions (Kog'Maw, Draven, Cho'Gath, Jax, Ahri, Viego, Singed, Zilean + 5v5 Champ Select
    /// picks), splashes, core items, keystones, rune trees, summoner spells, and stat shards.
    pub fn prefetch_demo_blocking(&self, dd_ver: &str) {
        self.prefetch_bundle_blocking(&AssetBundle::demo(dd_ver));
    }
}

/// A declarative list of Riot assets to prefetch in batch (either non-blockingly in live mode or
/// blockingly for headless `--scene` renders).
#[derive(Clone, Debug, Default)]
pub struct AssetBundle {
    pub dd_ver: String,
    pub portraits: Vec<String>,
    pub splashes: Vec<String>,
    pub centered_splashes: Vec<String>,
    pub items: Vec<i64>,
    pub rune_icons: Vec<String>,
    pub spell_keys: Vec<String>,
    pub stat_shards: Vec<i64>,
}

impl AssetBundle {
    pub fn new(dd_ver: impl Into<String>) -> Self {
        let ver = dd_ver.into();
        Self {
            dd_ver: effective_dd_ver(&ver).to_string(),
            ..Self::default()
        }
    }

    pub fn with_portrait(mut self, champ_key: impl Into<String>) -> Self {
        self.portraits.push(champ_key.into());
        self
    }

    pub fn with_splash(mut self, champ_key: impl Into<String>) -> Self {
        self.splashes.push(champ_key.into());
        self
    }

    pub fn with_centered_splash(mut self, champ_key: impl Into<String>) -> Self {
        self.centered_splashes.push(champ_key.into());
        self
    }

    pub fn with_item(mut self, item_id: i64) -> Self {
        self.items.push(item_id);
        self
    }

    pub fn with_rune_icon(mut self, icon_path: impl Into<String>) -> Self {
        self.rune_icons.push(icon_path.into());
        self
    }

    pub fn with_spell(mut self, spell_key: impl Into<String>) -> Self {
        self.spell_keys.push(spell_key.into());
        self
    }

    pub fn with_stat_shard(mut self, shard_id: i64) -> Self {
        self.stat_shards.push(shard_id);
        self
    }

    /// Rich demo bundle covering all 4 headless scenes (`demo`, `roulette`, `tierlist`, `lcu`):
    /// Kog'Maw, Draven, Cho'Gath, Jax, Ahri, Viego, Singed, Zilean + 5v5 draft champions, their
    /// splashes, core items, keystones, rune trees, summoner spells, and stat shards.
    pub fn demo(dd_ver: impl Into<String>) -> Self {
        let ver = dd_ver.into();
        let dd_ver = effective_dd_ver(&ver).to_string();

        let demo_champs = [
            "KogMaw",
            "Draven",
            "Chogath",
            "Jax",
            "Ahri",
            "Viego",
            "Singed",
            "Zilean",
            // Additional champs for Tier List, Champion Picker & 5v5 Live Champ Select
            "Jinx",
            "Thresh",
            "LeeSin",
            "Kaisa",
            "Lux",
            "Nautilus",
            "Orianna",
            "Aatrox",
            "Nami",
            "Ezreal",
        ];

        let splash_champs = [
            "KogMaw", "Draven", "Chogath", "Jax", "Ahri", "Viego", "Singed", "Zilean",
        ];

        // Core Summoner's Rift starters, boots, and legendary items across demo builds
        let items = [
            1055, // Doran's Blade
            1056, // Doran's Ring
            1054, // Doran's Shield
            2003, // Health Potion
            3153, // Blade of The Ruined King
            3124, // Guinsoo's Rageblade
            3085, // Runaan's Hurricane
            3302, // Terminus
            3072, // Bloodthirster
            3031, // Infinity Edge
            3078, // Trinity Force
            6610, // Sundered Sky
            3084, // Heartsteel
            6657, // Rod of Ages
            3118, // Malignance
            6672, // Kraken Slayer
            6653, // Liandry's Torment
            3116, // Rylai's Crystal Scepter
            2065, // Shurelya's Battlesong
            3006, // Berserker's Greaves
            3047, // Plated Steelcaps
            3020, // Sorcerer's Shoes
        ];

        // Verified Riot Data Dragon rune tree & keystone paths
        let rune_icons = [
            // Trees
            "perk-images/Styles/7201_Precision.png",
            "perk-images/Styles/7200_Domination.png",
            "perk-images/Styles/7202_Sorcery.png",
            "perk-images/Styles/7204_Resolve.png",
            "perk-images/Styles/7203_Whimsy.png",
            // Keystones
            "perk-images/Styles/Precision/LethalTempo/LethalTempoTemp.png",
            "perk-images/Styles/Precision/PressTheAttack/PressTheAttack.png",
            "perk-images/Styles/Precision/Conqueror/Conqueror.png",
            "perk-images/Styles/Precision/FleetFootwork/FleetFootwork.png",
            "perk-images/Styles/Domination/Electrocute/Electrocute.png",
            "perk-images/Styles/Domination/DarkHarvest/DarkHarvest.png",
            "perk-images/Styles/Domination/HailOfBlades/HailOfBlades.png",
            "perk-images/Styles/Resolve/GraspOfTheUndying/GraspOfTheUndying.png",
            "perk-images/Styles/Resolve/VeteranAftershock/VeteranAftershock.png",
            "perk-images/Styles/Resolve/Guardian/Guardian.png",
            "perk-images/Styles/Sorcery/SummonAery/SummonAery.png",
            "perk-images/Styles/Sorcery/ArcaneComet/ArcaneComet.png",
            "perk-images/Styles/Sorcery/PhaseRush/StormraidersSurgeRuneIcon2.png",
            "perk-images/Styles/Inspiration/FirstStrike/FirstStrike.png",
            "perk-images/Styles/Inspiration/GlacialAugment/GlacialAugment.png",
            // Common minor runes for builds view
            "perk-images/Styles/Precision/PresenceOfMind/PresenceOfMind.png",
            "perk-images/Styles/Precision/LegendAlacrity/LegendAlacrity.png",
            "perk-images/Styles/Precision/CoupDeGrace/CoupDeGrace.png",
            "perk-images/Styles/Resolve/Conditioning/Conditioning.png",
            "perk-images/Styles/Resolve/Overgrowth/Overgrowth.png",
            "perk-images/Styles/Resolve/BonePlating/BonePlating.png",
        ];

        let spell_keys = [
            "SummonerFlash",
            "SummonerBarrier",
            "SummonerHeal",
            "SummonerHaste",
            "SummonerTeleport",
            "SummonerSmite",
            "SummonerDot",
            "SummonerExhaust",
            "SummonerBoost",
        ];

        let stat_shards = [5005, 5008, 5007, 5010, 5011, 5001, 5013];

        Self {
            dd_ver,
            portraits: demo_champs.into_iter().map(String::from).collect(),
            splashes: splash_champs.into_iter().map(String::from).collect(),
            centered_splashes: splash_champs.into_iter().map(String::from).collect(),
            items: items.to_vec(),
            rune_icons: rune_icons.into_iter().map(String::from).collect(),
            spell_keys: spell_keys.into_iter().map(String::from).collect(),
            stat_shards: stat_shards.to_vec(),
        }
    }

    /// Expands this bundle into a deduplicated list of [`AssetKey`]s.
    pub fn keys(&self) -> Vec<AssetKey> {
        let dd_ver = effective_dd_ver(&self.dd_ver).to_string();
        let mut out = Vec::new();
        for p in &self.portraits {
            let key = normalize_champion_key(p);
            if !key.is_empty() {
                out.push(AssetKey::ChampionPortrait {
                    dd_ver: dd_ver.clone(),
                    key,
                });
            }
        }
        for s in &self.splashes {
            let key = normalize_champion_key(s);
            if !key.is_empty() {
                out.push(AssetKey::ChampionSplash { key, skin: 0 });
            }
        }
        for s in &self.centered_splashes {
            let key = normalize_champion_key(s);
            if !key.is_empty() {
                out.push(AssetKey::ChampionCenteredSplash { key, skin: 0 });
            }
        }
        for &item_id in &self.items {
            if item_id > 0 {
                out.push(AssetKey::ItemIcon {
                    dd_ver: dd_ver.clone(),
                    item_id,
                });
            }
        }
        for path in &self.rune_icons {
            let clean = path.trim().trim_start_matches('/');
            if !clean.is_empty() {
                out.push(AssetKey::RuneIcon {
                    icon_path: clean.to_string(),
                });
            }
        }
        for spell in &self.spell_keys {
            let clean = spell.trim().trim_end_matches(".png");
            if !clean.is_empty() {
                out.push(AssetKey::SummonerSpellIcon {
                    dd_ver: dd_ver.clone(),
                    key: clean.to_string(),
                });
            }
        }
        for &shard_id in &self.stat_shards {
            if stat_shard_icon_path(shard_id).is_some() {
                out.push(AssetKey::StatShardIcon { shard_id });
            }
        }
        out
    }
}

// ============================================================================
// Rune Element Helpers (Images & Placeholders)
// ============================================================================

/// Extracts `&Pixels` only when the image has finished decoding without error.
///
/// Use this to swap cleanly from a skeleton/initials placeholder to the decoded texture without
/// flashing blank frames.
pub fn ready_pixels(img: &Option<Image>) -> Option<&Pixels> {
    let image = img.as_ref()?;
    if image.is_ready() && image.error().is_none() {
        Some(image.pixels())
    } else {
        None
    }
}

/// Builds a rounded image box (`width × height`) with graceful fallback initials while the Riot
/// asset streams in off-thread.
pub fn image_el(
    img: &Option<Image>,
    width: f32,
    height: f32,
    radius: f32,
    fit: SurfaceFit,
    fallback_bg: Color,
    fallback_label: &str,
    fallback_fg: Color,
) -> El {
    let base = el()
        .size(width, height)
        .radius(radius)
        .fill(fallback_bg)
        .center();
    if let Some(px) = ready_pixels(img) {
        base.pixels_fit(px, fit)
    } else if !fallback_label.is_empty() {
        let font_sz = (width.min(height) * 0.34).clamp(10.0, 20.0);
        base.child(
            text(fallback_label)
                .font(TextStyle {
                    size: font_sz,
                    ..type_::LABEL
                })
                .color(fallback_fg),
        )
    } else {
        base
    }
}

/// Builds a full-bleed splash art background layer (`w_full().h_full()`) using `SurfaceFit::Fill`
/// anchored slightly toward the top-center so champion faces stay framed cleanly.
pub fn splash_el(img: &Option<Image>, radius: f32, fallback_bg: Color) -> El {
    let base = el().w_full().h_full().radius(radius).fill(fallback_bg);
    if let Some(px) = ready_pixels(img) {
        base.pixels_fit(px, SurfaceFit::Fill)
            .surface_anchor(Align::Center, Align::Start)
    } else {
        base
    }
}

// ============================================================================
// Native Inline SVG Vector Icons (Rendered by Rune's GPU SVG Engine)
// ============================================================================

/// Returns the static [`rune::Icon`] for a League [`Role`].
pub fn role_icon(role: Role) -> &'static Icon {
    match role {
        Role::All => &icons::ROLE_ALL,
        Role::Top => &icons::ROLE_TOP,
        Role::Jungle => &icons::ROLE_JUNGLE,
        Role::Mid => &icons::ROLE_MID,
        Role::Bot => &icons::ROLE_BOT,
        Role::Support => &icons::ROLE_SUPPORT,
    }
}

/// Renders a crisp League [`Role`] SVG icon at `size` points tinted with `color`.
pub fn role_icon_el(role: Role, size: f32, color: Color) -> El {
    icon(role_icon(role), size).color(color)
}

/// Renders any static [`rune::Icon`] from [`icons`] at `size` points tinted with `color`.
pub fn ui_icon_el(ic: &'static Icon, size: f32, color: Color) -> El {
    icon(ic, size).color(color)
}

/// Crisp inline SVG icons (`24×24` viewBox) rendered natively by Rune's GPU SVG engine.
///
/// Usage: `rune::icon(&assets::icons::ROLE_MID, 16.0).color(gold)` or
/// `assets::ui_icon_el(&assets::icons::SHUFFLE, 16.0, text_color)`.
pub mod icons {
    use rune::Icon;

    // ------------------------------------------------------------------------
    // League of Legends Role / Lane Icons (authentic Rift geometry)
    // ------------------------------------------------------------------------

    /// Top Lane: bold upper-left L-bracket with subtle lower-right map anchor.
    pub static ROLE_TOP: Icon = Icon {
        name: "lol-role-top",
        view: 24.0,
        body: r#"<path d="M3 3H19L15.5 6.5H6.5V15.5L3 19V3Z" fill="currentColor"/><path d="M21 21H9L12.2 17.8H17.8V12.2L21 9V21Z" fill="currentColor" fill-opacity="0.28"/><rect x="10" y="10" width="4" height="4" fill="currentColor" fill-opacity="0.28"/>"#,
    };

    /// Jungle: iconic three-blade Rift brush silhouette.
    pub static ROLE_JUNGLE: Icon = Icon {
        name: "lol-role-jungle",
        view: 24.0,
        body: r#"<path d="M12 2.5C14.1 6.4 14.5 11.2 12 16.2C9.5 11.2 9.9 6.4 12 2.5Z" fill="currentColor"/><path d="M4.2 6.8C7.7 8.8 10.2 12.6 10.8 18.2C7.4 15.8 5.1 11.8 4.2 6.8Z" fill="currentColor"/><path d="M19.8 6.8C18.9 11.8 16.6 15.8 13.2 18.2C13.8 12.6 16.3 8.8 19.8 6.8Z" fill="currentColor"/><path d="M8.5 19.5H15.5L13.5 21.5H10.5L8.5 19.5Z" fill="currentColor"/>"#,
    };

    /// Mid Lane: bold diagonal river/midlane slash with subtle corner lanes.
    pub static ROLE_MID: Icon = Icon {
        name: "lol-role-mid",
        view: 24.0,
        body: r#"<path d="M17.5 3H21V6.5L6.5 21H3V17.5L17.5 3Z" fill="currentColor"/><path d="M3 3H12.5L9.5 6H6V9.5L3 12.5V3Z" fill="currentColor" fill-opacity="0.28"/><path d="M21 21H11.5L14.5 18H18V14.5L21 11.5V21Z" fill="currentColor" fill-opacity="0.28"/>"#,
    };

    /// Bot Lane (ADC): bold bottom-right L-bracket with subtle upper-left map anchor.
    pub static ROLE_BOT: Icon = Icon {
        name: "lol-role-bot",
        view: 24.0,
        body: r#"<path d="M21 21H5L8.5 17.5H17.5V8.5L21 5V21Z" fill="currentColor"/><path d="M3 3H15L11.8 6.2H6.2V11.8L3 15V3Z" fill="currentColor" fill-opacity="0.28"/><rect x="10" y="10" width="4" height="4" fill="currentColor" fill-opacity="0.28"/>"#,
    };

    /// Support: iconic Rift winged ward / chalice crest.
    pub static ROLE_SUPPORT: Icon = Icon {
        name: "lol-role-support",
        view: 24.0,
        body: r#"<path d="M12 4.5L14.8 9.2L12 19.5L9.2 9.2L12 4.5Z" fill="currentColor"/><path d="M2.5 8.5H9.2L7.6 12.5L4.5 12L2.5 8.5Z" fill="currentColor"/><path d="M21.5 8.5H14.8L16.4 12.5L19.5 12L21.5 8.5Z" fill="currentColor"/><circle cx="12" cy="3.2" r="1.4" fill="currentColor"/>"#,
    };

    /// All Roles (Fill): balanced four-quadrant Rift diamond compass.
    pub static ROLE_ALL: Icon = Icon {
        name: "lol-role-all",
        view: 24.0,
        body: r#"<path d="M12 2.5L15.2 8.8L21.5 12L15.2 15.2L12 21.5L8.8 15.2L2.5 12L8.8 8.8L12 2.5Z" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linejoin="round"/><circle cx="12" cy="12" r="2.2" fill="currentColor"/>"#,
    };

    // ------------------------------------------------------------------------
    // Core UI Glyphs (crisp 24x24 Linear-grade stroke vectors)
    // ------------------------------------------------------------------------

    pub static SEARCH: Icon = Icon {
        name: "ui-search",
        view: 24.0,
        body: r#"<circle cx="11" cy="11" r="6.75" fill="none" stroke="currentColor" stroke-width="2"/><path d="M16.1 16.1L20.5 20.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
    };

    pub static SHUFFLE: Icon = Icon {
        name: "ui-shuffle",
        view: 24.0,
        body: r#"<path d="M16 3H21V8" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><path d="M4 20L21 3" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><path d="M21 16V21H16" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><path d="M15 15L21 21" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><path d="M4 4L9 9" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
    };

    pub static DICE: Icon = Icon {
        name: "ui-dice",
        view: 24.0,
        body: r#"<rect x="3.5" y="3.5" width="17" height="17" rx="3.2" fill="none" stroke="currentColor" stroke-width="1.9"/><circle cx="8.5" cy="8.5" r="1.35" fill="currentColor"/><circle cx="15.5" cy="8.5" r="1.35" fill="currentColor"/><circle cx="12" cy="12" r="1.35" fill="currentColor"/><circle cx="8.5" cy="15.5" r="1.35" fill="currentColor"/><circle cx="15.5" cy="15.5" r="1.35" fill="currentColor"/>"#,
    };

    pub static TROPHY: Icon = Icon {
        name: "ui-trophy",
        view: 24.0,
        body: r#"<path d="M7 4H17V10C17 12.8 14.8 15 12 15C9.2 15 7 12.8 7 10V4Z" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linejoin="round"/><path d="M7 6H4.2V8.2C4.2 10.1 5.4 11.5 7 11.8" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><path d="M17 6H19.8V8.2C19.8 10.1 18.6 11.5 17 11.8" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><path d="M12 15V19.5M8.2 19.5H15.8" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
    };

    pub static SHIELD: Icon = Icon {
        name: "ui-shield",
        view: 24.0,
        body: r#"<path d="M12 3L19.5 5.8V11.5C19.5 16.1 16.3 19.8 12 21.2C7.7 19.8 4.5 16.1 4.5 11.5V5.8L12 3Z" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linejoin="round"/>"#,
    };

    pub static SWORDS: Icon = Icon {
        name: "ui-swords",
        view: 24.0,
        body: r#"<path d="M14.5 17.5L3 6V3H6L17.5 14.5" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><path d="M13 19L19 13M16 16L20 20M19 21L21 19" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><path d="M14.5 6.5L18 3H21V6L17.5 9.5M5 14L9 18M7 17L4 20M3 19L5 21" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static BOLT: Icon = Icon {
        name: "ui-bolt",
        view: 24.0,
        body: r#"<path d="M13.2 2.5L4.8 13.2H11.6L10.8 21.5L19.2 10.8H12.4L13.2 2.5Z" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static REFRESH: Icon = Icon {
        name: "ui-refresh",
        view: 24.0,
        body: r#"<path d="M20 5V10H15" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><path d="M19.4 10A7.8 7.8 0 1 0 18.8 16.2" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
    };

    pub static STAR: Icon = Icon {
        name: "ui-star",
        view: 24.0,
        body: r#"<path d="M12 3.2L14.7 8.7L20.8 9.6L16.4 13.9L17.4 20L12 17.1L6.6 20L7.6 13.9L3.2 9.6L9.3 8.7L12 3.2Z" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linejoin="round"/>"#,
    };

    pub static EXTERNAL_LINK: Icon = Icon {
        name: "ui-external-link",
        view: 24.0,
        body: r#"<path d="M14.5 4.5H19.5V9.5" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><path d="M10.5 13.5L19.5 4.5" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><path d="M18.5 13.5V18.2C18.5 19 17.9 19.5 17.1 19.5H5.8C5 19.5 4.5 19 4.5 18.2V6.9C4.5 6.1 5 5.5 5.8 5.5H10.5" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
    };

    pub static CLOSE: Icon = Icon {
        name: "ui-close",
        view: 24.0,
        body: r#"<path d="M6 6L18 18M18 6L6 18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
    };

    pub static CHEVRON_DOWN: Icon = Icon {
        name: "ui-chevron-down",
        view: 24.0,
        body: r#"<path d="M6.5 9.2L12 14.8L17.5 9.2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static CHEVRON_RIGHT: Icon = Icon {
        name: "ui-chevron-right",
        view: 24.0,
        body: r#"<path d="M9.2 6.5L14.8 12L9.2 17.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static FILTER: Icon = Icon {
        name: "ui-filter",
        view: 24.0,
        body: r#"<path d="M3.5 5.5H20.5L14 13.2V19L10 20.5V13.2L3.5 5.5Z" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linejoin="round"/>"#,
    };

    pub static SPARKLES: Icon = Icon {
        name: "ui-sparkles",
        view: 24.0,
        body: r#"<path d="M12 3L13.8 8.2L19 10L13.8 11.8L12 17L10.2 11.8L5 10L10.2 8.2L12 3Z" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linejoin="round"/><path d="M18.5 15L19.3 17.2L21.5 18L19.3 18.8L18.5 21L17.7 18.8L15.5 18L17.7 17.2L18.5 15Z" fill="currentColor"/>"#,
    };

    pub static CHECK: Icon = Icon {
        name: "ui-check",
        view: 24.0,
        body: r#"<path d="M5 12.5L9.8 17.2L19 7.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static USERS: Icon = Icon {
        name: "ui-users",
        view: 24.0,
        body: r#"<circle cx="9.2" cy="8.2" r="3.2" fill="none" stroke="currentColor" stroke-width="1.9"/><path d="M3.5 19.2C3.5 15.9 6.1 13.8 9.2 13.8C12.3 13.8 14.9 15.9 14.9 19.2" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><circle cx="16.8" cy="9.2" r="2.4" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M16.2 14.2C18.5 14.4 20.5 16.1 20.5 18.8" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
    };

    pub static GRID: Icon = Icon {
        name: "ui-grid",
        view: 24.0,
        body: r#"<rect x="4" y="4" width="6.5" height="6.5" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.9"/><rect x="13.5" y="4" width="6.5" height="6.5" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.9"/><rect x="4" y="13.5" width="6.5" height="6.5" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.9"/><rect x="13.5" y="13.5" width="6.5" height="6.5" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.9"/>"#,
    };

    pub static FLAME: Icon = Icon {
        name: "ui-flame",
        view: 24.0,
        body: r#"<path d="M12.2 2.8C15.8 6.2 18.5 9.2 18.5 13.5C18.5 17.3 15.6 20.5 12 20.5C8.4 20.5 5.5 17.3 5.5 13.5C5.5 11.4 6.4 9.5 7.7 8C7.8 9.7 8.9 10.8 10 10.8C9.8 7.8 10.8 5 12.2 2.8Z" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linejoin="round"/>"#,
    };

    /// Complete catalog of every static icon in this module (used for automated SVG validation).
    pub const ALL_ICONS: &[&Icon] = &[
        &ROLE_TOP,
        &ROLE_JUNGLE,
        &ROLE_MID,
        &ROLE_BOT,
        &ROLE_SUPPORT,
        &ROLE_ALL,
        &SEARCH,
        &SHUFFLE,
        &DICE,
        &TROPHY,
        &SHIELD,
        &SWORDS,
        &BOLT,
        &REFRESH,
        &STAR,
        &EXTERNAL_LINK,
        &CLOSE,
        &CHEVRON_DOWN,
        &CHEVRON_RIGHT,
        &FILTER,
        &SPARKLES,
        &CHECK,
        &USERS,
        &GRID,
        &FLAME,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{SvgRasterOptions, admit_icon_svg, svg_rgba_with_options};

    #[test]
    fn champion_key_normalization_handles_riot_quirks() {
        assert_eq!(normalize_champion_key("Kog'Maw"), "KogMaw");
        assert_eq!(normalize_champion_key("Cho'Gath"), "Chogath");
        assert_eq!(normalize_champion_key("Chogath"), "Chogath");
        assert_eq!(normalize_champion_key("Kha'Zix"), "Khazix");
        assert_eq!(normalize_champion_key("Vel'Koz"), "Velkoz");
        assert_eq!(normalize_champion_key("Kai'Sa"), "Kaisa");
        assert_eq!(normalize_champion_key("Bel'Veth"), "Belveth");
        assert_eq!(normalize_champion_key("Rek'Sai"), "RekSai");
        assert_eq!(normalize_champion_key("K'Sante"), "KSante");
        assert_eq!(normalize_champion_key("LeBlanc"), "Leblanc");
        assert_eq!(normalize_champion_key("Wukong"), "MonkeyKing");
        assert_eq!(normalize_champion_key("Lee Sin"), "LeeSin");
        assert_eq!(normalize_champion_key("Dr. Mundo"), "DrMundo");
        assert_eq!(normalize_champion_key("Aurelion Sol"), "AurelionSol");
        assert_eq!(normalize_champion_key("Nunu & Willump"), "Nunu");
        assert_eq!(normalize_champion_key("Draven"), "Draven");
        assert_eq!(normalize_champion_key("Jax"), "Jax");
    }

    #[test]
    fn ddragon_urls_match_riot_cdn_schema() {
        assert_eq!(
            champion_portrait_url("16.24.1", "Kog'Maw"),
            "https://ddragon.leagueoflegends.com/cdn/16.24.1/img/champion/KogMaw.png"
        );
        assert_eq!(
            champion_portrait_url("", "Cho'Gath"),
            format!(
                "https://ddragon.leagueoflegends.com/cdn/{DEFAULT_DDRAGON_VERSION}/img/champion/Chogath.png"
            )
        );
        assert_eq!(
            champion_splash_url("Cho'Gath", 0),
            "https://ddragon.leagueoflegends.com/cdn/img/champion/splash/Chogath_0.jpg"
        );
        assert_eq!(
            champion_centered_splash_url("KogMaw", 0),
            "https://ddragon.leagueoflegends.com/cdn/img/champion/centered/KogMaw_0.jpg"
        );
        assert_eq!(
            item_icon_url("16.24.1", 3153),
            "https://ddragon.leagueoflegends.com/cdn/16.24.1/img/item/3153.png"
        );
        assert_eq!(
            rune_icon_url("/perk-images/Styles/Precision/LethalTempo/LethalTempoTemp.png"),
            "https://ddragon.leagueoflegends.com/cdn/img/perk-images/Styles/Precision/LethalTempo/LethalTempoTemp.png"
        );
        assert_eq!(
            summoner_spell_url("16.24.1", "SummonerFlash"),
            "https://ddragon.leagueoflegends.com/cdn/16.24.1/img/spell/SummonerFlash.png"
        );
        assert_eq!(
            stat_shard_icon_url(5008).as_deref(),
            Some("https://ddragon.leagueoflegends.com/cdn/img/perk-images/StatMods/StatModsAdaptiveForceIcon.png")
        );
    }

    #[test]
    fn cache_paths_stay_confined_and_sanitized() {
        let root = Path::new("/tmp/coachless-cache");
        let portrait = AssetKey::ChampionPortrait {
            dd_ver: "16.24.1".into(),
            key: "KogMaw".into(),
        };
        assert_eq!(
            portrait.cache_path(root),
            root.join("v").join("16.24.1").join("champion").join("KogMaw.png")
        );

        let evil_rune = AssetKey::RuneIcon {
            icon_path: "../../etc/passwd?foo=bar".into(),
        };
        let rel = evil_rune.relative_cache_path();
        assert!(!rel.components().any(|c| c.as_os_str() == ".."));
        assert!(rel.starts_with("img"));
    }

    #[test]
    fn magic_byte_validator_filters_non_images() {
        assert!(is_valid_image_bytes(&[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00
        ]));
        assert!(is_valid_image_bytes(&[
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F'
        ]));
        assert!(is_valid_image_bytes(b"RIFF\x00\x00\x00\x00WEBP"));
        assert!(!is_valid_image_bytes(b"<html><body>404 Not Found</body></html>"));
        assert!(!is_valid_image_bytes(b"tiny"));
    }

    #[test]
    fn image_ids_are_deterministic_and_distinct() {
        let a = AssetKey::ChampionPortrait {
            dd_ver: "16.24.1".into(),
            key: "KogMaw".into(),
        };
        let b = AssetKey::ChampionPortrait {
            dd_ver: "16.24.1".into(),
            key: "Draven".into(),
        };
        let c = AssetKey::ChampionSplash {
            key: "KogMaw".into(),
            skin: 0,
        };
        assert_eq!(a.image_id(), a.image_id());
        assert_ne!(a.image_id(), b.image_id());
        assert_ne!(a.image_id(), c.image_id());
    }

    #[test]
    fn all_inline_svg_icons_admit_and_rasterize_cleanly_in_rune() {
        for ic in icons::ALL_ICONS {
            assert_eq!(
                ic.view_box(),
                Some([0.0, 0.0, 24.0, 24.0]),
                "icon {} viewBox mismatch",
                ic.name
            );
            let wrapped = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{}</svg>"#,
                ic.body
            );
            admit_icon_svg(&wrapped).unwrap_or_else(|e| {
                panic!("icon {} rejected by Rune SVG sanitizer: {e:?}", ic.name)
            });
            let (w, h, rgba) =
                svg_rgba_with_options(wrapped.as_bytes(), &SvgRasterOptions::new(48))
                    .unwrap_or_else(|e| panic!("icon {} failed to rasterize: {e}", ic.name));
            assert_eq!((w, h), (48, 48), "icon {} unexpected dimensions", ic.name);
            assert!(
                rgba.chunks_exact(4).any(|px| px[3] > 0),
                "icon {} rasterized completely transparent",
                ic.name
            );
        }
    }

    #[test]
    fn asset_store_loads_cached_png_off_disk_without_network() {
        // Valid 1x1 solid RGBA PNG generated via Rune's encoder.
        let png = rune::encode_png_rgba8(1, 1, &[212, 175, 106, 255]).expect("encode 1x1 png");
        let tmp_dir = std::env::temp_dir().join(format!(
            "coachless-rune-asset-test-{}",
            std::process::id()
        ));
        let key = AssetKey::ItemIcon {
            dd_ver: "16.24.1".into(),
            item_id: 3153,
        };
        let disk_path = key.cache_path(&tmp_dir);
        write_cache_file_atomic(&disk_path, &png).expect("write cached png");

        let store = AssetStore::with_cache_dir(Arc::new(|| {}), tmp_dir.clone());
        let img = store
            .item_icon("16.24.1", 3153)
            .expect("store returned handle");
        assert_eq!(img.wait(), Ok([1, 1]));
        assert!(img.is_ready());
        assert!(ready_pixels(&Some(img.clone())).is_some());
        assert!(store.all_ready());
        assert_eq!(store.loaded_count(), 1);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn demo_bundle_contains_required_champions_and_assets() {
        let bundle = AssetBundle::demo("16.24.1");
        let keys = bundle.keys();
        for required in [
            "KogMaw", "Draven", "Chogath", "Jax", "Ahri", "Viego", "Singed", "Zilean",
        ] {
            assert!(
                bundle.portraits.iter().any(|p| p == required),
                "missing demo portrait {required}"
            );
            assert!(
                bundle.centered_splashes.iter().any(|s| s == required),
                "missing demo centered splash {required}"
            );
        }
        assert!(keys.len() >= 60);
    }
}
