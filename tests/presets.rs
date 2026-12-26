use skill_engine::traits::SkillIndex;
use skill_engine::{
    Catalog, CompactCatalogRenderer, ContentHash, LexicalConfig, RetrieveRequest, SkillRecord,
    StaticDiscovery, catalog, lexical, on_demand,
};

fn records() -> Vec<SkillRecord> {
    vec![
        SkillRecord::new(
            "release",
            "Cut a tagged release",
            ContentHash::of("release"),
        )
        .tag("git"),
        SkillRecord::new("review", "Review a pull request", ContentHash::of("review")).tag("pr"),
    ]
}

#[test]
fn catalog_preset_renders_exact_bytes_and_retrieves_nothing() {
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
fn on_demand_preset_lists_names_and_searches_lexically() {
    let engine = on_demand(StaticDiscovery::new(records()));
    let catalog = engine.refresh().unwrap();
    let rendered = engine.render(&catalog, None).unwrap();
    assert!(rendered.text.contains("- release [git]"));
    assert!(rendered.text.contains("- review [pr]"));
    assert!(!rendered.text.contains("Cut a tagged release"));
    let hits = engine
        .retrieve(&catalog, &RetrieveRequest::new("tagged release"))
        .unwrap();
    assert_eq!(hits[0].name, "release");
}

#[test]
fn lexical_preset_renders_compact_descriptions() {
    let engine = lexical(StaticDiscovery::new(records()), LexicalConfig::default());
    let catalog = engine.refresh().unwrap();
    let rendered = engine.render(&catalog, None).unwrap();
    assert!(rendered.text.contains("- release: Cut a tagged release"));
    assert!(rendered.text.contains("- review: Review a pull request"));
    assert!(rendered.chars <= skill_engine::DEFAULT_COMPACT_BUDGET_CHARS);
}

#[test]
fn with_builders_swap_policies_without_changing_discovery() {
    let engine = catalog(StaticDiscovery::new(records()))
        .with_retriever(skill_engine::LexicalRetriever::new(LexicalConfig::default()))
        .with_renderer(CompactCatalogRenderer);
    let catalog = engine.refresh().unwrap();
    assert!(
        engine
            .render(&catalog, None)
            .unwrap()
            .text
            .contains("- release:")
    );
    assert_eq!(
        engine
            .retrieve(&catalog, &RetrieveRequest::new("release"))
            .unwrap()[0]
            .name,
        "release"
    );
}

#[test]
fn static_discovery_last_record_wins_through_catalog() {
    let engine = catalog(StaticDiscovery::new([
        SkillRecord::new("same", "first", ContentHash::of("1")),
        SkillRecord::new("same", "last", ContentHash::of("2")),
    ]));
    let built = engine.refresh().unwrap();
    assert_eq!(built.len(), 1);
    assert_eq!(built.get("same").unwrap().description, "last");
    assert_eq!(
        engine.index().records().unwrap()[0].description,
        "last",
        "the index holds the deduplicated catalog"
    );
}

#[test]
fn catalog_from_records_is_sorted_and_checked() {
    let catalog = Catalog::from_records([
        SkillRecord::new("zeta", "z", ContentHash::of("z")),
        SkillRecord::new("alpha", "a", ContentHash::of("a")),
    ])
    .unwrap();
    assert_eq!(catalog.names(), vec!["alpha", "zeta"]);
    assert!(Catalog::from_records([SkillRecord::new("", "x", ContentHash::of("x"))]).is_err());
}
