#![cfg(feature = "harness")]

use skill_engine::harness::{
    Answer, CHECK_CATALOG_GOLDEN, CHECK_DETERMINISTIC_RENDER, CHECK_LOADER_HASH,
    CHECK_REFERENCES_RESOLVE, CHECK_TRUST_FILTER, Case, CharsPer4, Clock, FixedClock, Fixture,
    Host, InvariantReport, SCENARIO_MIGRATION, SCENARIO_RELEASE, SCENARIO_REVIEW, TokenCounter,
    check_catalog_golden, check_deterministic_render, check_loader_hashes,
    check_references_resolve, check_trust_filter, run_cases, verify_invariants,
};
use skill_engine::traits::{CatalogRenderer, SkillRetriever};
use skill_engine::{
    CallbackLoader, ContentHash, Error, LexicalConfig, LexicalRetriever, RetrieveRequest,
    SkillEngine, SkillHit, SkillRecord, SkillTrust, StaticDiscovery, TrustFilter, catalog,
    on_demand,
};

fn body_loader(
    fixture: &Fixture,
) -> CallbackLoader<impl Fn(&SkillRecord) -> skill_engine::Result<String>> {
    let records: Vec<SkillRecord> = fixture.records().to_vec();
    CallbackLoader::new(move |record: &SkillRecord| {
        record
            .body
            .clone()
            .or_else(|| {
                records
                    .iter()
                    .find(|candidate| candidate.name == record.name)
                    .and_then(|candidate| candidate.body.clone())
            })
            .ok_or_else(|| Error::NotFound(record.name.clone()))
    })
}

/// Host that renders the catalog, searches, loads the top hit and answers
/// with the loaded skill body.
struct SearchHost;

impl Host for SearchHost {
    fn answer(
        &self,
        session: &mut skill_engine::harness::HarnessSession<'_>,
        query: &str,
    ) -> skill_engine::Result<Answer> {
        let _ = session.render(None)?;
        let hits = session.retrieve(query)?;
        let Some(top) = hits.first() else {
            return Ok(Answer::new("no skill found"));
        };
        let loaded = session.load(&top.name)?;
        Ok(Answer::new(format!(
            "skill {}: {}",
            loaded.record.name, loaded.body
        )))
    }
}

/// Host that only renders and loads the queried skill name, like the default
/// `catalog` preset.
struct CatalogHost;

impl Host for CatalogHost {
    fn answer(
        &self,
        session: &mut skill_engine::harness::HarnessSession<'_>,
        query: &str,
    ) -> skill_engine::Result<Answer> {
        let _ = session.render(None)?;
        let loaded = session.load(query)?;
        Ok(Answer::new(format!(
            "skill {}: {}",
            loaded.record.name, loaded.body
        )))
    }
}

struct ExpandingHost;

impl Host for ExpandingHost {
    fn expand_query(&self, query: &str) -> skill_engine::Result<String> {
        Ok(query.replace("ship", "release"))
    }

    fn answer(
        &self,
        session: &mut skill_engine::harness::HarnessSession<'_>,
        query: &str,
    ) -> skill_engine::Result<Answer> {
        let hits = session.retrieve(query)?;
        let Some(top) = hits.first() else {
            return Ok(Answer::new("none"));
        };
        let loaded = session.load(&top.name)?;
        Ok(Answer::new(format!("{}: {}", top.name, loaded.body)))
    }
}

#[test]
fn fixture_default_corpus_is_complete_and_expands() {
    let fixture = Fixture::new();
    assert_eq!(fixture.len(), 6);
    assert!(
        fixture
            .records()
            .iter()
            .any(|r| r.scope == skill_engine::SkillScope::Builtin)
    );
    assert!(
        fixture
            .records()
            .iter()
            .any(|r| r.scope == skill_engine::SkillScope::User)
    );
    assert!(
        fixture
            .records()
            .iter()
            .any(|r| r.scope == skill_engine::SkillScope::Project)
    );
    assert!(
        fixture
            .records()
            .iter()
            .any(|r| r.trust == SkillTrust::Untrusted)
    );
    assert!(fixture.records().iter().any(|r| !r.requires.is_empty()));
    assert!(fixture.records().iter().any(|r| !r.tags.is_empty()));
    let expanded = fixture.expanded(20);
    assert_eq!(expanded.len(), 126);
    assert_eq!(expanded, fixture.expanded(20));
    let cases = fixture.cases();
    assert_eq!(cases.len(), 6);
    assert_eq!(cases[0].gold, vec![SCENARIO_RELEASE]);
}

