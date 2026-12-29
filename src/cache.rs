//! Answers from Coachless and Riot, kept in memory and in files, so a screen opens with the numbers
//! it had last time. One past its lifetime is still given at once, and replaced in the background.
//! Once replacements are in, [`Cache::edition`] moves on, which tells the screens to ask again.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rune::Waker;
use serde::de::DeserializeOwned;

use crate::api::{ApiError, parse};
use crate::assets::{default_cache_dir, derive_id, write_cache_file_atomic};

/// Files not written for this long are removed. A patch lasts about two weeks.
const KEEP_FILES: Duration = Duration::from_secs(14 * 24 * 60 * 60);
/// Answers held in memory before it starts over. The files still have them.
const KEEP_IN_MEMORY: usize = 500;
/// Screens ask again this often even when nothing new came in, so an answer that passes its
/// lifetime while on screen is noticed. Until it does, asking sends no request.
const LOOK_AGAIN_SECONDS: u64 = 10 * 60;

/// Every answer the app keeps. Tests get one that stays out of the player's files.
pub static ANSWERS: LazyLock<Cache> =
    LazyLock::new(|| Cache::new((!cfg!(test)).then(|| default_cache_dir().join("stats"))));

/// Which answers a screen was drawn from. It asks again once this is no longer the current one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edition {
    replaced: u64,
    period: u64,
}

struct Saved {
    body: Vec<u8>,
    at: SystemTime,
}

#[derive(Default)]
struct Entry {
    saved: Option<Saved>,
    /// Its replacement is on the way.
    renewing: bool,
}

/// How replacing old answers is going.
#[derive(Default)]
struct Progress {
    waker: Option<Waker>,
    under_way: usize,
    /// One of those brought something new.
    changed: bool,
    replaced: u64,
    trouble: Trouble,
}

#[derive(Default, PartialEq)]
enum Trouble {
    #[default]
    None,
    /// An old answer couldn't be replaced, and why.
    New(String),
    /// The player knows. Not worth repeating until something works again.
    Told,
}

pub struct Cache {
    /// `None` keeps answers in memory only.
    dir: Option<PathBuf>,
    entries: Mutex<HashMap<String, Arc<Mutex<Entry>>>>,
    progress: Mutex<Progress>,
}

