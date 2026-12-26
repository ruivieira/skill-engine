use skill_engine::traits::SkillRetriever;
use skill_engine::{
    ContentHash, LexicalConfig, LexicalRetriever, MatchField, NoRetrieval, RetrieveRequest,
    SkillRecord, SkillTrust, TrustFilter,
};

fn record(name: &str, description: &str, tags: &[&str], body: &str) -> SkillRecord {
    let hash = ContentHash::of(body.as_bytes());
    SkillRecord::new(name, description, hash)
        .body(body)
        .tags(tags.to_vec())
}

fn corpus() -> Vec<SkillRecord> {
    vec![
        record(
            "git-release",
            "Cut a tagged release and open the changelog pull request",
            &["git", "release"],
            "Tag the commit after reading the changelog.",
        ),
        record(
            "code-review",
            "Review a pull request for correctness and style",
            &["review", "pr"],
            "Read the diff and comment on risks.",
        ),
        record(
            "sql-migration",
            "Write a database schema migration",
            &["sql", "database"],
            "Create a migration file and test it.",
        ),
    ]
}

fn names(hits: &[skill_engine::SkillHit]) -> Vec<&str> {
    hits.iter().map(|hit| hit.name.as_str()).collect()
}

#[test]
fn bm25_ranks_matching_fields_and_reports_matched_fields() {
    let retriever = LexicalRetriever::new(LexicalConfig::default());
    let hits = retriever
        .retrieve(&corpus(), &RetrieveRequest::new("release tagged changelog"))
        .unwrap();
    assert_eq!(hits[0].name, "git-release");
    assert!(hits[0].score.is_finite());
    assert_eq!(
        hits[0].matched_fields,
        vec![MatchField::Name, MatchField::Description, MatchField::Tags]
    );
}

#[test]
fn field_weights_give_name_over_tags_over_description() {
    let records = vec![
        record("alpha", "one two", &["t1", "t2"], "body"),
        record("beta", "alpha two", &["t1", "t2"], "body"),
        record("gamma", "one two", &["alpha", "t2"], "body"),
    ];
    let retriever = LexicalRetriever::new(LexicalConfig::default());
    let hits = retriever
        .retrieve(&records, &RetrieveRequest::new("alpha"))
        .unwrap();
    assert_eq!(names(&hits), vec!["alpha", "gamma", "beta"]);
    assert!(hits[0].score > hits[1].score);
    assert!(hits[1].score > hits[2].score);
}

#[test]
fn body_is_off_by_default_and_opt_in_via_config() {
    let records = vec![record("alpha", "unrelated", &[], "rare token inside body")];
    let default_retriever = LexicalRetriever::new(LexicalConfig::default());
    assert!(
        default_retriever
            .retrieve(&records, &RetrieveRequest::new("rare"))
            .unwrap()
            .is_empty()
    );

    let body_retriever = LexicalRetriever::new(LexicalConfig::default().with_index_body(true));
    let hits = body_retriever
        .retrieve(&records, &RetrieveRequest::new("rare"))
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].matched_fields, vec![MatchField::Body]);
}

#[test]
fn identifier_and_path_queries_fall_back_to_trigrams() {
    let retriever = LexicalRetriever::new(LexicalConfig::default());
    let hits = retriever
        .retrieve(&corpus(), &RetrieveRequest::new("git-release"))
        .unwrap();
    assert_eq!(hits[0].name, "git-release");
    assert_eq!(hits[0].matched_fields, vec![MatchField::Trigram]);

    let path_hits = retriever
        .retrieve(
            &corpus(),
            &RetrieveRequest::new(".nigiri/skills/sql_migration"),
        )
        .unwrap();
    assert_eq!(path_hits[0].name, "sql-migration");
}

#[test]
fn no_token_match_still_finds_trigram_overlap() {
    let records = vec![record("alpha", "manages the database schema", &[], "body")];
    let retriever = LexicalRetriever::new(LexicalConfig::default());
    let hits = retriever
        .retrieve(&records, &RetrieveRequest::new("databse"))
        .unwrap();
    assert_eq!(names(&hits), vec!["alpha"]);
    assert_eq!(hits[0].matched_fields, vec![MatchField::Trigram]);
}

#[test]
fn trust_filter_excludes_untrusted_records() {
    let mut untrusted = record("project-skill", "cut a release", &["release"], "body");
    untrusted.trust = SkillTrust::Untrusted;
    let mut records = corpus();
    records.push(untrusted);
    let retriever = LexicalRetriever::new(LexicalConfig::default());

    let all = retriever
        .retrieve(&records, &RetrieveRequest::new("project-skill"))
        .unwrap();
    assert!(names(&all).contains(&"project-skill"));

    let restricted = retriever
        .retrieve(
            &records,
            &RetrieveRequest::new("project-skill").trust(TrustFilter::TrustedOnly),
        )
        .unwrap();
    assert!(!names(&restricted).contains(&"project-skill"));
}

#[test]
fn ties_break_by_name_and_limit_caps_results() {
    let records = vec![
        record("zeta", "same description", &[], "body"),
        record("alpha", "same description", &[], "body"),
        record("middle", "same description", &[], "body"),
    ];
    let retriever = LexicalRetriever::new(LexicalConfig::default());
    let hits = retriever
        .retrieve(&records, &RetrieveRequest::new("description").limit(2))
        .unwrap();
    assert_eq!(names(&hits), vec!["alpha", "middle"]);
    assert!(hits.iter().all(|hit| hit.score.is_finite()));
}

#[test]
fn empty_query_and_zero_limit_return_no_hits() {
    let retriever = LexicalRetriever::new(LexicalConfig::default());
    assert!(
        retriever
            .retrieve(&corpus(), &RetrieveRequest::new("   "))
            .unwrap()
            .is_empty()
    );
    assert!(
        retriever
            .retrieve(&corpus(), &RetrieveRequest::new("release").limit(0))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn no_retrieval_returns_empty() {
    assert!(
        NoRetrieval
            .retrieve(&corpus(), &RetrieveRequest::new("release"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn retrieval_is_deterministic_across_runs() {
    let retriever = LexicalRetriever::new(LexicalConfig::default());
    let request = RetrieveRequest::new("pull request release database migration").limit(10);
    let first = retriever.retrieve(&corpus(), &request).unwrap();
    for _ in 0..5 {
        assert_eq!(retriever.retrieve(&corpus(), &request).unwrap(), first);
    }
}
