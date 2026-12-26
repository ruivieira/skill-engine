//! Deterministic lexical retrieval: BM25F over weighted fields with a
//! character-trigram fallback for identifier and path queries.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::model::{
    DEFAULT_RETRIEVE_LIMIT, MatchField, RetrieveRequest, SkillHit, SkillRecord, SkillTrust,
    TrustFilter,
};
use crate::traits::SkillRetriever;

/// Weight of name matches.
pub const DEFAULT_NAME_WEIGHT: f64 = 3.0;
/// Weight of tag matches.
pub const DEFAULT_TAGS_WEIGHT: f64 = 2.0;
/// Weight of description matches.
pub const DEFAULT_DESCRIPTION_WEIGHT: f64 = 1.5;
/// Weight of body matches when body indexing is enabled.
pub const DEFAULT_BODY_WEIGHT: f64 = 0.5;
/// BM25 term-frequency saturation constant.
pub const DEFAULT_BM25_K1: f64 = 1.2;
/// BM25 field-length normalization constant.
pub const DEFAULT_BM25_B: f64 = 0.75;
/// Characters that mark an identifier or path query.
const IDENTIFIER_CHARS: [char; 4] = ['_', '-', '.', '/'];
/// Length of the character trigram fallback units.
const TRIGRAM_LEN: usize = 3;

/// Configuration for [`LexicalRetriever`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LexicalConfig {
    /// Weight of matches in the skill name.
    pub name_weight: f64,
    /// Weight of matches in skill tags.
    pub tags_weight: f64,
    /// Weight of matches in the skill description.
    pub description_weight: f64,
    /// Weight of matches in the skill body when `index_body` is enabled.
    pub body_weight: f64,
    /// BM25 term-frequency saturation.
    pub k1: f64,
    /// BM25 field-length normalization.
    pub b: f64,
    /// Limit used when a request leaves it unset.
    pub default_limit: usize,
    /// Index skill bodies. Off by default to avoid untrusted prompt-injection
    /// surface in retrieval.
    pub index_body: bool,
}

impl Default for LexicalConfig {
    fn default() -> Self {
        Self {
            name_weight: DEFAULT_NAME_WEIGHT,
            tags_weight: DEFAULT_TAGS_WEIGHT,
            description_weight: DEFAULT_DESCRIPTION_WEIGHT,
            body_weight: DEFAULT_BODY_WEIGHT,
            k1: DEFAULT_BM25_K1,
            b: DEFAULT_BM25_B,
            default_limit: DEFAULT_RETRIEVE_LIMIT,
            index_body: false,
        }
    }
}

impl LexicalConfig {
    /// Default configuration.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enable or disable body indexing.
    pub fn with_index_body(mut self, index_body: bool) -> Self {
        self.index_body = index_body;
        self
    }
}

/// BM25F retriever with a trigram fallback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LexicalRetriever {
    config: LexicalConfig,
}

impl LexicalRetriever {
    /// Create a retriever with `config`.
    pub fn new(config: LexicalConfig) -> Self {
        Self { config }
    }

    /// Access the configuration.
    pub fn config(&self) -> &LexicalConfig {
        &self.config
    }
}