impl Cache {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir, entries: Mutex::default(), progress: Mutex::default() }
    }

    pub fn attach_waker(&self, waker: Waker) {
        lock(&self.progress).waker = Some(waker);
    }

    pub fn edition(&self) -> Edition {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        Edition { replaced: lock(&self.progress).replaced, period: now / LOOK_AGAIN_SECONDS }
    }

    /// Once after an old answer couldn't be replaced and is still being shown: why it couldn't.
    pub fn take_trouble(&self) -> Option<String> {
        let trouble = &mut lock(&self.progress).trouble;
        if !matches!(trouble, Trouble::New(_)) {
            return None;
        }
        match std::mem::replace(trouble, Trouble::Told) {
            Trouble::New(why) => Some(why),
            _ => None,
        }
    }

    /// The saved answer to `key`, or else what `ask` gets, which is saved for next time. Blocks on
    /// disk or the network, so it runs on worker threads.
    pub fn answer<T: DeserializeOwned + 'static>(
        &'static self,
        key: String,
        lifetime: Duration,
        ask: impl FnOnce() -> Result<Vec<u8>, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        let entry = self.entry(&key);
        // Held while asking, so screens that want the same thing at once share one request.
        let mut held = lock(&entry);
        if held.saved.is_none() {
            held.saved = self.read(&key);
        }
        // A damaged file, or one only an older version of the app understood, counts as not saved.
        if let Some(saved) = &held.saved
            && let Ok(answer) = parse(&saved.body)
        {
            let current = saved.at.elapsed().is_ok_and(|age| age < lifetime);
            if !current && !held.renewing {
                held.renewing = true;
                drop(held);
                self.renew::<T>(key, entry, ask);
            }
            return Ok(answer);
        }
        let body = ask()?;
        let answer = parse(&body)?;
        self.save(&key, &mut held, body);
        Ok(answer)
    }

    /// Replaces an old answer without anyone waiting for it.
    fn renew<T: DeserializeOwned + 'static>(
        &'static self,
        key: String,
        entry: Arc<Mutex<Entry>>,
        ask: impl FnOnce() -> Result<Vec<u8>, ApiError> + Send + 'static,
    ) {
        lock(&self.progress).under_way += 1;
        let renewal = Renewal { cache: self, entry };
        thread::spawn(move || {
            let answer = ask().and_then(|body| parse::<T>(&body).map(|_| body));
            let mut held = lock(&renewal.entry);
            let changed = match answer {
                Ok(body) => {
                    let new = held.saved.as_ref().is_none_or(|old| old.body != body);
                    self.save(&key, &mut held, body) && new
                }
                // The plan that allowed it is gone, so it must not be shown again.
                Err(ApiError::Locked) => {
                    held.saved = None;
                    if let Some(file) = self.file(&key) {
                        let _ = fs::remove_file(file);
                    }
                    true
                }
                Err(ApiError::Other(why)) => {
                    let trouble = &mut lock(&self.progress).trouble;
                    if *trouble == Trouble::None {
                        *trouble = Trouble::New(why);
                    }
                    false
                }
            };
            lock(&self.progress).changed |= changed;
        });
    }

    fn entry(&self, key: &str) -> Arc<Mutex<Entry>> {
        let mut entries = lock(&self.entries);
        if let Some(entry) = entries.get(key) {
            return entry.clone();
        }
        if entries.len() >= KEEP_IN_MEMORY {
            entries.clear();
        }
        entries.entry(key.into()).or_default().clone()
    }

    /// False for an answer with nothing in it. That may only mean nothing yet, so it never takes
    /// the place of numbers, and the next look asks again.
    fn save(&self, key: &str, held: &mut Entry, body: Vec<u8>) -> bool {
        lock(&self.progress).trouble = Trouble::None;
        if matches!(body.trim_ascii(), b"[]" | b"{}" | b"null") {
            return false;
        }
        if let Some(file) = self.file(key) {
            // Without its file, an answer is only asked for again the next time the app opens.
            let _ = write_cache_file_atomic(&file, &body);
        }
        held.saved = Some(Saved { body, at: SystemTime::now() });
        true
    }

    fn read(&self, key: &str) -> Option<Saved> {
        let file = self.file(key)?;
        let at = fs::metadata(&file).and_then(|m| m.modified()).ok()?;
        Some(Saved { body: fs::read(file).ok()?, at })
    }

    fn file(&self, key: &str) -> Option<PathBuf> {
        let dir = self.dir.as_ref()?;
        let name: String = derive_id(key.as_bytes())[..16].iter().map(|b| format!("{b:02x}")).collect();
        Some(dir.join(format!("{name}.json")))
    }

    /// Removes files nothing has needed for a while.
    pub fn tidy(&self) {
        let files = self.dir.as_ref().and_then(|dir| fs::read_dir(dir).ok());
        for file in files.into_iter().flatten().flatten() {
            let written = file.metadata().and_then(|m| m.modified());
            if written.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > KEEP_FILES)) {
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

/// One replacement under way. Dropping it ends it, however its thread ended.
struct Renewal {
    cache: &'static Cache,
    entry: Arc<Mutex<Entry>>,
}

impl Drop for Renewal {
    fn drop(&mut self) {
        lock(&self.entry).renewing = false;
        let mut progress = lock(&self.cache.progress);
        progress.under_way -= 1;
        // Announced once for all of them, so a page made of several answers changes in one go.
        if progress.under_way > 0 {
            return;
        }
        progress.replaced += u64::from(std::mem::take(&mut progress.changed));
        let waker = progress.waker.clone();
        drop(progress);
        if let Some(waker) = waker {
            waker();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, channel};

    const OLD: Duration = Duration::ZERO;
    const CURRENT: Duration = Duration::MAX;

    /// A cache as the app would have it, and word of every time it wakes the window.
    fn open(dir: Option<&PathBuf>) -> (&'static Cache, Receiver<()>) {
        let cache: &'static Cache = Box::leak(Box::new(Cache::new(dir.cloned())));
        let (woke, wakes) = channel();
        let woke = Mutex::new(woke);
        cache.attach_waker(Arc::new(move || {
            let _ = lock(&woke).send(());
        }));
        (cache, wakes)
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("coachless-rune-stats-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn wait(wakes: &Receiver<()>) {
        wakes.recv_timeout(Duration::from_secs(10)).expect("the window is told when updates end");
    }

    fn get(cache: &'static Cache, lifetime: Duration, reply: Result<&'static str, ApiError>) -> Result<Vec<i64>, String> {
        let ask = move || reply.map(|body| body.as_bytes().to_vec());
        cache.answer("numbers".into(), lifetime, ask).map_err(ApiError::message)
    }

    fn down() -> Result<&'static str, ApiError> {
        Err(ApiError::Other("No answer.".into()))
    }

    #[test]
    fn saved_answers_outlive_the_app() {
        let dir = folder("restart");
        assert_eq!(get(open(Some(&dir)).0, CURRENT, Ok("[1]")), Ok(vec![1]));
        assert_eq!(get(open(Some(&dir)).0, CURRENT, down()), Ok(vec![1]));
        // Without a folder there is nothing to come back to.
        assert!(get(open(None).0, CURRENT, down()).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_old_answer_shows_at_once_and_newer_numbers_follow() {
        let (cache, wakes) = open(None);
        get(cache, OLD, Ok("[1]")).unwrap();
        let before = cache.edition().replaced;
        assert_eq!(get(cache, OLD, Ok("[2]")), Ok(vec![1]));
        wait(&wakes);
        assert_eq!(cache.edition().replaced, before + 1);
        assert_eq!(get(cache, CURRENT, down()), Ok(vec![2]));
        // The same numbers again are no reason to draw anything.
        get(cache, OLD, Ok("[2]")).unwrap();
        wait(&wakes);
        assert_eq!(cache.edition().replaced, before + 1);
    }

    #[test]
    fn a_page_made_of_several_answers_changes_in_one_go() {
        let (cache, wakes) = open(None);
        let ask = |key: &str, body: &'static str, go: Option<Receiver<()>>| {
            cache.answer::<Vec<i64>>(key.into(), OLD, move || {
                let _ = go.map(|go| go.recv());
                Ok(body.into())
            })
        };
        let before = cache.edition().replaced;
        for key in ["items", "runes"] {
            assert!(ask(key, "[1]", None).is_ok());
        }
        let (finish_items, items) = channel();
        let (finish_runes, runes) = channel();
        assert!(ask("items", "[2]", Some(items)).is_ok() && ask("runes", "[2]", Some(runes)).is_ok());
        finish_items.send(()).unwrap();
        assert!(wakes.recv_timeout(Duration::from_millis(100)).is_err());
        assert_eq!(cache.edition().replaced, before);
        finish_runes.send(()).unwrap();
        wait(&wakes);
        assert_eq!(cache.edition().replaced, before + 1);
    }

    #[test]
    fn screens_that_ask_together_share_one_request() {
        let (cache, _wakes) = open(None);
        let asked = Arc::new(AtomicUsize::new(0));
        thread::scope(|s| {
            for _ in 0..6 {
                let asked = asked.clone();
                s.spawn(move || {
                    let answer = cache.answer::<Vec<i64>>("tiers".into(), CURRENT, move || {
                        asked.fetch_add(1, Ordering::SeqCst);
                        thread::sleep(Duration::from_millis(50));
                        Ok(b"[7]".to_vec())
                    });
                    assert_eq!(answer.ok(), Some(vec![7]));
                });
            }
        });
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_outage_keeps_the_old_numbers_and_is_mentioned_once() {
        let (cache, wakes) = open(None);
        get(cache, OLD, Ok("[1]")).unwrap();
        let why = || Some("No answer.".to_string());
        for told in [why(), None] {
            assert_eq!(get(cache, OLD, down()), Ok(vec![1]));
            wait(&wakes);
            assert_eq!(cache.take_trouble(), told);
        }
        // Working again, so the next outage is news.
        get(cache, OLD, Ok("[2]")).unwrap();
        wait(&wakes);
        get(cache, OLD, down()).unwrap();
        wait(&wakes);
        assert_eq!(cache.take_trouble(), why());
        assert_eq!(get(cache, CURRENT, down()), Ok(vec![2]));
    }

    #[test]
    fn damaged_and_empty_answers_never_take_the_place_of_numbers() {
        let dir = folder("damaged");
        let (cache, wakes) = open(Some(&dir));
        assert_eq!(get(cache, CURRENT, Ok("[]")), Ok(vec![]));
        assert_eq!(get(cache, CURRENT, Ok("[1]")), Ok(vec![1]));
        for useless in ["[]", "<html>"] {
            get(cache, OLD, Ok(useless)).unwrap();
            wait(&wakes);
            assert_eq!(get(cache, CURRENT, down()), Ok(vec![1]), "{useless}");
        }
        for damage in ["", "[1", "{\"other\":\"version\"}"] {
            fs::write(cache.file("numbers").unwrap(), damage).unwrap();
            assert_eq!(get(open(Some(&dir)).0, CURRENT, Ok("[3]")), Ok(vec![3]), "{damage:?}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_answer_coachless_takes_back_is_gone_for_good() {
        let dir = folder("locked");
        let (cache, wakes) = open(Some(&dir));
        get(cache, OLD, Ok("[1]")).unwrap();
        get(cache, OLD, Err(ApiError::Locked)).unwrap();
        wait(&wakes);
        assert!(get(cache, CURRENT, Err(ApiError::Locked)).is_err());
        assert!(get(open(Some(&dir)).0, CURRENT, Err(ApiError::Locked)).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn only_files_nothing_needed_for_weeks_are_removed() {
        let dir = folder("tidy");
        let (cache, _wakes) = open(Some(&dir));
        for key in ["yesterday", "last month"] {
            cache.save(key, &mut Entry::default(), b"[1]".to_vec());
        }
        let age = |key: &str, days: u32| {
            let file = fs::File::options().write(true).open(cache.file(key).unwrap()).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(24 * 60 * 60) * days).unwrap();
        };
        age("yesterday", 1);
        age("last month", 30);
        cache.tidy();
        assert!(cache.read("yesterday").is_some() && cache.read("last month").is_none());
        let _ = fs::remove_dir_all(dir);
    }
}
