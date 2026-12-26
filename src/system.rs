//! Composition of discovery, indexing, retrieval and rendering into a
//! [`SkillEngine`].

use crate::error::Result;
use crate::model::{Catalog, RenderedCatalog, RetrieveRequest, SkillHit};
use crate::traits::{CatalogRenderer, SkillDiscovery, SkillIndex, SkillRetriever};

/// A skill system composed of a discovery adapter, an index, a retriever and
/// a catalog renderer.
#[derive(Clone, Debug)]
pub struct SkillEngine<D, I, R, C> {
    discovery: D,
    index: I,
    retriever: R,
    renderer: C,
}

impl<D, I, R, C> SkillEngine<D, I, R, C> {
    /// Compose an engine from its parts.
    pub fn new(discovery: D, index: I, retriever: R, renderer: C) -> Self {
        Self {
            discovery,
            index,
            retriever,
            renderer,
        }
    }

    /// Access the discovery adapter.
    pub fn discovery(&self) -> &D {
        &self.discovery
    }

    /// Access the index.
    pub fn index(&self) -> &I {
        &self.index
    }

    /// Access the retriever.
    pub fn retriever(&self) -> &R {
        &self.retriever
    }

    /// Access the renderer.
    pub fn renderer(&self) -> &C {
        &self.renderer
    }

    /// Swap the discovery adapter.
    pub fn with_discovery<D2>(self, discovery: D2) -> SkillEngine<D2, I, R, C> {
        SkillEngine {
            discovery,
            index: self.index,
            retriever: self.retriever,
            renderer: self.renderer,
        }
    }

    /// Swap the index.
    pub fn with_index<I2>(self, index: I2) -> SkillEngine<D, I2, R, C> {
        SkillEngine {
            discovery: self.discovery,
            index,
            retriever: self.retriever,
            renderer: self.renderer,
        }
    }

    /// Swap the retriever.
    pub fn with_retriever<R2>(self, retriever: R2) -> SkillEngine<D, I, R2, C> {
        SkillEngine {
            discovery: self.discovery,
            index: self.index,
            retriever,
            renderer: self.renderer,
        }
    }

    /// Swap the catalog renderer.
    pub fn with_renderer<C2>(self, renderer: C2) -> SkillEngine<D, I, R, C2> {
        SkillEngine {
            discovery: self.discovery,
            index: self.index,
            retriever: self.retriever,
            renderer,
        }
    }
}

impl<D, I, R, C> SkillEngine<D, I, R, C>
where
    D: SkillDiscovery,
    I: SkillIndex,
    R: SkillRetriever,
    C: CatalogRenderer,
{
    /// Discover records, build the catalog (last record wins on a name
    /// collision), rebuild the index and return the catalog.
    pub fn refresh(&self) -> Result<Catalog> {
        let catalog = Catalog::from_records(self.discovery.discover()?)?;
        self.index.rebuild(&catalog.records())?;
        Ok(catalog)
    }

    /// Read the indexed catalog.
    pub fn catalog(&self) -> Result<Catalog> {
        Catalog::from_records(self.index.records()?)
    }

    /// Render `catalog` with the configured renderer.
    pub fn render(
        &self,
        catalog: &Catalog,
        budget_chars: Option<usize>,
    ) -> Result<RenderedCatalog> {
        self.renderer.render(catalog, budget_chars)
    }

    /// Retrieve ranked skills from `catalog`.
    pub fn retrieve(&self, catalog: &Catalog, request: &RetrieveRequest) -> Result<Vec<SkillHit>> {
        self.retriever.retrieve(&catalog.records(), request)
    }
}