/// Deterministically tokenize text: split on non-alphanumerics and camelCase
/// boundaries, lowercase Unicode.
pub fn tokenize(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut previous: Option<char> = None;

    for (index, &ch) in chars.iter().enumerate() {
        if !ch.is_alphanumeric() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            previous = None;
            continue;
        }
        if let Some(prev) = previous {
            let lower_to_upper = prev.is_lowercase() && ch.is_uppercase();
            let acronym_end = prev.is_uppercase()
                && ch.is_uppercase()
                && chars.get(index + 1).is_some_and(|next| next.is_lowercase());
            if (lower_to_upper || acronym_end) && !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        }
        for lowered in ch.to_lowercase() {
            current.push(lowered);
        }
        previous = Some(ch);
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn trigrams(text: &str) -> HashSet<String> {
    let lowered: Vec<char> = text.to_lowercase().chars().collect();
    if lowered.is_empty() {
        return HashSet::new();
    }
    if lowered.len() < TRIGRAM_LEN {
        return HashSet::from([lowered.into_iter().collect()]);
    }
    lowered
        .windows(TRIGRAM_LEN)
        .map(|window| window.iter().collect())
        .collect()
}

#[derive(Clone, Copy, Debug, Default)]
struct FieldFreqs {
    name: u32,
    description: u32,
    tags: u32,
    body: u32,
}

impl FieldFreqs {
    fn total(&self) -> u32 {
        self.name + self.description + self.tags + self.body
    }
}

struct DocTokens {
    len_name: usize,
    len_description: usize,
    len_tags: usize,
    len_body: usize,
    freqs: HashMap<String, FieldFreqs>,
}

impl DocTokens {
    fn build(record: &SkillRecord, index_body: bool) -> Self {
        let mut freqs: HashMap<String, FieldFreqs> = HashMap::new();
        let name_tokens = tokenize(&record.name);
        let description_tokens = tokenize(&record.description);
        let tag_tokens: Vec<String> = record.tags.iter().flat_map(|tag| tokenize(tag)).collect();
        let body_tokens = if index_body {
            record.body.as_deref().map(tokenize).unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut add = |tokens: &[String], field: fn(&mut FieldFreqs) -> &mut u32| {
            for token in tokens {
                *field(freqs.entry(token.clone()).or_default()) += 1;
            }
        };
        add(&name_tokens, |freqs| &mut freqs.name);
        add(&description_tokens, |freqs| &mut freqs.description);
        add(&tag_tokens, |freqs| &mut freqs.tags);
        add(&body_tokens, |freqs| &mut freqs.body);
        Self {
            len_name: name_tokens.len(),
            len_description: description_tokens.len(),
            len_tags: tag_tokens.len(),
            len_body: body_tokens.len(),
            freqs,
        }
    }
}

fn field_norm(len: usize, avg: f64, b: f64) -> f64 {
    if avg <= 0.0 {
        1.0
    } else {
        1.0 - b + b * (len as f64 / avg)
    }
}

fn query_terms(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut terms = Vec::new();
    for token in tokenize(query) {
        if seen.insert(token.clone()) {
            terms.push(token);
        }
    }
    terms
}

fn is_identifier_like(query: &str) -> bool {
    query.chars().any(|ch| IDENTIFIER_CHARS.contains(&ch))
}

fn bm25_hits(records: &[&SkillRecord], config: &LexicalConfig, query: &str) -> Vec<SkillHit> {
    let terms = query_terms(query);
    if terms.is_empty() || records.is_empty() {
        return Vec::new();
    }
    let docs: Vec<DocTokens> = records
        .iter()
        .map(|record| DocTokens::build(record, config.index_body))
        .collect();
    let count = docs.len() as f64;
    let avg = |sum: usize| sum as f64 / count;
    let avg_name = avg(docs.iter().map(|doc| doc.len_name).sum());
    let avg_description = avg(docs.iter().map(|doc| doc.len_description).sum());
    let avg_tags = avg(docs.iter().map(|doc| doc.len_tags).sum());
    let avg_body = avg(docs.iter().map(|doc| doc.len_body).sum());

    let mut doc_freq: HashMap<&str, usize> = HashMap::new();
    for doc in &docs {
        for (term, freqs) in &doc.freqs {
            if freqs.total() > 0 {
                *doc_freq.entry(term.as_str()).or_insert(0) += 1;
            }
        }
    }

    let mut hits = Vec::new();
    for (record, doc) in records.iter().zip(&docs) {
        let mut score = 0.0f64;
        let mut matched = [false; 4];
        for term in &terms {
            let Some(freqs) = doc.freqs.get(term) else {
                continue;
            };
            let df = doc_freq.get(term.as_str()).copied().unwrap_or(0) as f64;
            let idf = (1.0 + (count - df + 0.5) / (df + 0.5)).ln();
            let name_tf = f64::from(freqs.name) * config.name_weight
                / field_norm(doc.len_name, avg_name, config.b);
            let description_tf = f64::from(freqs.description) * config.description_weight
                / field_norm(doc.len_description, avg_description, config.b);
            let tags_tf = f64::from(freqs.tags) * config.tags_weight
                / field_norm(doc.len_tags, avg_tags, config.b);
            let body_tf = if config.index_body {
                f64::from(freqs.body) * config.body_weight
                    / field_norm(doc.len_body, avg_body, config.b)
            } else {
                0.0
            };
            let weighted_tf = name_tf + description_tf + tags_tf + body_tf;
            if weighted_tf <= 0.0 {
                continue;
            }
            matched[0] |= freqs.name > 0;
            matched[1] |= freqs.description > 0;
            matched[2] |= freqs.tags > 0;
            matched[3] |= freqs.body > 0 && config.index_body;
            score += idf * (weighted_tf * (config.k1 + 1.0)) / (weighted_tf + config.k1);
        }
        if score <= 0.0 || !score.is_finite() {
            continue;
        }
        let mut matched_fields = Vec::new();
        let fields = [
            (matched[0], MatchField::Name),
            (matched[1], MatchField::Description),
            (matched[2], MatchField::Tags),
            (matched[3], MatchField::Body),
        ];
        for (is_matched, field) in fields {
            if is_matched {
                matched_fields.push(field);
            }
        }
        hits.push(SkillHit {
            name: record.name.clone(),
            score,
            matched_fields,
        });
    }
    hits
}

fn trigram_hits(records: &[&SkillRecord], config: &LexicalConfig, query: &str) -> Vec<SkillHit> {
    let query_trigrams = trigrams(query);
    if query_trigrams.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for record in records {
        let mut field_trigrams = trigrams(&record.name);
        field_trigrams.extend(trigrams(&record.description));
        for tag in &record.tags {
            field_trigrams.extend(trigrams(tag));
        }
        if config.index_body
            && let Some(body) = &record.body
        {
            field_trigrams.extend(trigrams(body));
        }
        let shared = query_trigrams
            .iter()
            .filter(|trigram| field_trigrams.contains(*trigram))
            .count();
        if shared == 0 {
            continue;
        }
        let score = shared as f64 / query_trigrams.len() as f64;
        if score.is_finite() && score > 0.0 {
            hits.push(SkillHit {
                name: record.name.clone(),
                score,
                matched_fields: vec![MatchField::Trigram],
            });
        }
    }
    hits
}

fn sort_and_truncate(mut hits: Vec<SkillHit>, limit: usize) -> Vec<SkillHit> {
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.name.cmp(&b.name))
    });
    hits.truncate(limit);
    hits
}

