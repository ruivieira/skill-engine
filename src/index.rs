//! In-memory reference index.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use crate::error::{Error, Result};
use crate::model::SkillRecord;
use crate::traits::SkillIndex;

/// Deterministic in-memory index. Records are keyed by name; records whose
/// name and content hash are unchanged keep their existing entry on rebuild.
#[derive(Clone, Debug, Default)]
pub struct MemoryIndex {
    records: Arc<RwLock<BTreeMap<String, SkillRecord>>>,
}

impl MemoryIndex {
    /// Create an empty index.
    pub fn new() -> Self {
        Self::default()
    }

    fn read(&self) -> Result<std::sync::RwLockReadGuard<'_, BTreeMap<String, SkillRecord>>> {
        self.records
            .read()
            .map_err(|_| Error::Unsupported("skill index lock poisoned".to_owned()))
    }

    fn write(&self) -> Result<std::sync::RwLockWriteGuard<'_, BTreeMap<String, SkillRecord>>> {
        self.records
            .write()
            .map_err(|_| Error::Unsupported("skill index lock poisoned".to_owned()))
    }
}

impl SkillIndex for MemoryIndex {
    fn rebuild(&self, records: &[SkillRecord]) -> Result<()> {
        let mut guard = self.write()?;
        let mut next = BTreeMap::new();
        for record in records {
            let reuse = guard
                .get(&record.name)
                .filter(|old| old.content_hash == record.content_hash)
                .cloned();
            next.insert(record.name.clone(), reuse.unwrap_or_else(|| record.clone()));
        }
        *guard = next;
        Ok(())
    }

    fn records(&self) -> Result<Vec<SkillRecord>> {
        Ok(self.read()?.values().cloned().collect())
    }

    fn get(&self, name: &str) -> Result<Option<SkillRecord>> {
        Ok(self.read()?.get(name).cloned())
    }

    fn names(&self) -> Result<Vec<String>> {
        Ok(self.read()?.keys().cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ContentHash;

    fn record(name: &str, description: &str, source: &str) -> SkillRecord {
        SkillRecord::new(name, description, ContentHash::of(source))
    }

    #[test]
    fn rebuild_replaces_and_sorts() {
        let index = MemoryIndex::new();
        index
            .rebuild(&[record("zeta", "z", "z"), record("alpha", "a", "a")])
            .unwrap();
        assert_eq!(index.names().unwrap(), vec!["alpha", "zeta"]);
        assert_eq!(index.get("alpha").unwrap().unwrap().description, "a");
        assert!(index.get("missing").unwrap().is_none());

        index.rebuild(&[record("beta", "b", "b")]).unwrap();
        assert_eq!(index.names().unwrap(), vec!["beta"]);
        assert_eq!(index.records().unwrap().len(), 1);
    }

    #[test]
    fn unchanged_content_hash_keeps_the_existing_entry() {
        let index = MemoryIndex::new();
        let first = record("alpha", "a", "a");
        index.rebuild(std::slice::from_ref(&first)).unwrap();
        let same_hash = record("alpha", "changed description", "a");
        index.rebuild(&[same_hash]).unwrap();
        assert_eq!(index.get("alpha").unwrap().unwrap(), first);
    }

    #[test]
    fn changed_content_hash_replaces_the_record() {
        let index = MemoryIndex::new();
        index.rebuild(&[record("alpha", "a", "a")]).unwrap();
        let changed = record("alpha", "a", "b");
        index.rebuild(std::slice::from_ref(&changed)).unwrap();
        assert_eq!(index.get("alpha").unwrap().unwrap(), changed);
    }
}