#[test]
fn run_cases_measures_selection_mrr_loads_and_task_success() {
    let fixture = Fixture::new();
    let engine = on_demand(StaticDiscovery::new(fixture.records().to_vec()));
    let loader = body_loader(&fixture);
    let cases = fixture.cases();
    let report = run_cases(&cases, &SearchHost, &engine, &loader).unwrap();

    assert!(report.passed());
    assert_eq!(report.metrics.answers, cases.len());
    assert_eq!(report.metrics.correct, cases.len());
    assert_eq!(report.metrics.accuracy, 1.0);
    assert_eq!(report.metrics.selection_accuracy, 1.0);
    assert_eq!(report.metrics.mrr_at_k, 1.0);
    assert_eq!(report.metrics.load_calls, cases.len());
    assert_eq!(report.metrics.render_calls, cases.len());
    assert_eq!(report.metrics.search_calls, cases.len());
    assert_eq!(report.metrics.index_size, fixture.len());
    let rendered = engine.render(&engine.catalog().unwrap(), None).unwrap();
    assert_eq!(report.metrics.prefix_chars, rendered.chars * cases.len());
    assert_eq!(
        report.metrics.prefix_tokens,
        rendered
            .chars
            .div_ceil(skill_engine::harness::CHARS_PER_TOKEN)
            * cases.len()
    );
    assert!(report.metrics.loaded_body_tokens > 0);
    assert!(report.results.iter().all(|result| result.correct));
    assert_eq!(report.results[0].selected[0], SCENARIO_RELEASE);
    assert_eq!(report.counters.tool_calls, cases.len() * 3);
}

#[test]
fn catalog_preset_run_counts_direct_loads_not_retrieval() {
    let fixture = Fixture::new();
    let engine = catalog(StaticDiscovery::new(fixture.records().to_vec()));
    let loader = body_loader(&fixture);
    let case = Case::new(SCENARIO_RELEASE, [SCENARIO_RELEASE]);
    let report = run_cases(&[case], &CatalogHost, &engine, &loader).unwrap();
    assert!(report.passed());
    assert_eq!(report.metrics.search_calls, 0);
    assert_eq!(report.metrics.load_calls, 1);
    assert_eq!(report.metrics.selection_accuracy, 1.0);
    assert_eq!(report.metrics.mrr_at_k, 1.0);
    assert_eq!(report.results[0].selected, vec![SCENARIO_RELEASE]);
}

#[test]
fn host_query_expansion_feeds_retrieval() {
    let fixture = Fixture::new();
    let engine = on_demand(StaticDiscovery::new(fixture.records().to_vec()));
    let loader = body_loader(&fixture);
    let case = Case::new("ship notes", [SCENARIO_RELEASE]);
    let report = run_cases(&[case], &ExpandingHost, &engine, &loader).unwrap();
    assert!(report.passed(), "{report:?}");
    assert_eq!(report.results[0].selected[0], SCENARIO_RELEASE);
}

#[test]
fn run_cases_is_deterministic_except_elapsed_ms() {
    let fixture = Fixture::new();
    let engine = on_demand(StaticDiscovery::new(fixture.records().to_vec()));
    let loader = body_loader(&fixture);
    let cases = fixture.cases();
    let first = run_cases(&cases, &SearchHost, &engine, &loader).unwrap();
    let second = run_cases(&cases, &SearchHost, &engine, &loader).unwrap();
    let mut first_metrics = first.metrics.clone();
    let mut second_metrics = second.metrics.clone();
    first_metrics.elapsed_ms = 0;
    second_metrics.elapsed_ms = 0;
    assert_eq!(first_metrics, second_metrics);
    assert_eq!(first.results, second.results);
    assert_eq!(first.counters, second.counters);
}

#[test]
fn case_checker_and_exact_grading() {
    let exact = Case::exact("q", ["gold"], "gold answer");
    assert!(exact.is_correct(&Answer::new("gold answer")));
    assert!(!exact.is_correct(&Answer::new("gold answer!")));
    let checked = Case::new("q", ["gold"]).with_checker(|answer| answer.as_str().len() == 4);
    assert!(checked.is_correct(&Answer::new("four")));
}

#[test]
fn verify_invariants_passes_for_on_demand_engine() {
    let fixture = Fixture::new();
    let engine = on_demand(StaticDiscovery::new(fixture.records().to_vec()));
    let loader = body_loader(&fixture);
    let report: InvariantReport = verify_invariants(&engine, &loader, &fixture).unwrap();
    assert!(report.passed(), "{:?}", report.failed().collect::<Vec<_>>());
    assert_eq!(report.checks.len(), 5);
    for name in [
        CHECK_DETERMINISTIC_RENDER,
        CHECK_REFERENCES_RESOLVE,
        CHECK_LOADER_HASH,
        CHECK_TRUST_FILTER,
        CHECK_CATALOG_GOLDEN,
    ] {
        assert!(report.check(name).unwrap().passed, "{name} failed");
    }
}

#[test]
fn verify_invariants_passes_for_catalog_preset() {
    let fixture = Fixture::new();
    let engine = catalog(StaticDiscovery::new(fixture.records().to_vec()));
    let loader = body_loader(&fixture);
    let report = verify_invariants(&engine, &loader, &fixture).unwrap();
    assert!(report.passed(), "{:?}", report.failed().collect::<Vec<_>>());
}