impl SkillRetriever for LexicalRetriever {
    fn retrieve(
        &self,
        records: &[SkillRecord],
        request: &RetrieveRequest,
    ) -> Result<Vec<SkillHit>> {
        let limit = request.limit.unwrap_or(self.config.default_limit);
        if limit == 0 || request.query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let filtered: Vec<&SkillRecord> = records
            .iter()
            .filter(|record| match request.trust {
                TrustFilter::All => true,
                TrustFilter::TrustedOnly => record.trust == SkillTrust::Trusted,
            })
            .collect();
        let bm25 = bm25_hits(&filtered, &self.config, &request.query);
        let hits = if bm25.is_empty() || is_identifier_like(&request.query) {
            let trigram = trigram_hits(&filtered, &self.config, &request.query);
            if trigram.is_empty() { bm25 } else { trigram }
        } else {
            bm25
        };
        Ok(sort_and_truncate(hits, limit))
    }
}

/// Retriever returning no hits. Used by the `catalog` preset where lookup is
/// exact-name through [`crate::Catalog`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoRetrieval;

impl SkillRetriever for NoRetrieval {
    fn retrieve(
        &self,
        _records: &[SkillRecord],
        _request: &RetrieveRequest,
    ) -> Result<Vec<SkillHit>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ContentHash, SkillScope};
    use test_case::test_case;

    fn record(name: &str, description: &str, tags: &[&str], body: &str) -> SkillRecord {
        let source = format!("{name}\n{description}\n{body}");
        SkillRecord::new(name, description, ContentHash::of(&source))
            .body(body)
            .tags(tags.to_vec())
            .scope(SkillScope::User)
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

    #[test_case("gitRelease", &["git", "release"] ; "camel_case")]
    #[test_case("HTTPServer", &["http", "server"] ; "acronym_then_word")]
    #[test_case("snake_case_name", &["snake", "case", "name"] ; "snake_case")]
    #[test_case("src/foo/bar.rs", &["src", "foo", "bar", "rs"] ; "path")]
    #[test_case("Café ÉCLAIR", &["café", "éclair"] ; "unicode")]
    fn tokenizer_splits_identifiers(input: &str, expected: &[&str]) {
        assert_eq!(tokenize(input), expected);
    }

    #[test]
    fn field_weights_rank_name_above_description_and_tags_between() {
        let records = vec![
            record("alpha", "one two", &["t1", "t2"], "body"),
            record("beta", "alpha two", &["t1", "t2"], "body"),
            record("gamma", "one two", &["alpha", "t2"], "body"),
        ];
        let retriever = LexicalRetriever::new(LexicalConfig::default());
        let hits = retriever
            .retrieve(&records, &RetrieveRequest::new("alpha"))
            .unwrap();
        let names: Vec<&str> = hits.iter().map(|hit| hit.name.as_str()).collect();
        assert_eq!(names, vec!["alpha", "gamma", "beta"]);
        assert!(hits[0].score > hits[1].score);
        assert!(hits[1].score > hits[2].score);
        assert_eq!(hits[0].matched_fields, vec![MatchField::Name]);
        assert_eq!(hits[2].matched_fields, vec![MatchField::Description]);
    }

    #[test]
    fn body_is_not_indexed_by_default() {
        let records = vec![record("alpha", "unrelated", &[], "unique body token")];
        let retriever = LexicalRetriever::new(LexicalConfig::default());
        let hits = retriever
            .retrieve(&records, &RetrieveRequest::new("unique"))
            .unwrap();
        assert!(hits.is_empty());

        let indexed = LexicalRetriever::new(LexicalConfig::default().with_index_body(true));
        let hits = indexed
            .retrieve(&records, &RetrieveRequest::new("unique"))
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].matched_fields, vec![MatchField::Body]);
    }

    #[test]
    fn trigram_fallback_handles_identifier_queries() {
        let records = corpus();
        let retriever = LexicalRetriever::new(LexicalConfig::default());
        let hits = retriever
            .retrieve(&records, &RetrieveRequest::new("git-release"))
            .unwrap();
        assert_eq!(hits[0].name, "git-release");
        assert_eq!(hits[0].matched_fields, vec![MatchField::Trigram]);

        let path_hits = retriever
            .retrieve(&records, &RetrieveRequest::new("sql_migration"))
            .unwrap();
        assert_eq!(path_hits[0].name, "sql-migration");
    }

    #[test]
    fn trigram_fallback_handles_queries_with_no_token_match() {
        let records = vec![record(
            "alpha",
            "tells about database indexing",
            &["search"],
            "body",
        )];
        let retriever = LexicalRetriever::new(LexicalConfig::default());
        let hits = retriever
            .retrieve(&records, &RetrieveRequest::new("databse"))
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "alpha");
        assert_eq!(hits[0].matched_fields, vec![MatchField::Trigram]);
    }

    #[test]
    fn trust_filter_excludes_untrusted_records() {
        let mut untrusted = record("project-skill", "cut release", &[], "body");
        untrusted.trust = SkillTrust::Untrusted;
        let mut records = corpus();
        records.push(untrusted);
        let retriever = LexicalRetriever::new(LexicalConfig::default());
        let all = retriever
            .retrieve(&records, &RetrieveRequest::new("project-skill"))
            .unwrap();
        assert!(all.iter().any(|hit| hit.name == "project-skill"));
        let trusted = retriever
            .retrieve(
                &records,
                &RetrieveRequest::new("project-skill").trust(TrustFilter::TrustedOnly),
            )
            .unwrap();
        assert!(trusted.iter().all(|hit| hit.name != "project-skill"));
    }

    #[test]
    fn ties_break_by_name_and_limits_apply() {
        let records = vec![
            record("zeta", "same description", &[], "body"),
            record("alpha", "same description", &[], "body"),
            record("middle", "same description", &[], "body"),
        ];
        let retriever = LexicalRetriever::new(LexicalConfig::default());
        let hits = retriever
            .retrieve(&records, &RetrieveRequest::new("description").limit(2))
            .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "alpha");
        assert_eq!(hits[1].name, "middle");
        assert!(hits.iter().all(|hit| hit.score.is_finite()));
    }

    #[test]
    fn empty_query_and_zero_limit_return_nothing() {
        let records = corpus();
        let retriever = LexicalRetriever::new(LexicalConfig::default());
        assert!(
            retriever
                .retrieve(&records, &RetrieveRequest::new("   "))
                .unwrap()
                .is_empty()
        );
        assert!(
            retriever
                .retrieve(&records, &RetrieveRequest::new("release").limit(0))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn no_retrieval_returns_nothing() {
        assert!(
            NoRetrieval
                .retrieve(&corpus(), &RetrieveRequest::new("release"))
                .unwrap()
                .is_empty()
        );
    }
}
