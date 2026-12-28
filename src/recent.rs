//! Recently opened champions, kept in a small local file. Both functions block on disk, so they
//! run on worker threads.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::assets::default_cache_dir;
use crate::coachless::Role;

const LIMIT: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent {
    pub name: String,
    pub key: String,
    role: i64,
}

impl Recent {
    pub fn role(&self) -> Role {
        Role::from_api_id(self.role)
    }
}

/// Moves a champion to the front, with the role it was last opened in.
pub fn remember(list: &mut Vec<Recent>, name: &str, key: &str, role: Role) {
    list.retain(|r| r.key != key);
    list.insert(0, Recent { name: name.into(), key: key.into(), role: role.api_id() });
    list.truncate(LIMIT);
}

fn path() -> Option<PathBuf> {
    Some(default_cache_dir().parent()?.join(if cfg!(debug_assertions) { "recent.debug.json" } else { "recent.json" }))
}

pub fn load() -> Vec<Recent> {
    // A missing or damaged file just means there is no history yet.
    path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(list: &[Recent]) {
    if let (Some(path), Ok(json)) = (path(), serde_json::to_vec(list)) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopening_a_champion_moves_it_up_and_updates_its_role() {
        let mut list = Vec::new();
        for i in 0..10 {
            remember(&mut list, &format!("C{i}"), &format!("C{i}"), Role::Mid);
        }
        assert_eq!(list.len(), LIMIT);
        remember(&mut list, "C5", "C5", Role::Support);
        assert_eq!((list[0].key.as_str(), list[0].role()), ("C5", Role::Support));
        assert_eq!(list.iter().filter(|r| r.key == "C5").count(), 1);
    }
}
