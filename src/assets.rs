//! Riot Data Dragon / CommunityDragon image caching and native Rune GPU SVG icon system.
//!
//! # Architecture & Rune Invariants
//! - **Zero UI-thread I/O**: Every getter on [`AssetStore`] is O(1) in-memory and never touches the filesystem or network on the calling thread. Cache
//!   misses dispatch onto Rune's dedicated background fetch pool (`ImageCache::fetch_keyed`),
//!   which checks `%LOCALAPPDATA%\coachless-rune\cache` (or temp dir fallback), downloads on a
//!   disk miss via a pooled `reqwest::blocking::Client`, atomically writes to disk, and hands the
//!   encoded bytes to Rune's decoder workers before invoking the app's `Waker`.
//! - **Strong handle retention**: [`AssetStore`] retains strong [`rune::Image`] handles so
//!   switching tabs or scrolling never evicts decoded textures unnecessarily.
//! - **Headless deterministic renders**: [`AssetStore::all_ready`] plugs directly into
//!   `App::settle_ready`, so a snapshot waits for every image the view asked for.
//! - **Champion tint**: the worker that loads a splash also finds its dominant hue
//!   ([`AssetStore::tint`]), which colours the interface around that champion.
//! - **Crisp native vector icons**: [`icons`] exposes static [`rune::Icon`] definitions rendered
//!   directly by Rune's GPU SVG engine via [`rune::icon`] at any DPI.

use reqwest::blocking::Client;
use rune::{Color, El, Icon, Image, ImageCache, ImageError, ImageId, ImageLimits, Pixels, Waker, icon};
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

/// Coachless's own images: player pictures and the minimap.
pub const COACHLESS_CDN: &str = "https://cdn.coachless.gg/";
/// Coachless's static Worlds files, team logos among them.
pub const WORLDS_DATA: &str = "https://coachless.gg/worlds-data/";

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

/// Riot Data Dragon URL for loading-screen art (`308x560` JPEG).
pub fn champion_loading_url(champ_key: &str) -> String {
    let key = normalize_champion_key(champ_key);
    format!("{DDRAGON_CDN}/img/champion/loading/{key}_0.jpg")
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

/// Canonical identifier for every remotely cached Riot image asset.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AssetKey {
    ChampionPortrait { dd_ver: String, key: String },
    ChampionCenteredSplash { key: String, skin: u32 },
    ChampionLoading { key: String },
    ItemIcon { dd_ver: String, item_id: i64 },
    RuneIcon { icon_path: String },
    SummonerSpellIcon { dd_ver: String, key: String },
    /// An address Coachless sent. Only its own image hosts are ever contacted.
    Coachless { url: String },
}