#[test]
fn tampered_loader_fails_loader_hash_check() {
    let fixture = Fixture::new();
    let engine = on_demand(StaticDiscovery::new(fixture.records().to_vec()));
    let tampered = CallbackLoader::new(|_record: &SkillRecord| Ok("tampered".to_owned()));
    let report = verify_invariants(&engine, &tampered, &fixture).unwrap();
    assert!(!report.passed());
    let check = report.check(CHECK_LOADER_HASH).unwrap();
    assert!(!check.passed);
    assert!(check.detail.contains("failed") || check.detail.contains("mismatch"));
}

/// Retriever that ignores the trust filter and always returns an untrusted
/// skill, so the trust invariant has something to catch.
struct LeakyRetriever;

impl SkillRetriever for LeakyRetriever {
    fn retrieve(
        &self,
        records: &[SkillRecord],
        _request: &RetrieveRequest,
    ) -> skill_engine::Result<Vec<SkillHit>> {
        Ok(records
            .iter()
            .filter(|record| record.trust == SkillTrust::Untrusted)
            .map(|record| SkillHit {
                name: record.name.clone(),
                score: 1.0,
                matched_fields: vec![skill_engine::MatchField::Name],
            })
            .collect())
    }
}

#[test]
fn trust_invariant_catches_a_leaky_retriever() {
    let fixture = Fixture::new();
    let engine =
        on_demand(StaticDiscovery::new(fixture.records().to_vec())).with_retriever(LeakyRetriever);
    let check = check_trust_filter(&engine).unwrap();
    assert!(!check.passed);
    assert!(check.detail.contains("untrusted"));
}

#[test]
fn deterministic_render_check_catches_changing_renderer() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ToggleRenderer {
        calls: AtomicUsize,
    }

    impl CatalogRenderer for ToggleRenderer {
        fn render(
            &self,
            catalog: &skill_engine::Catalog,
            _budget_chars: Option<usize>,
        ) -> skill_engine::Result<skill_engine::RenderedCatalog> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let text = format!("{call}:{}", catalog.names().join(","));
            Ok(skill_engine::RenderedCatalog {
                chars: text.chars().count(),
                text,
                included: catalog.names(),
                omitted: 0,
            })
        }
    }

    let engine = on_demand(StaticDiscovery::new(Fixture::new().records().to_vec())).with_renderer(
        ToggleRenderer {
            calls: AtomicUsize::new(0),
        },
    );
    let check = check_deterministic_render(&engine).unwrap();
    assert!(!check.passed);
    assert!(check.detail.contains("byte-identical"));
}

#[test]
fn references_check_passes_and_loader_check_passes_directly() {
    let fixture = Fixture::new();
    let engine = on_demand(StaticDiscovery::new(fixture.records().to_vec()));
    assert!(check_references_resolve(&engine).unwrap().passed);
    let loader = body_loader(&fixture);
    assert!(
        check_loader_hashes(fixture.records(), &loader)
            .unwrap()
            .passed
    );
    assert!(check_catalog_golden().unwrap().passed);
}

#[test]
fn untrusted_skill_is_findable_only_with_trust_all() {
    let fixture = Fixture::new();
    let records = fixture.records().to_vec();
    let retriever = LexicalRetriever::new(LexicalConfig::default());
    let all = retriever
        .retrieve(&records, &RetrieveRequest::new("database migration"))
        .unwrap();
    assert!(all.iter().any(|hit| hit.name == SCENARIO_MIGRATION));
    let trusted = retriever
        .retrieve(
            &records,
            &RetrieveRequest::new("database migration").trust(TrustFilter::TrustedOnly),
        )
        .unwrap();
    assert!(trusted.iter().all(|hit| hit.name != SCENARIO_MIGRATION));
    assert_eq!(
        fixture
            .records()
            .iter()
            .find(|record| record.name == SCENARIO_REVIEW)
            .unwrap()
            .content_hash,
        ContentHash::of(
            fixture
                .records()
                .iter()
                .find(|record| record.name == SCENARIO_REVIEW)
                .unwrap()
                .body
                .as_deref()
                .unwrap()
                .as_bytes()
        )
    );
}

#[test]
fn fixed_clock_is_deterministic() {
    let clock = FixedClock::new(0, 1_000);
    let mut values = Vec::new();
    for _ in 0..3 {
        values.push(clock.now_ms());
    }
    assert_eq!(values, vec![0, 1_000, 2_000]);
    assert_eq!(CharsPer4.count("12345"), 2);
}

#[test]
fn engine_accessors_expose_policies() {
    let engine = SkillEngine::new(
        StaticDiscovery::new(Vec::new()),
        skill_engine::MemoryIndex::new(),
        skill_engine::NoRetrieval,
        skill_engine::FullCatalogRenderer,
    );
    assert!(
        engine
            .retriever()
            .retrieve(&[], &RetrieveRequest::new("x"))
            .unwrap()
            .is_empty()
    );
    let _ = engine.renderer();
    let _ = engine.discovery();
    let _ = engine.index();
}
