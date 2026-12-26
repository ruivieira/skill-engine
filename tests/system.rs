use skill_engine::traits::SkillIndex;
use skill_engine::{
    CallbackLoader, ContentHash, Error, LoadedSkill, RetrieveRequest, SkillEngine, SkillLoader,
    SkillRecord, SkillScope, StaticDiscovery, on_demand,
};

fn records() -> Vec<SkillRecord> {
    vec![
        SkillRecord::new(
            "release",
            "Cut a tagged release",
            ContentHash::of("release body"),
        )
        .body("release body")
        .tag("git")
        .scope(SkillScope::User),
        SkillRecord::new(
            "review",
            "Review a pull request",
            ContentHash::of("review body"),
        )
        .body("review body")
        .scope(SkillScope::User),
    ]
}

#[test]
fn refresh_builds_catalog_and_index_and_rendition_retrieval_work() {
    let engine = on_demand(StaticDiscovery::new(records()));
    let catalog = engine.refresh().unwrap();
    assert_eq!(catalog.len(), 2);
    assert_eq!(engine.index().names().unwrap(), vec!["release", "review"]);
    assert_eq!(engine.catalog().unwrap(), catalog);

    let rendered = engine.render(&catalog, None).unwrap();
    assert!(rendered.text.contains("- release [git]"));
    assert!(rendered.text.contains("- review"));

    let hits = engine
        .retrieve(&catalog, &RetrieveRequest::new("tagged release"))
        .unwrap();
    assert_eq!(hits[0].name, "release");
}

#[test]
fn callback_loader_returns_body_and_rejects_hash_mismatch() {
    let record = records().remove(0);
    let good =
        CallbackLoader::new(|record: &SkillRecord| Ok(record.body.clone().unwrap_or_default()));
    let loaded: LoadedSkill = good.load(&record).unwrap();
    assert_eq!(loaded.body, "release body");
    assert_eq!(loaded.record, record);

    let bad = CallbackLoader::new(|_record: &SkillRecord| Ok("tampered body".to_owned()));
    let error = bad.load(&record).unwrap_err();
    assert!(matches!(error, Error::InvalidInput(_)));
    assert!(error.to_string().contains("content hash mismatch"));
}

#[test]
fn loader_not_found_is_an_error() {
    let record = records().remove(0);
    let missing =
        CallbackLoader::new(|_record: &SkillRecord| Err(Error::NotFound("absent".to_owned())));
    assert!(matches!(missing.load(&record), Err(Error::NotFound(_))));
}

#[test]
fn with_builders_compose_and_swap_policies() {
    let discovery = StaticDiscovery::new(records());
    let engine = SkillEngine::new(
        discovery,
        skill_engine::MemoryIndex::new(),
        skill_engine::NoRetrieval,
        skill_engine::FullCatalogRenderer,
    )
    .with_retriever(skill_engine::LexicalRetriever::new(
        skill_engine::LexicalConfig::default(),
    ))
    .with_renderer(skill_engine::OnDemandRenderer);
    let catalog = engine.refresh().unwrap();
    assert!(
        engine
            .render(&catalog, None)
            .unwrap()
            .text
            .contains("- release")
    );
    assert_eq!(
        engine.retriever().config().default_limit,
        skill_engine::DEFAULT_RETRIEVE_LIMIT
    );
    assert!(!engine.discovery().records().is_empty());
}

#[test]
fn last_discovered_record_wins_and_index_matches_catalog() {
    let engine = on_demand(StaticDiscovery::new([
        SkillRecord::new("same", "first", ContentHash::of("1")),
        SkillRecord::new("same", "last", ContentHash::of("2")),
    ]));
    let catalog = engine.refresh().unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog.get("same").unwrap().description, "last");
    assert_eq!(engine.index().records().unwrap().len(), 1);
}

#[test]
fn empty_discovery_yields_empty_catalog_and_no_hits() {
    let engine = on_demand(StaticDiscovery::new(Vec::new()));
    let catalog = engine.refresh().unwrap();
    assert!(catalog.is_empty());
    let rendered = engine.render(&catalog, None).unwrap();
    assert_eq!(
        rendered.text,
        "\n\n<available_skills>\nNo skills available.\n</available_skills>"
    );
    assert!(
        engine
            .retrieve(&catalog, &RetrieveRequest::new("anything"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn render_uses_supplied_catalog_not_index() {
    let engine = on_demand(StaticDiscovery::new(records()));
    let catalog = engine.refresh().unwrap();
    let other = skill_engine::Catalog::from_records([SkillRecord::new(
        "extra",
        "Extra skill",
        ContentHash::of("extra"),
    )])
    .unwrap();
    let rendered = engine.render(&other, None).unwrap();
    assert!(rendered.text.contains("- extra"));
    assert!(!rendered.text.contains("- release"));
    assert_eq!(engine.catalog().unwrap(), catalog);
}