impl AssetKey {
    /// Primary and fallback remote URLs for this asset.
    pub fn urls(&self) -> Vec<String> {
        match self {
            AssetKey::ChampionPortrait { dd_ver, key } => {
                vec![champion_portrait_url(dd_ver, key)]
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
            AssetKey::ChampionLoading { key } => {
                vec![champion_loading_url(key), champion_centered_splash_url(key, 0)]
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
            AssetKey::Coachless { url } => {
                let own = [COACHLESS_CDN, WORLDS_DATA].iter().any(|host| url.starts_with(host));
                if own { vec![url.clone()] } else { Vec::new() }
            }
        }
    }

    /// Relative path inside the disk cache root, sanitized against directory traversal.
    pub fn relative_cache_path(&self) -> PathBuf {
        match self {
            AssetKey::ChampionPortrait { dd_ver, key } => PathBuf::from("v")
                .join(sanitize_segment(effective_dd_ver(dd_ver)))
                .join("champion")
                .join(format!("{}.png", sanitize_segment(key))),
            AssetKey::ChampionCenteredSplash { key, skin } => PathBuf::from("centered")
                .join(format!("{}_{skin}.jpg", sanitize_segment(key))),
            AssetKey::ChampionLoading { key } => {
                PathBuf::from("loading").join(format!("{}_0.jpg", sanitize_segment(key)))
            }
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
            // The hash keeps files with the same name in different folders apart.
            AssetKey::Coachless { url } => {
                let hash: String = self.image_id()[..8].iter().map(|b| format!("{b:02x}")).collect();
                let file: String = sanitize_segment(url.rsplit('/').next().unwrap_or_default())
                    .chars()
                    .take(64)
                    .collect();
                PathBuf::from("coachless").join(format!("{hash}-{file}"))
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
            AssetKey::ChampionCenteredSplash { key, skin } => format!("centered:{key}:{skin}"),
            AssetKey::ChampionLoading { key } => format!("loading:{key}"),
            AssetKey::ItemIcon { dd_ver, item_id } => {
                format!("item:{}:{item_id}", effective_dd_ver(dd_ver))
            }
            AssetKey::RuneIcon { icon_path } => format!("rune:{icon_path}"),
            AssetKey::SummonerSpellIcon { dd_ver, key } => {
                format!("spell:{}:{key}", effective_dd_ver(dd_ver))
            }
            AssetKey::Coachless { url } => format!("coachless:{url}"),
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

/// Finds the hue that dominates an image's colourful areas and returns it at a lightness that
/// reads well on a dark background. `None` for a colourless image. Runs on a worker thread.
fn dominant_tint(encoded: &[u8]) -> Option<Color> {
    const BINS: usize = 24;
    let (_, _, rgba) = rune::raster_rgba_contain(encoded, 64, 64, ImageLimits::default()).ok()?;
    let mut bins = [[0.0_f32; 3]; BINS];
    for px in rgba.chunks_exact(4) {
        let [l, a, b, _] = Color::srgb_u8(px[0], px[1], px[2]).to_oklab();
        let chroma = a.hypot(b);
        if chroma < 0.03 || l < 0.18 {
            continue;
        }
        let turn = b.atan2(a) / std::f32::consts::TAU + 0.5;
        let bin = ((turn * BINS as f32) as usize).min(BINS - 1);
        let weight = chroma * l;
        bins[bin][0] += weight;
        bins[bin][1] += a * weight;
        bins[bin][2] += b * weight;
    }
    let [weight, a, b] = bins.into_iter().max_by(|x, y| x[0].total_cmp(&y[0]))?;
    if weight <= 0.0 {
        return None;
    }
    let scale = 0.115 / (a / weight).hypot(b / weight);
    Some(Color::from_oklab_mapped([0.8, a / weight * scale, b / weight * scale, 1.0]))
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

type Tints = Arc<Mutex<HashMap<String, Color>>>;

struct AssetStoreInner {
    cache_dir: PathBuf,
    state: Mutex<StoreState>,
    tints: Tints,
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
                tints: Tints::default(),
            }),
        }
    }

    /// Creates an [`AssetStore`] using a custom disk cache directory.
    #[cfg(test)]
    pub fn with_cache_dir(waker: Waker, cache_dir: PathBuf) -> Self {
        Self {
            inner: Arc::new(AssetStoreInner {
                cache_dir,
                state: Mutex::new(StoreState {
                    image_cache: Some(ImageCache::new(waker)),
                    handles: HashMap::new(),
                }),
                tints: Tints::default(),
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
        let tint_for = match &key {
            AssetKey::ChampionCenteredSplash { key, .. } => Some(key.clone()),
            _ => None,
        };
        let tints = self.inner.tints.clone();
        let img = cache.fetch_keyed(id, move |max_bytes| {
            let bytes = fetch_or_load_cached(&disk_path, &urls, max_bytes)?;
            if let Some(champion) = tint_for
                && let Some(tint) = dominant_tint(&bytes)
            {
                tints
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(champion, tint);
            }
            Ok(bytes)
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

    /// Champion centered splash art (`centered/{key}_0.jpg`, falling back to `splash/{key}_0.jpg`),
    /// ideal for hero banners and Off-Meta Roulette cards where the champion stays framed cleanly.
    pub fn champion_centered_splash(&self, champ_key: &str) -> Option<Image> {
        let key = normalize_champion_key(champ_key);
        if key.is_empty() {
            return None;
        }
        self.get(AssetKey::ChampionCenteredSplash { key, skin: 0 })
    }

    /// Champion loading-screen art (`308x560`), a tall portrait crop.
    pub fn champion_loading(&self, champ_key: &str) -> Option<Image> {
        let key = normalize_champion_key(champ_key);
        if key.is_empty() {
            return None;
        }
        self.get(AssetKey::ChampionLoading { key })
    }

    /// The champion's own colour, once its splash has loaded.
    pub fn tint(&self, champ_key: &str) -> Option<Color> {
        self.inner
            .tints
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&normalize_champion_key(champ_key))
            .copied()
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

    /// A team logo, player picture or map from Coachless. `None` for any other address.
    pub fn coachless_image(&self, url: &str) -> Option<Image> {
        self.get(AssetKey::Coachless { url: url.to_string() })
    }

    /// Forgets failed downloads so the next frame asks for them again.
    pub fn retry_failed(&self) {
        self.inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .handles
            .retain(|_, img| img.error().is_none());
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

    /// Returns `true` when every requested asset has finished (either ready or errored).
    ///
    /// Pass directly to `App::settle_ready(Duration::from_secs(15), |s| s.assets.all_ready())`.
    pub fn all_ready(&self) -> bool {
        self.pending_count() == 0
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

    pub static SWORDS: Icon = Icon {
        name: "ui-swords",
        view: 24.0,
        body: r#"<path d="M14.5 17.5L3 6V3H6L17.5 14.5" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><path d="M13 19L19 13M16 16L20 20M19 21L21 19" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><path d="M14.5 6.5L18 3H21V6L17.5 9.5M5 14L9 18M7 17L4 20M3 19L5 21" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static REFRESH: Icon = Icon {
        name: "ui-refresh",
        view: 24.0,
        body: r#"<path d="M20 5V10H15" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><path d="M19.4 10A7.8 7.8 0 1 0 18.8 16.2" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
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

    pub static CHECK: Icon = Icon {
        name: "ui-check",
        view: 24.0,
        body: r#"<path d="M5 12.5L9.8 17.2L19 7.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    /// The app icon's two light facets. Drawn under [`MARK_FACET`], which takes the tint.
    pub static MARK: Icon = Icon {
        name: "ui-mark",
        view: 24.0,
        body: r#"<path d="M3.9 6.55L11.1 1.95V12.65L3.9 15.05ZM3.9 16.95L20.1 11.55V16.9L12 22.05Z" fill="currentColor"/>"#,
    };

    pub static MARK_FACET: Icon = Icon {
        name: "ui-mark-facet",
        view: 24.0,
        body: r#"<path d="M12.9 1.95L20.1 6.55V9.65L12.9 12.05Z" fill="currentColor"/>"#,
    };

    pub static KEY: Icon = Icon {
        name: "ui-key",
        view: 24.0,
        body: r#"<circle cx="8" cy="15.5" r="4.2" fill="none" stroke="currentColor" stroke-width="1.9"/><path d="M11.2 12.3L19.5 4M16 7.5L18.8 10.3" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
    };

    pub static DOWNLOAD: Icon = Icon {
        name: "ui-download",
        view: 24.0,
        body: r#"<path d="M12 4V14.5M7.5 10.5L12 15L16.5 10.5M5 19.5H19" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static COLUMNS: Icon = Icon {
        name: "ui-columns",
        view: 24.0,
        body: r#"<rect x="4" y="4.5" width="6.5" height="15" rx="1.8" fill="none" stroke="currentColor" stroke-width="1.9"/><rect x="13.5" y="4.5" width="6.5" height="15" rx="1.8" fill="none" stroke="currentColor" stroke-width="1.9"/>"#,
    };

    pub static ALERT: Icon = Icon {
        name: "ui-alert",
        view: 24.0,
        body: r#"<circle cx="12" cy="12" r="8.6" fill="none" stroke="currentColor" stroke-width="1.9"/><path d="M12 7.8V12.6M12 16V16.1" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"/>"#,
    };

    /// Every icon in this module, for the rasterisation test.
    #[cfg(test)]
    pub const ALL_ICONS: &[&Icon] = &[
        &MARK,
        &MARK_FACET,
        &KEY,
        &DOWNLOAD,
        &COLUMNS,
        &ALERT,
        &ROLE_TOP,
        &ROLE_JUNGLE,
        &ROLE_MID,
        &ROLE_BOT,
        &ROLE_SUPPORT,
        &ROLE_ALL,
        &SEARCH,
        &SHUFFLE,
        &SWORDS,
        &REFRESH,
        &CLOSE,
        &CHEVRON_DOWN,
        &CHECK,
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
    fn coachless_images_come_only_from_coachless_and_stay_in_the_cache() {
        let key = |url: &str| AssetKey::Coachless { url: url.into() };
        assert_eq!(key("https://cdn.coachless.gg/a/b.png").urls(), ["https://cdn.coachless.gg/a/b.png"]);
        assert_eq!(key("https://coachless.gg/worlds-data/logos/t1.png").urls().len(), 1);
        for other in ["", "http://cdn.coachless.gg/a.png", "https://cdn.coachless.gg.evil.com/a.png", "https://coachless.gg/a.png"] {
            assert!(key(other).urls().is_empty(), "{other}");
        }
        let path = |url: &str| key(url).relative_cache_path();
        assert_ne!(path("https://cdn.coachless.gg/a/x.png"), path("https://cdn.coachless.gg/b/x.png"));
        let evil = path("https://cdn.coachless.gg/..\\..\\x.png?y=C:");
        assert_eq!(evil.components().count(), 2);
        assert!(evil.starts_with("coachless"));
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
        let c = AssetKey::ChampionCenteredSplash {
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

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn tint_follows_the_dominant_colour_and_ignores_greys() {
        let solid = |rgb: [u8; 3]| {
            let px: Vec<u8> = std::iter::repeat_n([rgb[0], rgb[1], rgb[2], 255], 64).flatten().collect();
            dominant_tint(&rune::encode_png_rgba8(8, 8, &px).unwrap())
        };
        let [_, a, b, _] = solid([200, 40, 30]).unwrap().to_oklab();
        assert!(a > 0.05 && b > 0.0, "red splash should tint red");
        let [_, a, b, _] = solid([30, 60, 210]).unwrap().to_oklab();
        assert!(b < -0.05 && a.abs() < 0.08, "blue splash should tint blue");
        assert!(solid([128, 128, 128]).is_none());
        assert!(dominant_tint(b"not an image").is_none());
    }
}
