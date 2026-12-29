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
//! - **Crisp native vector icons**: [`icons`] exposes static [`rune::Icon`] definitions rendered
//!   directly by Rune's GPU SVG engine via [`rune::icon`] at any DPI.

use reqwest::blocking::Client;
use rune::{Color, El, Icon, Image, ImageCache, ImageError, ImageId, Pixels, Waker, icon};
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

/// Riot leaves ability icons out of Data Dragon's plain image folders. This finds them by letter.
const CDRAGON_CHAMPIONS: &str = "https://cdn.communitydragon.org/latest/champion";

/// Coachless's own images: player pictures, rank crests and the minimap.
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
/// (or `$XDG_CACHE_HOME/coachless-rune` on Unix) and `~/Library/Application Support` on macOS, falling
/// back to `<temp_dir>/coachless-rune/cache`. The player's saved builds live in the folder above it.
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
    // macOS empties its temporary folder now and then.
    if cfg!(target_os = "macos")
        && let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home).join("Library/Application Support/coachless-rune/cache");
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
    /// The picture a player chose for their account.
    ProfileIcon { dd_ver: String, id: i64 },
    /// A champion's Q, W, E or R.
    AbilityIcon { key: String, letter: char },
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
            AssetKey::ProfileIcon { dd_ver, id } => {
                vec![format!("{DDRAGON_CDN}/{}/img/profileicon/{id}.png", effective_dd_ver(dd_ver))]
            }
            AssetKey::AbilityIcon { key, letter } => {
                vec![format!("{CDRAGON_CHAMPIONS}/{key}/ability-icon/{letter}")]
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
            AssetKey::ProfileIcon { dd_ver, id } => PathBuf::from("v")
                .join(sanitize_segment(effective_dd_ver(dd_ver)))
                .join("profileicon")
                .join(format!("{id}.png")),
            AssetKey::AbilityIcon { key, letter } => {
                PathBuf::from("ability").join(format!("{}_{letter}.png", sanitize_segment(key)))
            }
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
        derive_id(canonical.as_bytes())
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
            AssetKey::ProfileIcon { dd_ver, id } => format!("profile:{}:{id}", effective_dd_ver(dd_ver)),
            AssetKey::AbilityIcon { key, letter } => format!("ability:{key}:{letter}"),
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
pub fn derive_id(bytes: &[u8]) -> ImageId {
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

pub fn write_cache_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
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
    /// Altered copies of ready images, by the original's id. A filter on the element would cost a
    /// layer for every icon in every frame. A copy is drawn like any other image.
    altered: HashMap<(u64, Altered), Image>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Altered {
    /// This much of its colour gone, in percent.
    Grey(u8),
    /// Blurred until only its colours are left.
    Glow,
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
    /// Creates an unbound [`AssetStore`] safe for `State::default()`. Call [`Self::attach_waker`]
    /// inside `AppSpec::setup` before frames request images.
    pub fn unbound() -> Self {
        Self {
            inner: Arc::new(AssetStoreInner {
                cache_dir: default_cache_dir(),
                state: Mutex::new(StoreState {
                    image_cache: None,
                    handles: HashMap::new(),
                    altered: HashMap::new(),
                }),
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
                    altered: HashMap::new(),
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
        let img = cache.fetch_keyed(id, move |max_bytes| fetch_or_load_cached(&disk_path, &urls, max_bytes));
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

    /// The picture a player chose for their account.
    pub fn profile_icon(&self, dd_ver: &str, id: i64) -> Option<Image> {
        self.get(AssetKey::ProfileIcon { dd_ver: effective_dd_ver(dd_ver).to_string(), id })
    }

    /// The icon of one of a champion's abilities, 0 to 3 for Q to R.
    pub fn ability_icon(&self, champ_key: &str, slot: usize) -> Option<Image> {
        let key = normalize_champion_key(champ_key);
        if key.is_empty() {
            return None;
        }
        self.get(AssetKey::AbilityIcon { key, letter: *['q', 'w', 'e', 'r'].get(slot)? })
    }

    /// A team logo, player picture, crest or map from Coachless. `None` for any other address.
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
            .chain(st.altered.values())
            .filter(|img| !img.is_ready() && img.error().is_none())
            .count()
    }

    /// `image` with `percent` of its colour gone, for whatever isn't chosen.
    pub fn greyed(&self, image: &Option<Image>, percent: u8) -> Option<Image> {
        self.altered(image, Altered::Grey(percent), |w, h, mut rgba| {
            grey_out(&mut rgba, f32::from(percent) / 100.0);
            (w, h, rgba)
        })
    }

    /// The colours of `image` as a soft glow. Only the middle [`GLOW_SHARE`] of it is lit, and the
    /// rest is room for the light to fall off.
    pub fn glow(&self, image: &Option<Image>) -> Option<Image> {
        self.altered(image, Altered::Glow, |w, h, rgba| (GLOW_SIDE as u32, GLOW_SIDE as u32, glow(w as usize, h as usize, &rgba)))
    }

    fn altered(
        &self,
        image: &Option<Image>,
        how: Altered,
        alter: impl FnOnce(u32, u32, Vec<u8>) -> (u32, u32, Vec<u8>),
    ) -> Option<Image> {
        let pixels = ready_pixels(image)?;
        let key = (pixels.id(), how);
        let mut st = self.inner.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(done) = st.altered.get(&key) {
            return Some(done.clone());
        }
        let (w, h, rgba) = pixels.to_rgba()?;
        let (w, h, rgba) = alter(w, h, rgba);
        let copy = st.image_cache.as_ref()?.rgba(w, h, rgba);
        st.altered.insert(key, copy.clone());
        Some(copy)
    }

    /// Returns `true` when every requested asset has finished (either ready or errored).
    ///
    /// Pass directly to `App::settle_ready(Duration::from_secs(15), |s| s.assets.all_ready())`.
    pub fn all_ready(&self) -> bool {
        self.pending_count() == 0
    }

}

/// Takes `amount` of the colour out of straight-alpha RGBA, weighing the channels as CSS does.
fn grey_out(rgba: &mut [u8], amount: f32) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let [r, g, b] = [px[0], px[1], px[2]].map(f32::from);
        let grey = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        for (out, colour) in px.iter_mut().zip([r, g, b]) {
            *out = (colour + (grey - colour) * amount).round() as u8;
        }
    }
}

const GLOW_SIDE: usize = 96;
/// How much of a glow's width and height the image itself takes.
pub const GLOW_SHARE: f32 = 2.0 / 3.0;

/// The square in the middle of an image, small, half again as vivid, and blurred.
fn glow(w: usize, h: usize, rgba: &[u8]) -> Vec<u8> {
    const LIT: usize = GLOW_SIDE * 2 / 3;
    const ROOM: usize = (GLOW_SIDE - LIT) / 2;
    /// Three passes of this come close to the site's 80 pixel blur.
    const REACH: usize = 6;
    let side = w.min(h);
    let (left, top) = ((w - side) / 2, (h - side) / 2);
    let step = (side / LIT).max(1);
    let mut light = vec![[0.0_f32; 4]; GLOW_SIDE * GLOW_SIDE];
    for y in 0..LIT {
        for x in 0..LIT {
            // The average of what this point stands for, from a few of its pixels.
            let mut sum = [0.0_f32; 3];
            for (dx, dy) in [(0, 0), (step / 2, 0), (0, step / 2), (step / 2, step / 2)] {
                let at = ((top + y * side / LIT + dy).min(h - 1) * w + (left + x * side / LIT + dx).min(w - 1)) * 4;
                for (total, colour) in sum.iter_mut().zip(&rgba[at..at + 3]) {
                    *total += f32::from(*colour) / 4.0;
                }
            }
            let grey = 0.213 * sum[0] + 0.715 * sum[1] + 0.072 * sum[2];
            let [r, g, b] = sum.map(|colour| (grey + (colour - grey) * 1.5).clamp(0.0, 255.0));
            light[(y + ROOM) * GLOW_SIDE + x + ROOM] = [r, g, b, 255.0];
        }
    }
    for _ in 0..3 {
        // Along the rows and then along the columns, by turning the square each time.
        for _ in 0..2 {
            let mut turned = vec![[0.0_f32; 4]; light.len()];
            for y in 0..GLOW_SIDE {
                for x in 0..GLOW_SIDE {
                    let near = x.saturating_sub(REACH)..(x + REACH + 1).min(GLOW_SIDE);
                    let mut sum = [0.0_f32; 4];
                    for px in &light[y * GLOW_SIDE + near.start..y * GLOW_SIDE + near.end] {
                        for (total, colour) in sum.iter_mut().zip(px) {
                            *total += colour;
                        }
                    }
                    turned[x * GLOW_SIDE + y] = sum.map(|total| total / (2 * REACH + 1) as f32);
                }
            }
            light = turned;
        }
    }
    // The blur worked on light as it falls, with nothing outside the image. Images hold the colour
    // and how much of it there is apart.
    light
        .into_iter()
        .flat_map(|[r, g, b, a]| {
            let full = if a > 0.0 { 255.0 / a } else { 0.0 };
            [r * full, g * full, b * full, a].map(|v| v.round() as u8)
        })
        .collect()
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
    // Lanes: Riot's own icons, from the League client's `rcp-fe-lol-static-assets`
    // ------------------------------------------------------------------------

    pub static ROLE_TOP: Icon = Icon {
        name: "lol-role-top",
        view: 34.0,
        body: r#"<path fill-opacity="0.45" fill-rule="evenodd" d="M21,14H14v7h7V14Zm5-3V26L11.014,26l-4,4H30V7.016Z" fill="currentColor"/><polygon points="4 4 4.003 28.045 9 23 9 9 23 9 28.045 4.003 4 4" fill="currentColor"/>"#,
    };

    pub static ROLE_JUNGLE: Icon = Icon {
        name: "lol-role-jungle",
        view: 34.0,
        body: r#"<path fill-rule="evenodd" d="M25,3c-2.128,3.3-5.147,6.851-6.966,11.469A42.373,42.373,0,0,1,20,20a27.7,27.7,0,0,1,1-3C21,12.023,22.856,8.277,25,3ZM13,20c-1.488-4.487-4.76-6.966-9-9,3.868,3.136,4.422,7.52,5,12l3.743,3.312C14.215,27.917,16.527,30.451,17,31c4.555-9.445-3.366-20.8-8-28C11.67,9.573,13.717,13.342,13,20Zm8,5a15.271,15.271,0,0,1,0,2l4-4c0.578-4.48,1.132-8.864,5-12C24.712,13.537,22.134,18.854,21,25Z" fill="currentColor"/>"#,
    };

    pub static ROLE_MID: Icon = Icon {
        name: "lol-role-mid",
        view: 34.0,
        body: r#"<path fill-opacity="0.45" fill-rule="evenodd" d="M30,12.968l-4.008,4L26,26H17l-4,4H30ZM16.979,8L21,4H4V20.977L8,17,8,8h8.981Z" fill="currentColor"/><polygon points="25 4 4 25 4 30 9 30 30 9 30 4 25 4" fill="currentColor"/>"#,
    };

    pub static ROLE_BOT: Icon = Icon {
        name: "lol-role-bot",
        view: 34.0,
        body: r#"<path fill-opacity="0.45" fill-rule="evenodd" d="M13,20h7V13H13v7ZM4,4V26.984l3.955-4L8,8,22.986,8l4-4H4Z" fill="currentColor"/><polygon points="29.997 5.955 25 11 25 25 11 25 5.955 29.997 30 30 29.997 5.955" fill="currentColor"/>"#,
    };

    pub static ROLE_SUPPORT: Icon = Icon {
        name: "lol-role-support",
        view: 34.0,
        body: r#"<path fill-rule="evenodd" d="M26,13c3.535,0,8-4,8-4H23l-3,3,2,7,5-2-3-4h2ZM22,5L20.827,3H13.062L12,5l5,6Zm-5,9-1-1L13,28l4,3,4-3L18,13ZM11,9H0s4.465,4,8,4h2L7,17l5,2,2-7Z" fill="currentColor"/>"#,
    };

    /// Riot's icon for any lane.
    pub static ROLE_ALL: Icon = Icon {
        name: "lol-role-fill",
        view: 24.0,
        body: r#"<path d="M17.0 21.2C16.9 21.2 16.8 21.1 16.7 21.1C16.6 21.1 16.4 21.0 16.2 20.9C15.5 20.7 15.0 20.4 14.8 20.0C14.7 19.8 14.5 19.5 13.9 18.6C13.7 18.3 13.5 17.9 13.4 17.7C13.3 17.6 13.1 17.3 13.0 17.2C12.9 17.0 12.8 16.8 12.6 16.6C12.2 15.8 11.9 15.8 11.5 16.4C11.5 16.4 11.4 16.6 11.3 16.7C11.2 16.9 11.1 17.0 10.7 17.7C10.6 17.8 10.4 18.0 10.4 18.1C10.3 18.2 10.1 18.4 10.1 18.6C9.0 20.4 8.9 20.5 7.7 21.0C7.1 21.2 7.0 21.2 6.9 21.2C6.6 21.2 6.5 21.1 6.4 20.7C6.3 20.6 6.2 20.4 6.1 20.2C5.7 19.4 5.7 19.1 6.1 18.5C6.2 18.3 6.3 18.1 6.4 18.0C6.4 17.9 6.5 17.7 6.6 17.6C6.7 17.5 6.8 17.3 6.9 17.2C6.9 17.1 7.1 16.9 7.1 16.8C7.2 16.7 7.3 16.5 7.3 16.4C7.4 16.3 7.5 16.1 7.5 16.0C7.6 15.9 7.7 15.7 7.8 15.5C7.9 15.4 8.1 15.1 8.2 14.9C8.6 14.3 8.7 14.1 8.4 13.9C8.3 13.8 8.3 13.8 5.5 13.8C2.2 13.8 2.6 13.9 1.7 12.9C0.8 12.0 0.8 12.0 1.6 11.1C2.2 10.6 2.3 10.5 2.5 10.4C2.8 10.2 2.6 10.3 5.5 10.2C8.5 10.2 8.3 10.2 8.5 10.1C8.6 9.9 8.5 9.6 8.1 8.9C7.8 8.4 7.5 8.0 7.3 7.7C7.3 7.5 7.1 7.3 7.1 7.2C7.0 7.1 6.9 6.9 6.8 6.8C6.8 6.7 6.7 6.5 6.6 6.4C6.6 6.3 6.5 6.2 6.4 6.1C6.3 6.0 6.2 5.8 6.2 5.7C5.7 5.0 5.7 4.6 6.1 3.7C6.2 3.6 6.3 3.4 6.3 3.3C6.6 2.8 6.8 2.7 7.3 2.9C7.4 3.0 7.7 3.1 7.8 3.1C8.5 3.3 9.0 3.7 9.2 4.1C9.3 4.2 9.5 4.5 10.0 5.4C10.3 5.7 10.5 6.1 10.6 6.3C10.7 6.5 10.9 6.7 11.0 6.9C11.1 7.0 11.2 7.3 11.4 7.5C11.8 8.2 12.1 8.2 12.5 7.6C12.6 7.5 12.7 7.4 12.7 7.3C12.8 7.2 12.9 7.0 13.0 6.9C13.1 6.6 13.3 6.3 13.9 5.4C14.1 5.1 14.3 4.8 14.3 4.7C14.4 4.6 14.5 4.4 14.6 4.2C14.7 4.1 14.8 4.0 14.8 3.9C15.0 3.6 15.2 3.4 15.5 3.3C15.6 3.2 15.7 3.2 16.0 3.1C16.1 3.1 16.4 3.0 16.5 2.9C17.2 2.6 17.5 2.7 17.7 3.3C17.7 3.4 17.8 3.6 17.9 3.8C18.3 4.6 18.3 5.0 17.9 5.6C17.8 5.7 17.7 5.9 17.6 6.0C17.6 6.1 17.5 6.3 17.4 6.4C17.3 6.5 17.2 6.7 17.1 6.8C17.1 7.0 17.0 7.1 16.9 7.2C16.9 7.2 16.8 7.4 16.7 7.6C16.6 7.7 16.5 7.9 16.5 8.0C16.4 8.1 16.3 8.3 16.2 8.5C16.0 8.8 15.9 8.9 15.7 9.3C15.3 9.8 15.3 10.1 15.7 10.2C15.8 10.2 16.4 10.2 18.5 10.2C21.9 10.3 21.4 10.1 22.4 11.2C23.2 12.0 23.2 12.1 22.1 13.1C21.8 13.5 21.6 13.6 21.4 13.7C21.2 13.8 21.4 13.8 18.5 13.8C15.5 13.8 15.7 13.8 15.5 13.9C15.4 14.1 15.5 14.4 15.9 15.1C16.2 15.6 16.5 16.1 16.7 16.4C16.7 16.5 16.9 16.7 16.9 16.8C17.0 16.9 17.1 17.1 17.2 17.2C17.2 17.3 17.3 17.5 17.4 17.6C17.4 17.7 17.5 17.9 17.6 18.0C17.7 18.1 17.8 18.2 17.8 18.3C18.3 19.0 18.3 19.5 17.8 20.4C17.8 20.5 17.7 20.7 17.6 20.8C17.5 21.2 17.3 21.3 17.0 21.2Z" fill="currentColor"/>"#,
    };

    // ------------------------------------------------------------------------
    // Coachless's own marks, from coachless.gg
    // ------------------------------------------------------------------------

    /// Coachless's logo.
    pub static MARK: Icon = Icon {
        name: "coachless-mark",
        view: 24.0,
        body: r#"<polygon points="3.16,7.49 17.39,0.00 20.97,3.54 10.11,14.44 6.61,10.86 3.16,14.32" fill="currentColor"/><polygon points="6.61,13.47 10.11,16.88 17.09,9.94 17.09,16.97 10.11,23.92 3.16,16.97" fill="currentColor"/>"#,
    };

    pub static ITEMS: Icon = Icon {
        name: "coachless-items",
        view: 24.0,
        body: r#"<path fill-rule="evenodd" d="M8.0 21.4C7.6 21.4 7.2 21.3 6.8 21.2C6.6 21.2 6.3 21.1 6.1 21.0C5.9 21.0 5.7 20.9 5.5 20.8C5.3 20.8 5.1 20.7 5.0 20.6C3.3 20.1 1.4 18.3 1.1 17.1C1.0 16.8 1.0 14.9 1.1 14.6C1.4 13.0 3.4 11.0 5.2 10.5C5.7 10.3 5.7 10.4 5.7 8.8C5.7 7.1 5.7 7.2 6.1 6.5C6.6 5.6 7.7 4.6 8.5 4.2C8.6 4.1 8.8 4.0 8.9 4.0C9.0 3.9 9.2 3.8 9.4 3.7C9.5 3.6 9.8 3.5 9.8 3.5C9.9 3.5 10.1 3.4 10.3 3.3C10.4 3.3 10.7 3.2 10.9 3.1C11.1 3.1 11.4 3.0 11.6 3.0C11.7 2.9 12.0 2.9 12.3 2.8C14.0 2.5 15.7 2.5 17.4 2.8C18.3 3.0 18.4 3.1 18.8 3.2C18.9 3.2 19.1 3.3 19.2 3.3C19.3 3.4 19.5 3.5 19.7 3.5C19.9 3.6 20.1 3.7 20.2 3.8C21.6 4.4 22.9 5.8 23.0 7.0C23.0 7.4 23.0 10.9 22.9 11.2C22.7 12.6 21.8 13.8 20.4 14.8C20.0 15.1 19.8 15.3 19.5 16.1C19.1 17.1 18.1 18.3 17.2 19.0C16.5 19.5 15.6 20.1 15.1 20.3C15.0 20.3 14.8 20.4 14.7 20.4C14.6 20.5 14.3 20.6 14.1 20.7C13.9 20.7 13.6 20.8 13.4 20.9C13.1 21.0 13.1 21.0 12.1 21.1C11.3 21.3 10.9 21.3 10.5 21.4C10.1 21.4 8.4 21.4 8.0 21.4ZM11.4 18.2C11.9 18.2 12.7 17.9 13.0 17.7C13.9 17.3 14.4 16.8 14.8 16.0C15.2 15.2 15.2 15.2 13.5 15.1C12.0 15.1 11.7 15.1 10.5 14.9C10.2 14.8 9.9 14.7 9.8 14.7C9.7 14.7 9.5 14.6 9.4 14.6C9.3 14.6 9.0 14.5 8.8 14.4C8.4 14.3 8.0 14.0 7.6 13.8C6.8 13.3 5.7 13.2 4.9 13.6C4.3 13.9 4.0 14.9 4.2 15.6C4.4 16.3 5.4 17.2 6.3 17.5C6.4 17.6 6.6 17.6 6.7 17.7C7.1 17.8 8.5 18.2 9.2 18.2C9.8 18.3 11.0 18.3 11.4 18.2Z" fill="currentColor"/>"#,
    };

    pub static RUNES: Icon = Icon {
        name: "coachless-runes",
        view: 30.0,
        body: r#"<path transform="translate(3 0)" d="M11.9 1.8 12 7.7s-5.8 6.8-6 7.6c2.1.7 4.1 1.7 5.9 3.1.9-.9 1.6-2 2-3.1l-2-1.9c-.8.6-1.4 1.3-1.9 2.1-.4-.3-.9-.6-1.4-.7.8-1.6 1.9-3.1 3.2-4.4 1.3 1.8 2.7 3.5 4.4 5-1.3 1.8-2.8 3.4-4.3 5 0 0-1.7-1.8-9.3-4.9C2.6 15.5 9.7 9.2 11.9 1.8z" fill="currentColor"/><path transform="translate(3 0)" d="M13 8.4c1.4 2.6 3.3 5 5.6 7 0 0-4.2 5.3-6.8 7.4v5.5s2.3-6.3 9.6-12.9c.1-.1-3.2-2.4-8.4-7z" fill="currentColor"/>"#,
    };

    pub static ABILITIES: Icon = Icon {
        name: "coachless-abilities",
        view: 16.0,
        body: r#"<path fill-rule="evenodd" d="M8 1.6.8 8.8l2 2L8 6.4l5.2 4.32 2-2L8 1.6ZM4 12l1.6 1.6L8 12l2.4 1.6L12 12 8 8 4 12Z" fill="currentColor"/>"#,
    };

    pub static SPELLS: Icon = Icon {
        name: "coachless-spells",
        view: 24.0,
        body: r#"<path fill-rule="evenodd" d="M10.8 23.0C10.6 23.0 10.3 22.8 10.0 22.6C9.9 22.6 9.7 22.5 9.6 22.4C9.5 22.3 9.3 22.3 9.2 22.2C9.2 22.2 9.1 22.1 9.0 22.1C8.8 22.0 8.7 22.0 8.7 22.0C8.4 21.8 8.0 21.6 7.7 21.6C7.6 21.5 7.4 21.5 7.3 21.4C7.1 21.4 7.0 21.3 6.9 21.3C6.8 21.3 6.7 21.2 6.6 21.2C6.6 21.2 6.4 21.2 6.3 21.1C6.2 21.1 5.9 21.0 5.8 21.0C5.6 20.9 5.4 20.8 5.3 20.8C5.2 20.8 5.0 20.7 4.9 20.7C4.8 20.7 4.6 20.6 4.5 20.6C4.4 20.5 4.1 20.4 4.0 20.4C3.9 20.4 3.6 20.3 3.5 20.2C3.4 20.2 3.2 20.1 3.1 20.1C2.8 20.0 2.7 20.0 2.5 20.0C2.4 19.9 2.3 19.9 2.2 19.8C1.5 19.6 1.5 19.7 2.5 17.7C3.4 16.0 3.4 16.0 3.8 16.2C4.0 16.3 4.1 16.3 4.3 16.4C4.4 16.4 4.6 16.4 4.7 16.5C4.9 16.5 5.1 16.6 5.2 16.6C5.3 16.7 5.5 16.7 5.6 16.8C5.7 16.8 5.9 16.9 6.1 16.9C6.2 17.0 6.4 17.0 6.5 17.1C6.6 17.1 6.8 17.1 6.9 17.2C7.0 17.2 7.2 17.3 7.3 17.3C7.4 17.4 7.6 17.4 7.8 17.5C7.9 17.5 8.1 17.6 8.2 17.6C8.4 17.7 8.6 17.7 8.7 17.8C8.8 17.8 9.0 17.9 9.1 17.9C9.2 18.0 9.4 18.0 9.6 18.1C9.7 18.1 9.9 18.2 10.1 18.2C10.2 18.3 10.4 18.3 10.4 18.3C10.7 18.4 10.9 18.6 11.1 19.1C11.2 19.2 11.2 19.3 11.3 19.4C11.3 19.5 11.4 19.6 11.4 19.7C11.7 20.7 12.1 20.9 12.3 20.4C12.3 20.2 12.9 19.0 13.1 18.7C13.2 18.5 13.3 18.4 13.5 18.3C13.6 18.3 13.7 18.3 13.8 18.2C13.9 18.2 14.2 18.1 14.3 18.1C14.4 18.1 14.7 18.0 14.8 17.9C14.9 17.9 15.1 17.8 15.2 17.8C15.4 17.8 15.6 17.7 15.7 17.6C15.8 17.6 16.0 17.5 16.1 17.5C16.3 17.5 16.5 17.4 16.6 17.3C16.7 17.3 16.9 17.2 17.0 17.2C17.1 17.2 17.4 17.1 17.5 17.1C17.7 17.0 17.9 16.9 18.0 16.9C18.1 16.9 18.3 16.8 18.4 16.8C18.6 16.7 18.8 16.6 18.9 16.6C19.0 16.6 19.2 16.5 19.4 16.5C19.5 16.4 19.7 16.3 19.8 16.3C20.0 16.3 20.1 16.2 20.3 16.2C20.6 16.0 20.7 16.1 21.0 16.8C21.0 16.9 21.1 17.0 21.1 17.1C21.2 17.1 21.2 17.2 21.3 17.3C21.3 17.4 21.4 17.6 21.4 17.6C21.5 17.7 21.5 17.8 21.6 17.9C21.6 18.0 21.7 18.1 21.7 18.2C21.8 18.3 21.8 18.4 21.9 18.5C21.9 18.6 22.0 18.7 22.0 18.8C22.4 19.5 22.4 19.7 21.9 19.8C21.8 19.9 21.6 19.9 21.5 20.0C21.4 20.0 21.1 20.1 21.0 20.1C20.9 20.1 20.6 20.2 20.5 20.2C20.4 20.3 20.2 20.4 20.1 20.4C20.0 20.4 19.8 20.5 19.7 20.5C19.5 20.6 19.4 20.6 19.3 20.6C19.2 20.7 19.0 20.7 18.9 20.7C18.9 20.7 18.7 20.8 18.6 20.8C18.5 20.9 18.2 20.9 18.1 21.0C18.0 21.0 17.8 21.1 17.7 21.1C17.6 21.2 17.4 21.2 17.2 21.3C17.1 21.3 16.9 21.4 16.7 21.4C16.6 21.5 16.4 21.5 16.3 21.5C16.1 21.6 15.5 21.8 15.3 22.0C15.3 22.0 15.1 22.1 15.0 22.2C14.8 22.2 14.7 22.3 14.6 22.3C14.6 22.4 14.5 22.4 14.3 22.5C14.2 22.5 14.1 22.6 14.1 22.6C13.7 22.8 13.4 23.0 13.3 23.0C13.1 23.0 11.0 23.0 10.8 23.0ZM11.6 16.0C11.3 16.0 11.0 16.0 10.8 15.9C10.7 15.9 10.5 15.8 10.3 15.8C10.2 15.7 10.0 15.7 10.0 15.7C9.9 15.6 9.7 15.6 9.6 15.5C8.8 15.2 7.8 14.3 7.3 13.5C7.0 13.0 6.9 12.8 6.8 12.6C6.7 12.5 6.7 12.3 6.6 12.3C6.5 12.1 6.4 11.4 6.3 10.9C6.1 10.3 6.2 9.3 6.4 8.6C6.4 8.5 6.5 8.2 6.5 8.1C6.5 8.0 6.6 7.7 6.6 7.6C6.7 7.5 6.7 7.3 6.8 7.2C6.8 7.1 6.9 6.9 6.9 6.8C7.0 6.7 7.0 6.5 7.1 6.4C7.2 6.1 7.7 5.2 7.8 5.0C7.9 4.9 8.0 4.8 8.0 4.7C8.2 4.4 8.7 4.0 8.8 4.0C9.0 4.0 9.1 4.2 9.1 4.8C9.1 5.3 9.2 5.6 9.3 6.1C9.4 6.2 9.4 6.4 9.4 6.4C9.5 6.7 9.8 7.1 10.1 7.2C10.5 7.5 11.2 7.1 11.7 6.4C11.8 6.3 11.9 6.1 11.9 6.1C12.1 5.9 12.2 5.6 12.3 5.5C12.3 5.4 12.4 5.2 12.4 5.1C12.7 4.5 12.7 3.4 12.4 2.4C12.4 2.3 12.3 2.0 12.3 1.9C12.2 1.7 12.2 1.5 12.1 1.4C12.0 0.9 12.5 0.9 13.2 1.4C13.3 1.5 13.4 1.5 13.5 1.6C13.9 1.9 14.8 2.9 15.4 3.8C15.8 4.3 15.9 4.6 16.0 4.8C16.1 4.8 16.2 5.0 16.2 5.0C16.2 5.1 16.3 5.3 16.4 5.4C16.5 5.5 16.5 5.7 16.6 5.7C16.7 6.0 16.9 6.4 16.9 6.5C17.0 6.6 17.0 6.8 17.1 6.9C17.1 7.0 17.2 7.2 17.2 7.3C17.3 7.4 17.3 7.6 17.4 7.7C17.4 7.8 17.5 8.0 17.5 8.2C17.6 8.3 17.6 8.6 17.6 8.7C17.9 9.5 17.9 10.5 17.6 11.3C17.6 11.5 17.5 11.8 17.5 11.9C17.4 12.3 17.0 13.1 16.8 13.4C16.7 13.5 16.6 13.6 16.6 13.7C16.2 14.3 14.8 15.4 14.5 15.4C14.5 15.4 14.4 15.5 14.2 15.6C14.0 15.7 13.5 15.8 12.9 16.0C12.7 16.0 11.9 16.1 11.6 16.0Z" fill="currentColor"/>"#,
    };

    pub static BUILDS: Icon = Icon {
        name: "coachless-builds",
        view: 24.0,
        body: r#"<rect x="8" y="2" width="8" height="7" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.75"/><rect x="2" y="15" width="8" height="7" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.75"/><rect x="14" y="15" width="8" height="7" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M12 9v3M6 15v-3h12v3" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    /// The two coins beside a price.
    pub static GOLD: Icon = Icon {
        name: "coachless-gold",
        view: 13.0,
        body: r#"<ellipse cx="7.72" cy="8.53" rx="5.28" ry="4.47" fill-opacity="0.8" fill="currentColor"/><ellipse cx="5.28" cy="4.47" rx="5.28" ry="4.47" fill="currentColor"/>"#,
    };

    // ------------------------------------------------------------------------
    // Everything else: Lucide (lucide.dev, ISC licence), the set coachless.gg uses
    // ------------------------------------------------------------------------

    pub static SEARCH: Icon = Icon {
        name: "ui-search",
        view: 24.0,
        body: r#"<circle cx="11" cy="11" r="8" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M21 21L16.7 16.7" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static SWORDS: Icon = Icon {
        name: "ui-swords",
        view: 24.0,
        body: r#"<path d="M14.5 17.5L3 6V3h3l11.5 11.5M13 19l6-6M16 16l4 4M19 21l2-2M14.5 6.5L18 3h3v3l-3.5 3.5M5 14l4 4M7 17l-3 3M3 19l2 2" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static CHART: Icon = Icon {
        name: "ui-chart",
        view: 24.0,
        body: r#"<path d="M3 3v16a2 2 0 0 0 2 2h16" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><path d="M19 9l-5 5-4-4-3 3" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static GLOBE: Icon = Icon {
        name: "ui-globe",
        view: 24.0,
        body: r#"<circle cx="12" cy="12" r="10" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20M2 12h20" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static TROPHY: Icon = Icon {
        name: "ui-trophy",
        view: 24.0,
        body: r#"<path d="M6 9H4.5a2.5 2.5 0 0 1 0-5H6M18 9h1.5a2.5 2.5 0 0 0 0-5H18M4 22h16M10 14.66V17c0 .55-.47.98-.97 1.21C7.85 18.75 7 20.24 7 22M14 14.66V17c0 .55.47.98.97 1.21C16.15 18.75 17 20.24 17 22M18 2H6v7a6 6 0 0 0 12 0V2Z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static BOOKMARK: Icon = Icon {
        name: "ui-bookmark",
        view: 24.0,
        body: r#"<path d="M19 21l-7-4-7 4V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v16z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static USERS: Icon = Icon {
        name: "ui-users",
        view: 24.0,
        body: r#"<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M22 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><circle cx="9" cy="7" r="4" fill="none" stroke="currentColor" stroke-width="1.75"/>"#,
    };

    pub static PERSON: Icon = Icon {
        name: "ui-person",
        view: 24.0,
        body: r#"<circle cx="12" cy="12" r="10" fill="none" stroke="currentColor" stroke-width="1.75"/><circle cx="12" cy="10" r="3" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M7 20.662V19a2 2 0 0 1 2-2h6a2 2 0 0 1 2 2v1.662" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static SIDEBAR: Icon = Icon {
        name: "ui-sidebar",
        view: 24.0,
        body: r#"<rect x="3" y="3" width="18" height="18" rx="2" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M9 3v18M16 15l-3-3 3-3" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static FILTERS: Icon = Icon {
        name: "ui-filters",
        view: 24.0,
        body: r#"<path d="M21 5H14M10 5H3M21 12H12M8 12H3M21 19H16M12 19H3M14 3V7M8 10V14M16 17V21" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static ARROW_RIGHT: Icon = Icon {
        name: "ui-arrow-right",
        view: 24.0,
        body: r#"<path d="M5 12h14M12 5l7 7-7 7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static ARROW_LEFT: Icon = Icon {
        name: "ui-arrow-left",
        view: 24.0,
        body: r#"<path d="M19 12H5M12 19l-7-7 7-7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static PLUS: Icon = Icon {
        name: "ui-plus",
        view: 24.0,
        body: r#"<path d="M12 5v14M5 12h14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static COPY: Icon = Icon {
        name: "ui-copy",
        view: 24.0,
        body: r#"<rect x="8" y="8" width="14" height="14" rx="2" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static TRASH: Icon = Icon {
        name: "ui-trash",
        view: 24.0,
        body: r#"<path d="M10 11v6M14 11v6M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M3 6h18M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static CARET_DOWN: Icon = Icon {
        name: "ui-caret-down",
        view: 24.0,
        body: r#"<path d="M3 7.5H21L12 17.5Z" fill="currentColor" stroke="currentColor" stroke-width="2" stroke-linejoin="round"/>"#,
    };

    pub static SHUFFLE: Icon = Icon {
        name: "ui-shuffle",
        view: 24.0,
        body: r#"<path d="M16 3H21V8" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><path d="M4 20L21 3" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><path d="M21 16V21H16" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><path d="M15 15L21 21" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><path d="M4 4L9 9" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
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

    pub static BAN: Icon = Icon {
        name: "ui-ban",
        view: 24.0,
        body: r#"<path d="M12 20a8 8 0 1 0 0-16 8 8 0 0 0 0 16zM6.4 6.4l11.2 11.2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub static CHECK: Icon = Icon {
        name: "ui-check",
        view: 24.0,
        body: r#"<path d="M5 12.5L9.8 17.2L19 7.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>"#,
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
        &ROLE_TOP,
        &ROLE_JUNGLE,
        &ROLE_MID,
        &ROLE_BOT,
        &ROLE_SUPPORT,
        &ROLE_ALL,
        &MARK,
        &ITEMS,
        &RUNES,
        &ABILITIES,
        &SPELLS,
        &BUILDS,
        &GOLD,
        &SEARCH,
        &SWORDS,
        &CHART,
        &GLOBE,
        &TROPHY,
        &BOOKMARK,
        &USERS,
        &PERSON,
        &SIDEBAR,
        &FILTERS,
        &ARROW_RIGHT,
        &ARROW_LEFT,
        &PLUS,
        &COPY,
        &TRASH,
        &CARET_DOWN,
        &SHUFFLE,
        &REFRESH,
        &CLOSE,
        &CHEVRON_DOWN,
        &BAN,
        &CHECK,
        &DOWNLOAD,
        &COLUMNS,
        &ALERT,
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
    fn greying_keeps_shape_and_brightness() {
        let mut px = [200, 100, 50, 128, 10, 10, 10, 0];
        grey_out(&mut px, 1.0);
        assert_eq!(px, [118, 118, 118, 128, 10, 10, 10, 0]);
        let mut half = [200, 100, 50, 255];
        grey_out(&mut half, 0.5);
        assert_eq!(half, [159, 109, 84, 255]);
    }

    #[test]
    fn a_glow_is_the_images_colour_and_fades_to_nothing_at_its_edges() {
        let image: Vec<u8> = [180, 60, 60, 255].repeat(200 * 120);
        let glow = glow(200, 120, &image);
        let at = |x: usize, y: usize| &glow[(y * GLOW_SIDE + x) * 4..][..4];
        let middle = at(GLOW_SIDE / 2, GLOW_SIDE / 2);
        assert!(middle[0] > 180 && middle[1] < 60 && middle[3] > 250, "{middle:?}");
        assert!(at(0, GLOW_SIDE / 2)[3] <= 1);
        assert!((90..165).contains(&at(GLOW_SIDE / 6, GLOW_SIDE / 2)[3]), "half gone where the image ends");
    }

    #[test]
    fn all_inline_svg_icons_admit_and_rasterize_cleanly_in_rune() {
        for ic in icons::ALL_ICONS {
            let [x, y, w, h] = ic.view_box().unwrap_or_else(|| panic!("icon {} has no view box", ic.name));
            assert_eq!(w, h, "icon {} is not square", ic.name);
            let wrapped = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x} {y} {w} {h}">{}</svg>"#,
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

}
