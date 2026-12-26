//! Ready-made policies and configured [`SkillEngine`] presets.
//!
//! Presets only wire policies together; every policy remains replaceable via
//! the `with_*` builders on [`SkillEngine`].

use crate::error::Result;
use crate::index::MemoryIndex;
use crate::lexical::{LexicalConfig, LexicalRetriever, NoRetrieval};
use crate::model::SkillRecord;
use crate::render::{CompactCatalogRenderer, FullCatalogRenderer, OnDemandRenderer};
use crate::system::SkillEngine;
use crate::traits::SkillDiscovery;

/// Discovery adapter returning a fixed list of records.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StaticDiscovery {
    records: Vec<SkillRecord>,
}

impl StaticDiscovery {
    /// Build a static discovery from records in discovery order.
    pub fn new(records: impl IntoIterator<Item = SkillRecord>) -> Self {
        Self {
            records: records.into_iter().collect(),
        }
    }

    /// The configured records.
    pub fn records(&self) -> &[SkillRecord] {
        &self.records
    }
}

impl From<Vec<SkillRecord>> for StaticDiscovery {
    fn from(records: Vec<SkillRecord>) -> Self {
        Self { records }
    }
}

impl SkillDiscovery for StaticDiscovery {
    fn discover(&self) -> Result<Vec<SkillRecord>> {
        Ok(self.records.clone())
    }
}

/// Preset: current `<available_skills>` render, exact bytes. Lookup is
/// exact-name through the catalog; retrieval returns no hits.
pub fn catalog<D>(discovery: D) -> SkillEngine<D, MemoryIndex, NoRetrieval, FullCatalogRenderer>
where
    D: SkillDiscovery,
{
    SkillEngine::new(
        discovery,
        MemoryIndex::new(),
        NoRetrieval,
        FullCatalogRenderer,
    )
}

/// Preset: compact name listing plus guidance, with lexical retrieval for
/// queries.
pub fn on_demand<D>(discovery: D) -> SkillEngine<D, MemoryIndex, LexicalRetriever, OnDemandRenderer>
where
    D: SkillDiscovery,
{
    SkillEngine::new(
        discovery,
        MemoryIndex::new(),
        LexicalRetriever::new(LexicalConfig::default()),
        OnDemandRenderer,
    )
}

/// Preset: compact clipped-description catalog plus lexical retrieval with a
/// caller-supplied configuration.
pub fn lexical<D>(
    discovery: D,
    config: LexicalConfig,
) -> SkillEngine<D, MemoryIndex, LexicalRetriever, CompactCatalogRenderer>
where
    D: SkillDiscovery,
{
    SkillEngine::new(
        discovery,
        MemoryIndex::new(),
        LexicalRetriever::new(config),
        CompactCatalogRenderer,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ContentHash, RetrieveRequest, SkillRecord};

    fn records() -> Vec<SkillRecord> {
        vec![
            SkillRecord::new(
                "release",
                "Cut a tagged release",
                ContentHash::of("release"),
            )
            .tag("git"),
            SkillRecord::new("review", "Review a pull request", ContentHash::of("review"))
                .tag("pr"),
        ]
    }

    #[test]
    fn catalog_preset_renders_and_has_no_retrieval() {
        let engine = catalog(StaticDiscovery::new(records()));
        let catalog = engine.refresh().unwrap();
        let rendered = engine.render(&catalog, None).unwrap();
        assert_eq!(
            rendered.text,
            "\n\n<available_skills>\n- release: Cut a tagged release\n- review: Review a pull request\n</available_skills>"
        );
        assert!(
            engine
                .retrieve(&catalog, &RetrieveRequest::new("release"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn on_demand_preset_uses_name_listing_and_lexical_search() {
        let engine = on_demand(StaticDiscovery::new(records()));
        let catalog = engine.refresh().unwrap();
        let rendered = engine.render(&catalog, None).unwrap();
        assert!(rendered.text.contains("- release [git]"));
        assert!(!rendered.text.contains("Cut a tagged release"));
        let hits = engine
            .retrieve(&catalog, &RetrieveRequest::new("tagged release"))
            .unwrap();
        assert_eq!(hits[0].name, "release");
    }

    #[test]
    fn lexical_preset_uses_compact_renderer_and_custom_config() {
        let engine = lexical(StaticDiscovery::new(records()), LexicalConfig::default());
        let catalog = engine.refresh().unwrap();
        let rendered = engine.render(&catalog, None).unwrap();
        assert!(rendered.text.contains("- release: Cut a tagged release"));
        assert!(rendered.chars <= crate::render::DEFAULT_COMPACT_BUDGET_CHARS);
    }

    #[test]
    fn with_builders_swap_policies() {
        let engine = catalog(StaticDiscovery::new(records()))
            .with_retriever(LexicalRetriever::new(LexicalConfig::default()))
            .with_renderer(CompactCatalogRenderer);
        let catalog = engine.refresh().unwrap();
        assert!(
            engine
                .render(&catalog, None)
                .unwrap()
                .text
                .contains("- release:")
        );
        let hits = engine
            .retrieve(&catalog, &RetrieveRequest::new("release"))
            .unwrap();
        assert_eq!(hits[0].name, "release");
    }
}
