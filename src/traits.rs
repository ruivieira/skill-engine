//! Replaceable policies: discovery, indexing, retrieval, rendering and loading.

use crate::error::{Error, Result};
use crate::model::{
    Catalog, ContentHash, LoadedSkill, RenderedCatalog, RetrieveRequest, SkillHit, SkillRecord,
};

/// Host adapter supply of discovered skill records.
pub trait SkillDiscovery: Send + Sync {
    /// Return discovered records in discovery order (later records win on
    /// name collisions).
    fn discover(&self) -> Result<Vec<SkillRecord>>;
}

/// Local index of skill records keyed by name and content hash.
pub trait SkillIndex: Send + Sync {
    /// Replace the indexed records.
    fn rebuild(&self, records: &[SkillRecord]) -> Result<()>;

    /// Indexed records sorted by name.
    fn records(&self) -> Result<Vec<SkillRecord>>;

    /// Look up one indexed record by name.
    fn get(&self, name: &str) -> Result<Option<SkillRecord>>;

    /// Indexed record names sorted by name.
    fn names(&self) -> Result<Vec<String>>;
}

/// Ranking policy for queries over a catalog.
pub trait SkillRetriever: Send + Sync {
    /// Rank records for `request`.
    fn retrieve(&self, records: &[SkillRecord], request: &RetrieveRequest)
    -> Result<Vec<SkillHit>>;
}

/// Policy rendering a catalog for the static prompt prefix or a runtime
/// listing.
pub trait CatalogRenderer: Send + Sync {
    /// Render `catalog` within an optional character budget.
    fn render(&self, catalog: &Catalog, budget_chars: Option<usize>) -> Result<RenderedCatalog>;
}

/// Policy loading a skill body from its record.
pub trait SkillLoader: Send + Sync {
    /// Load the body for `record`.
    fn load(&self, record: &SkillRecord) -> Result<LoadedSkill>;
}

/// Loader wrapping a host callback that returns the skill body. The engine
/// verifies the body hash against [`SkillRecord::content_hash`].
pub struct CallbackLoader<F> {
    callback: F,
}

impl<F> CallbackLoader<F> {
    /// Wrap `callback`, which returns the skill body for a record.
    pub fn new(callback: F) -> Self {
        Self { callback }
    }
}

impl<F> Clone for CallbackLoader<F>
where
    F: Clone,
{
    fn clone(&self) -> Self {
        Self {
            callback: self.callback.clone(),
        }
    }
}

impl<F> std::fmt::Debug for CallbackLoader<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallbackLoader").finish()
    }
}

/// Verify that `body` hashes to `record.content_hash`.
pub fn verify_loaded_body(record: &SkillRecord, body: &str) -> Result<()> {
    let actual = ContentHash::of(body.as_bytes());
    if actual != record.content_hash {
        return Err(Error::InvalidInput(format!(
            "content hash mismatch for skill {}: expected {}, got {actual}",
            record.name, record.content_hash
        )));
    }
    Ok(())
}

impl<F> SkillLoader for CallbackLoader<F>
where
    F: Fn(&SkillRecord) -> Result<String> + Send + Sync,
{
    fn load(&self, record: &SkillRecord) -> Result<LoadedSkill> {
        let body = (self.callback)(record)?;
        verify_loaded_body(record, &body)?;
        Ok(LoadedSkill {
            record: record.clone(),
            body,
        })
    }
}
