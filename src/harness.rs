//! Deterministic experiment harness (feature `harness`).
//!
//! The harness measures skill routing policies without network or model calls
//! and without wall-clock reads. All nondeterminism comes from the host
//! callbacks a caller supplies, and [`Metrics::elapsed_ms`] is the one
//! informational (non-deterministic) field of a [`RunReport`]; everything else
//! is reproducible from a [`Fixture`] and a [`FixedClock`].
//!
//! # Public API overview
//!
//! - [`Clock`] / [`FixedClock`]: deterministic time. `FixedClock::now_ms`
//!   returns the current value and advances by `step_ms` (so `step_ms == 0`
//!   stays fixed).
//! - [`Fixture`]: deterministic synthetic skill corpus with builtin, user and
//!   project scopes, tags, prerequisites, trust values and content hashes.
//!   [`Fixture::expanded`] clones the corpus to large N for index and prefix
//!   measurements. [`Fixture::cases`] returns default query/gold cases.
//! - [`Case`] / [`Host`] / [`HarnessSession`] / [`run_cases`] /
//!   [`run_cases_with_config`] / [`RunReport`] / [`Metrics`]: ask a host to
//!   answer a case through read-only session tools, grade the answer with
//!   substring, exact or predicate matching, and aggregate prefix size,
//!   selection accuracy, MRR@k, load calls, loaded body tokens, index size and
//!   informational latency.
//! - [`TokenCounter`] / [`CharsPer4`]: deterministic token estimate.
//! - [`verify_invariants`] / [`InvariantReport`] / [`CheckResult`]: run the
//!   five invariant checks:
//!   1. [`check_deterministic_render`]: rendering is byte-identical on
//!      repeated calls, order-independent, clock-independent, and compact
//!      renderers stay within their budgets.
//!   2. [`check_references_resolve`]: every retrieved/selected skill resolves
//!      to a real catalog record.
//!   3. [`check_loader_hashes`]: loader bodies hash to `record.content_hash`;
//!      a mismatch fails.
//!   4. [`check_trust_filter`]: untrusted records are excluded under
//!      `TrustFilter::TrustedOnly` and never returned for a trust-restricted
//!      request.
//!   5. [`check_catalog_golden`]: the `catalog` preset reproduces the current
//!      `<available_skills>` golden fixture bytes.

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::{
    Catalog, ContentHash, RenderedCatalog, RetrieveRequest, SkillHit, SkillRecord, SkillScope,
    SkillTrust, TrustFilter,
};
use crate::presets::StaticDiscovery;
use crate::render::{
    CompactCatalogRenderer, DEFAULT_COMPACT_BUDGET_CHARS, FullCatalogRenderer, OnDemandRenderer,
};
use crate::system::SkillEngine;
use crate::traits::{
    CatalogRenderer, SkillDiscovery, SkillIndex, SkillLoader, SkillRetriever, verify_loaded_body,
};

/// Characters per token used by [`CharsPer4`].
pub const CHARS_PER_TOKEN: usize = 4;
/// Default MRR cutoff used by [`HarnessConfig`].
pub const DEFAULT_MRR_K: usize = 3;

/// Deterministic clock abstraction used to drive harness scenarios.
pub trait Clock {
    /// Current time in milliseconds since the Unix epoch.
    fn now_ms(&self) -> i64;
}

/// Deterministic clock that advances by `step_ms` on every read.
#[derive(Debug)]
pub struct FixedClock {
    start_ms: i64,
    step_ms: i64,
    current_ms: AtomicI64,
    calls: AtomicU64,
}

impl FixedClock {
    /// Create a clock starting at `start_ms`, advancing by `step_ms` per call.
    pub fn new(start_ms: i64, step_ms: i64) -> Self {
        Self {
            start_ms,
            step_ms,
            current_ms: AtomicI64::new(start_ms),
            calls: AtomicU64::new(0),
        }
    }

    /// Configured starting value.
    pub fn start_ms(&self) -> i64 {
        self.start_ms
    }

    /// Configured per-call step.
    pub fn step_ms(&self) -> i64 {
        self.step_ms
    }

    /// Number of times [`Clock::now_ms`] has been called.
    pub fn calls(&self) -> u64 {
        self.calls.load(Ordering::SeqCst)
    }

    /// Value the next call to [`Clock::now_ms`] will return.
    pub fn peek_ms(&self) -> i64 {
        self.current_ms.load(Ordering::SeqCst)
    }
}

impl Clock for FixedClock {
    fn now_ms(&self) -> i64 {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.current_ms.fetch_add(self.step_ms, Ordering::SeqCst)
    }
}

// ---------------------------------------------------------------------------
// Token counting
// ---------------------------------------------------------------------------

/// Host-supplied token estimator used for prefix and loaded body tokens.
pub trait TokenCounter: Send + Sync {
    /// Estimate the number of tokens in `text`.
    fn count(&self, text: &str) -> usize;
}

/// Default token estimator: characters divided by four, rounded up for
/// non-empty text (`0` for empty text).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CharsPer4;

impl TokenCounter for CharsPer4 {
    fn count(&self, text: &str) -> usize {
        if text.is_empty() {
            0
        } else {
            text.chars().count().div_ceil(CHARS_PER_TOKEN)
        }
    }
}

/// Configuration for harness runs.
#[derive(Clone)]
pub struct HarnessConfig {
    token_counter: Arc<dyn TokenCounter>,
    mrr_k: usize,
}

impl HarnessConfig {
    /// Create a configuration with the default [`CharsPer4`] counter and
    /// [`DEFAULT_MRR_K`] cutoff.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace the token counter used by runs.
    pub fn with_token_counter(mut self, counter: impl TokenCounter + 'static) -> Self {
        self.token_counter = Arc::new(counter);
        self
    }

    /// Replace the MRR@k cutoff.
    pub fn with_mrr_k(mut self, mrr_k: usize) -> Self {
        self.mrr_k = mrr_k.max(1);
        self
    }

    /// The configured token counter.
    pub fn token_counter(&self) -> &dyn TokenCounter {
        self.token_counter.as_ref()
    }

    /// The configured MRR@k cutoff.
    pub fn mrr_k(&self) -> usize {
        self.mrr_k
    }
}

impl Default for HarnessConfig {
    fn default() -> Self {
        Self {
            token_counter: Arc::new(CharsPer4),
            mrr_k: DEFAULT_MRR_K,
        }
    }
}

impl fmt::Debug for HarnessConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HarnessConfig")
            .field("mrr_k", &self.mrr_k)
            .finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

/// Release-notes skill name in the default fixture corpus.
pub const SCENARIO_RELEASE: &str = "release-notes";
/// Code-review skill name in the default fixture corpus.
pub const SCENARIO_REVIEW: &str = "code-review";
/// SQL migration skill name in the default fixture corpus.
pub const SCENARIO_MIGRATION: &str = "sql-migration";
/// Schema-check skill name in the default fixture corpus.
pub const SCENARIO_SCHEMA: &str = "schema-check";
/// Plugin-authoring skill name in the default fixture corpus.
pub const SCENARIO_PLUGIN: &str = "plugin-authoring";
/// Test-diagnosis skill name in the default fixture corpus.
pub const SCENARIO_TESTING: &str = "test-diagnosis";

const RELEASE_DESCRIPTION: &str = "Cut a tagged release and write release notes";
const REVIEW_DESCRIPTION: &str = "Review a pull request for correctness and style";
const MIGRATION_DESCRIPTION: &str = "Write and test a database schema migration";
const SCHEMA_DESCRIPTION: &str = "Validate the database schema before a migration";
const PLUGIN_DESCRIPTION: &str = "Write a Nigiri Lua plugin with tools, slots and commands";
const TESTING_DESCRIPTION: &str = "Diagnose a failing test and write a minimal regression fix";

const RELEASE_BODY: &str = "Read the changelog, propose a semver bump and tag after confirmation.";
const REVIEW_BODY: &str = "Read the diff, list risks and comment on correctness before approval.";
const MIGRATION_BODY: &str = "Create a migration file, apply it locally and verify the schema.";
const SCHEMA_BODY: &str = "Inspect the schema, check constraints and confirm the migration plan.";
const PLUGIN_BODY: &str = "Declare plugin.toml permissions, register tools and layer slots safely.";
const TESTING_BODY: &str =
    "Reproduce the failure, isolate the cause and add a focused regression test.";

fn fixture_location(scope: SkillScope, name: &str) -> String {
    match scope {
        SkillScope::Builtin => format!("builtin:{name}"),
        SkillScope::User => format!("~/.config/nigiri/skills/{name}/SKILL.md"),
        SkillScope::Project => format!(".nigiri/skills/{name}/SKILL.md"),
    }
}

fn fixture_record(
    name: &str,
    description: &str,
    tags: &[&str],
    requires: &[&str],
    scope: SkillScope,
    trust: SkillTrust,
    body: &str,
) -> SkillRecord {
    SkillRecord::new(name, description, ContentHash::of(body.as_bytes()))
        .body(body)
        .tags(tags.to_vec())
        .requires(requires.to_vec())
        .scope(scope)
        .location(fixture_location(scope, name))
        .trust(trust)
}

/// Deterministic synthetic skill corpus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fixture {
    records: Vec<SkillRecord>,
}

impl Fixture {
    /// Build the default deterministic corpus.
    pub fn new() -> Self {
        Self {
            records: vec![
                fixture_record(
                    SCENARIO_RELEASE,
                    RELEASE_DESCRIPTION,
                    &["git", "release"],
                    &[],
                    SkillScope::Builtin,
                    SkillTrust::Trusted,
                    RELEASE_BODY,
                ),
                fixture_record(
                    SCENARIO_REVIEW,
                    REVIEW_DESCRIPTION,
                    &["review", "pr"],
                    &[],
                    SkillScope::User,
                    SkillTrust::Trusted,
                    REVIEW_BODY,
                ),
                fixture_record(
                    SCENARIO_MIGRATION,
                    MIGRATION_DESCRIPTION,
                    &["sql", "database", "migration"],
                    &[SCENARIO_SCHEMA],
                    SkillScope::Project,
                    SkillTrust::Untrusted,
                    MIGRATION_BODY,
                ),
                fixture_record(
                    SCENARIO_SCHEMA,
                    SCHEMA_DESCRIPTION,
                    &["sql", "schema"],
                    &[],
                    SkillScope::User,
                    SkillTrust::Trusted,
                    SCHEMA_BODY,
                ),
                fixture_record(
                    SCENARIO_PLUGIN,
                    PLUGIN_DESCRIPTION,
                    &["lua", "plugin"],
                    &[],
                    SkillScope::Builtin,
                    SkillTrust::Trusted,
                    PLUGIN_BODY,
                ),
                fixture_record(
                    SCENARIO_TESTING,
                    TESTING_DESCRIPTION,
                    &["testing", "debug"],
                    &[SCENARIO_REVIEW],
                    SkillScope::Project,
                    SkillTrust::Untrusted,
                    TESTING_BODY,
                ),
            ],
        }
    }

    /// Return the corpus plus `rounds` deterministic clones of every record,
    /// reaching large N for index and prefix measurements.
    pub fn expanded(&self, rounds: usize) -> Self {
        let mut records = self.records.clone();
        for round in 1..=rounds {
            for base in &self.records {
                let mut clone = base.clone();
                clone.name = format!("{}-{round}", base.name);
                let body = format!("{} (clone {round})", base.body.as_deref().unwrap_or(""));
                clone.content_hash = ContentHash::of(body.as_bytes());
                clone.body = Some(body);
                records.push(clone);
            }
        }
        Self { records }
    }

    /// Configured records in discovery order.
    pub fn records(&self) -> &[SkillRecord] {
        &self.records
    }

    /// Consume the fixture and return its records.
    pub fn into_records(self) -> Vec<SkillRecord> {
        self.records
    }

    /// Number of records.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// True when the fixture has no records.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Default query/gold cases for the default corpus.
    pub fn cases(&self) -> Vec<Case> {
        vec![
            Case::new("cut a tagged release", [SCENARIO_RELEASE]),
            Case::new("review a pull request", [SCENARIO_REVIEW]),
            Case::new("write a database migration", [SCENARIO_MIGRATION]),
            Case::new("validate the database schema", [SCENARIO_SCHEMA]),
            Case::new("write a lua plugin with tools", [SCENARIO_PLUGIN]),
            Case::new("diagnose a failing test", [SCENARIO_TESTING]),
        ]
    }
}

impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Cases, sessions and metrics
// ---------------------------------------------------------------------------

/// Answer text produced by a [`Host`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// Answer text.
    pub text: String,
}

impl Answer {
    /// Create an answer from any string-like value.
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    /// Borrow the answer text.
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl From<&str> for Answer {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for Answer {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MatchMode {
    Contains,
    Exact,
}

/// Boxed answer predicate used by [`Case::with_checker`].
pub type AnswerPredicate = Box<dyn Fn(&Answer) -> bool + Send + Sync>;

/// Evaluation case: a query or task plus gold skill names and an optional
/// answer check.
///
/// [`Case::new`] matches the first gold skill name as a substring of the
/// answer; [`Case::exact`] requires an exact answer; [`Case::with_checker`]
/// replaces the expected match with a predicate.
pub struct Case {
    /// Query or task passed to the host (after expansion).
    pub query: String,
    /// Gold skill names for selection accuracy and MRR@k.
    pub gold: Vec<String>,
    /// Expected answer text for substring or exact matching.
    pub expected: String,
    mode: MatchMode,
    predicate: Option<AnswerPredicate>,
}

impl Case {
    /// Create a case with an expected answer that contains the first gold
    /// skill name.
    pub fn new<Q, I, S>(query: Q, gold: I) -> Self
    where
        Q: Into<String>,
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let gold: Vec<String> = gold.into_iter().map(Into::into).collect();
        let expected = gold.first().cloned().unwrap_or_default();
        Self {
            query: query.into(),
            gold,
            expected,
            mode: MatchMode::Contains,
            predicate: None,
        }
    }

    /// Create a case whose answer must equal `expected`.
    pub fn exact<Q, I, S, E>(query: Q, gold: I, expected: E) -> Self
    where
        Q: Into<String>,
        I: IntoIterator<Item = S>,
        S: Into<String>,
        E: Into<String>,
    {
        Self {
            expected: expected.into(),
            mode: MatchMode::Exact,
            ..Self::new(query, gold)
        }
    }

    /// Replace the expected answer text while keeping the match mode.
    pub fn with_expected(mut self, expected: impl Into<String>) -> Self {
        self.expected = expected.into();
        self
    }

    /// Attach a custom checker predicate; it replaces the expected match.
    pub fn with_checker(
        mut self,
        predicate: impl Fn(&Answer) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.predicate = Some(Box::new(predicate));
        self
    }

    /// Grade an answer against this case.
    pub fn is_correct(&self, answer: &Answer) -> bool {
        if let Some(predicate) = &self.predicate {
            return predicate(answer);
        }
        match self.mode {
            MatchMode::Contains => answer.text.contains(&self.expected),
            MatchMode::Exact => answer.text == self.expected,
        }
    }
}

impl fmt::Debug for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Case")
            .field("query", &self.query)
            .field("gold", &self.gold)
            .field("expected", &self.expected)
            .field("mode", &self.mode)
            .field("has_checker", &self.predicate.is_some())
            .finish()
    }
}

/// Per-case counters accumulated by a [`HarnessSession`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCounters {
    /// Total session tool calls (render, retrieve, load).
    pub tool_calls: usize,
    /// Calls to [`HarnessSession::render`].
    pub render_calls: usize,
    /// Calls to [`HarnessSession::retrieve`] or `retrieve_with`.
    pub search_calls: usize,
    /// Calls to [`HarnessSession::load`].
    pub load_calls: usize,
    /// Characters of rendered catalog text.
    pub prefix_chars: usize,
    /// Estimated tokens of rendered catalog text.
    pub prefix_tokens: usize,
    /// Estimated tokens of loaded skill bodies.
    pub loaded_body_tokens: usize,
}

impl SessionCounters {
    fn accumulate(&mut self, other: SessionCounters) {
        self.tool_calls += other.tool_calls;
        self.render_calls += other.render_calls;
        self.search_calls += other.search_calls;
        self.load_calls += other.load_calls;
        self.prefix_chars += other.prefix_chars;
        self.prefix_tokens += other.prefix_tokens;
        self.loaded_body_tokens += other.loaded_body_tokens;
    }
}

/// Object-safe view of the engine operations exposed to a [`Host`].
trait Backend {
    fn catalog(&self) -> Result<Catalog>;
    fn render(&self, catalog: &Catalog, budget_chars: Option<usize>) -> Result<RenderedCatalog>;
    fn retrieve(&self, catalog: &Catalog, request: &RetrieveRequest) -> Result<Vec<SkillHit>>;
}

impl<D, I, R, C> Backend for SkillEngine<D, I, R, C>
where
    D: SkillDiscovery,
    I: SkillIndex,
    R: SkillRetriever,
    C: CatalogRenderer,
{
    fn catalog(&self) -> Result<Catalog> {
        SkillEngine::catalog(self)
    }

    fn render(&self, catalog: &Catalog, budget_chars: Option<usize>) -> Result<RenderedCatalog> {
        SkillEngine::render(self, catalog, budget_chars)
    }

    fn retrieve(&self, catalog: &Catalog, request: &RetrieveRequest) -> Result<Vec<SkillHit>> {
        SkillEngine::retrieve(self, catalog, request)
    }
}

/// Read-only view of a skill engine handed to a [`Host`] while answering.
pub struct HarnessSession<'a> {
    backend: &'a dyn Backend,
    loader: &'a dyn SkillLoader,
    token_counter: &'a dyn TokenCounter,
    counters: SessionCounters,
    first_hits: Option<Vec<String>>,
    loaded_names: Vec<String>,
}

impl<'a> HarnessSession<'a> {
    fn new(
        backend: &'a dyn Backend,
        loader: &'a dyn SkillLoader,
        token_counter: &'a dyn TokenCounter,
    ) -> Self {
        Self {
            backend,
            loader,
            token_counter,
            counters: SessionCounters::default(),
            first_hits: None,
            loaded_names: Vec::new(),
        }
    }

    /// Counters accumulated so far.
    pub fn counters(&self) -> SessionCounters {
        self.counters
    }

    /// Current catalog from the engine index.
    pub fn catalog(&self) -> Result<Catalog> {
        self.backend.catalog()
    }

    /// Render the catalog under an optional character budget.
    pub fn render(&mut self, budget_chars: Option<usize>) -> Result<RenderedCatalog> {
        self.counters.tool_calls += 1;
        self.counters.render_calls += 1;
        let catalog = self.backend.catalog()?;
        let rendered = self.backend.render(&catalog, budget_chars)?;
        self.counters.prefix_chars += rendered.chars;
        self.counters.prefix_tokens += self.token_counter.count(&rendered.text);
        Ok(rendered)
    }

    /// Retrieve skills for `query` with the default limit and trust filter.
    pub fn retrieve(&mut self, query: &str) -> Result<Vec<SkillHit>> {
        self.retrieve_with(&RetrieveRequest::new(query))
    }

    /// Retrieve skills for `request`.
    pub fn retrieve_with(&mut self, request: &RetrieveRequest) -> Result<Vec<SkillHit>> {
        self.counters.tool_calls += 1;
        self.counters.search_calls += 1;
        let catalog = self.backend.catalog()?;
        let hits = self.backend.retrieve(&catalog, request)?;
        if self.first_hits.is_none() {
            self.first_hits = Some(hits.iter().map(|hit| hit.name.clone()).collect());
        }
        Ok(hits)
    }

    /// Load a skill by exact name, verifying its body hash against the
    /// record.
    pub fn load(&mut self, name: &str) -> Result<crate::model::LoadedSkill> {
        self.counters.tool_calls += 1;
        self.counters.load_calls += 1;
        let catalog = self.backend.catalog()?;
        let record = catalog
            .get(name)
            .ok_or_else(|| Error::NotFound(name.to_owned()))?;
        let loaded = self.loader.load(record)?;
        verify_loaded_body(record, &loaded.body)?;
        self.counters.loaded_body_tokens += self.token_counter.count(&loaded.body);
        self.loaded_names.push(name.to_owned());
        Ok(loaded)
    }

    fn selected_names(&self) -> Vec<String> {
        match &self.first_hits {
            Some(hits) if !hits.is_empty() => hits.clone(),
            _ => self.loaded_names.clone(),
        }
    }
}

/// Host callback: answers a case using the session tools.
pub trait Host {
    /// Expand a case query before retrieval (identity by default).
    fn expand_query(&self, query: &str) -> Result<String> {
        Ok(query.to_owned())
    }

    /// Answer `query` (already expanded) using the read-only session tools.
    fn answer(&self, session: &mut HarnessSession<'_>, query: &str) -> Result<Answer>;
}

/// Aggregate metrics for one or more answered cases.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    /// Number of answered cases.
    pub answers: usize,
    /// Number of cases answered correctly.
    pub correct: usize,
    /// `correct / answers` (or `0.0` when there are no answers).
    pub accuracy: f64,
    /// Fraction of cases whose top selected skill is a gold skill.
    pub selection_accuracy: f64,
    /// Mean reciprocal rank at k over selected skills.
    pub mrr_at_k: f64,
    /// Characters of rendered catalog text across cases.
    pub prefix_chars: usize,
    /// Estimated tokens of rendered catalog text across cases.
    pub prefix_tokens: usize,
    /// Render calls.
    pub render_calls: usize,
    /// Retrieval calls.
    pub search_calls: usize,
    /// Skill load calls.
    pub load_calls: usize,
    /// Estimated tokens of loaded skill bodies.
    pub loaded_body_tokens: usize,
    /// Total session tool calls.
    pub tool_calls: usize,
    /// Number of records in the indexed catalog.
    pub index_size: usize,
    /// Informational wall/monotonic duration only; not deterministic.
    pub elapsed_ms: u64,
}

/// Graded result for one case within a [`RunReport`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseResult {
    /// Original case query.
    pub query: String,
    /// Answer returned by the host.
    pub answer: Answer,
    /// Whether the answer passed the case check.
    pub correct: bool,
    /// Selected skill names in rank order (first retrieval hits, or loaded
    /// names when the host did not retrieve).
    pub selected: Vec<String>,
}

/// Result of running one or more cases against an engine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunReport {
    /// Aggregate metrics (see [`Metrics::elapsed_ms`] for the only
    /// non-deterministic field).
    pub metrics: Metrics,
    /// Answer of the last case.
    pub answer: Answer,
    /// Whether every case was answered correctly (false when there are no
    /// cases).
    pub correct: bool,
    /// Per-case graded results in input order.
    pub results: Vec<CaseResult>,
    /// Raw session counters aggregated over all cases.
    pub counters: SessionCounters,
}

impl RunReport {
    /// True when every answered case was correct.
    pub fn passed(&self) -> bool {
        self.correct
    }
}

fn elapsed_ms_since(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn reciprocal_rank(selected: &[String], gold: &[String], k: usize) -> f64 {
    let gold: HashSet<&str> = gold.iter().map(String::as_str).collect();
    for (index, name) in selected.iter().take(k).enumerate() {
        if gold.contains(name.as_str()) {
            return 1.0 / (index as f64 + 1.0);
        }
    }
    0.0
}

fn selection_correct(selected: &[String], gold: &[String]) -> bool {
    selected
        .first()
        .is_some_and(|name| gold.iter().any(|gold_name| gold_name == name))
}

struct CaseOutcome {
    answer: Answer,
    correct: bool,
    selected: Vec<String>,
    counters: SessionCounters,
}

fn execute_case<D, I, R, C, L, H>(
    case: &Case,
    host: &H,
    engine: &SkillEngine<D, I, R, C>,
    loader: &L,
    token_counter: &dyn TokenCounter,
) -> Result<CaseOutcome>
where
    D: SkillDiscovery,
    I: SkillIndex,
    R: SkillRetriever,
    C: CatalogRenderer,
    L: SkillLoader,
    H: Host,
{
    let query = host.expand_query(&case.query)?;
    let mut session = HarnessSession::new(engine, loader, token_counter);
    let answer = host.answer(&mut session, &query)?;
    let correct = case.is_correct(&answer);
    Ok(CaseOutcome {
        answer,
        correct,
        selected: session.selected_names(),
        counters: session.counters(),
    })
}

/// Run one case against `engine` with the default [`HarnessConfig`].
pub fn run<D, I, R, C, L, H>(
    case: &Case,
    host: &H,
    engine: &SkillEngine<D, I, R, C>,
    loader: &L,
) -> Result<RunReport>
where
    D: SkillDiscovery,
    I: SkillIndex,
    R: SkillRetriever,
    C: CatalogRenderer,
    L: SkillLoader,
    H: Host,
{
    run_cases(std::slice::from_ref(case), host, engine, loader)
}

/// Run one case with an explicit [`HarnessConfig`].
pub fn run_with_config<D, I, R, C, L, H>(
    config: &HarnessConfig,
    case: &Case,
    host: &H,
    engine: &SkillEngine<D, I, R, C>,
    loader: &L,
) -> Result<RunReport>
where
    D: SkillDiscovery,
    I: SkillIndex,
    R: SkillRetriever,
    C: CatalogRenderer,
    L: SkillLoader,
    H: Host,
{
    run_cases_with_config(config, std::slice::from_ref(case), host, engine, loader)
}

/// Run several cases against `engine` in order, aggregating metrics.
pub fn run_cases<D, I, R, C, L, H>(
    cases: &[Case],
    host: &H,
    engine: &SkillEngine<D, I, R, C>,
    loader: &L,
) -> Result<RunReport>
where
    D: SkillDiscovery,
    I: SkillIndex,
    R: SkillRetriever,
    C: CatalogRenderer,
    L: SkillLoader,
    H: Host,
{
    run_cases_with_config(&HarnessConfig::default(), cases, host, engine, loader)
}

/// Run several cases with an explicit [`HarnessConfig`].
pub fn run_cases_with_config<D, I, R, C, L, H>(
    config: &HarnessConfig,
    cases: &[Case],
    host: &H,
    engine: &SkillEngine<D, I, R, C>,
    loader: &L,
) -> Result<RunReport>
where
    D: SkillDiscovery,
    I: SkillIndex,
    R: SkillRetriever,
    C: CatalogRenderer,
    L: SkillLoader,
    H: Host,
{
    let started = Instant::now();
    let catalog = engine.refresh()?;
    let index_size = catalog.len();
    let token_counter = config.token_counter();
    let mut results = Vec::with_capacity(cases.len());
    let mut counters = SessionCounters::default();
    let mut correct_count = 0usize;
    let mut selection_count = 0usize;
    let mut reciprocal_sum = 0.0f64;
    let mut last_answer = Answer::default();

    for case in cases {
        let outcome = execute_case(case, host, engine, loader, token_counter)?;
        correct_count += usize::from(outcome.correct);
        selection_count += usize::from(selection_correct(&outcome.selected, &case.gold));
        reciprocal_sum += reciprocal_rank(&outcome.selected, &case.gold, config.mrr_k);
        counters.accumulate(outcome.counters);
        last_answer = outcome.answer.clone();
        results.push(CaseResult {
            query: case.query.clone(),
            answer: outcome.answer,
            correct: outcome.correct,
            selected: outcome.selected,
        });
    }

    let answers = cases.len();
    let accuracy = if answers == 0 {
        0.0
    } else {
        correct_count as f64 / answers as f64
    };
    let selection_accuracy = if answers == 0 {
        0.0
    } else {
        selection_count as f64 / answers as f64
    };
    let mrr_at_k = if answers == 0 {
        0.0
    } else {
        reciprocal_sum / answers as f64
    };
    let metrics = Metrics {
        answers,
        correct: correct_count,
        accuracy,
        selection_accuracy,
        mrr_at_k,
        prefix_chars: counters.prefix_chars,
        prefix_tokens: counters.prefix_tokens,
        render_calls: counters.render_calls,
        search_calls: counters.search_calls,
        load_calls: counters.load_calls,
        loaded_body_tokens: counters.loaded_body_tokens,
        tool_calls: counters.tool_calls,
        index_size,
        elapsed_ms: elapsed_ms_since(started),
    };
    Ok(RunReport {
        metrics,
        answer: last_answer,
        correct: answers > 0 && correct_count == answers,
        results,
        counters,
    })
}

// ---------------------------------------------------------------------------
// Invariant checks
// ---------------------------------------------------------------------------

/// Check name for [`check_deterministic_render`].
pub const CHECK_DETERMINISTIC_RENDER: &str = "deterministic_render";
/// Check name for [`check_references_resolve`].
pub const CHECK_REFERENCES_RESOLVE: &str = "references_resolve";
/// Check name for [`check_loader_hashes`].
pub const CHECK_LOADER_HASH: &str = "loader_hash";
/// Check name for [`check_trust_filter`].
pub const CHECK_TRUST_FILTER: &str = "trust_filter";
/// Check name for [`check_catalog_golden`].
pub const CHECK_CATALOG_GOLDEN: &str = "catalog_golden";

/// Golden skills for [`check_catalog_golden`].
pub const GOLDEN_SKILLS: [(&str, &str); 2] = [("alpha", "A skill"), ("beta", "B skill")];
/// Expected exact `<available_skills>` bytes for [`GOLDEN_SKILLS`] in name
/// order.
pub const GOLDEN_CATALOG_TEXT: &str =
    "\n\n<available_skills>\n- alpha: A skill\n- beta: B skill\n</available_skills>";

/// Budgets exercised on a large fixture by [`check_deterministic_render`].
const PROBE_COMPACT_BUDGET: usize = 400;
/// Clone rounds used to build a large fixture for budget checks.
const PROBE_CLONE_ROUNDS: usize = 20;
/// Queries used by [`check_references_resolve`] and
/// [`check_trust_filter`].
const PROBE_QUERIES: [&str; 3] = ["release", "database migration", "review pull request"];

/// Result of one invariant check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    /// Stable check name (one of the `CHECK_*` constants).
    pub name: String,
    /// Whether the check passed.
    pub passed: bool,
    /// Human-readable failure details or a short pass summary.
    pub detail: String,
}

/// Report containing the invariant checks from [`verify_invariants`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvariantReport {
    /// Checks in a stable order.
    pub checks: Vec<CheckResult>,
}

impl InvariantReport {
    /// True when every check passed.
    pub fn passed(&self) -> bool {
        self.checks.iter().all(|check| check.passed)
    }

    /// Look up a check by its name.
    pub fn check(&self, name: &str) -> Option<&CheckResult> {
        self.checks.iter().find(|check| check.name == name)
    }

    /// Iterate over failed checks.
    pub fn failed(&self) -> impl Iterator<Item = &CheckResult> {
        self.checks.iter().filter(|check| !check.passed)
    }
}

fn check_result(name: &str, failures: Vec<String>, pass_detail: String) -> CheckResult {
    if failures.is_empty() {
        CheckResult {
            name: name.to_owned(),
            passed: true,
            detail: pass_detail,
        }
    } else {
        CheckResult {
            name: name.to_owned(),
            passed: false,
            detail: failures.join("; "),
        }
    }
}

/// Verify deterministic rendering, order independence, clock independence and
/// compact budget compliance.
pub fn check_deterministic_render<D, I, R, C>(
    engine: &SkillEngine<D, I, R, C>,
) -> Result<CheckResult>
where
    D: SkillDiscovery,
    I: SkillIndex,
    R: SkillRetriever,
    C: CatalogRenderer,
{
    let catalog = engine.refresh()?;
    let mut failures = Vec::new();

    let baseline = engine.render(&catalog, None)?;
    if baseline.chars != baseline.text.chars().count() {
        failures.push(format!(
            "rendered chars {} does not match text chars {}",
            baseline.chars,
            baseline.text.chars().count()
        ));
    }
    let clock = FixedClock::new(0, 1_000);
    for _ in 0..2 {
        let tick = clock.now_ms();
        let rendered = engine.render(&catalog, None)?;
        if rendered != baseline {
            failures.push(format!(
                "render changed after clock tick {tick}; repeated calls must be byte-identical"
            ));
            break;
        }
    }

    let mut reversed_records = catalog.records();
    reversed_records.reverse();
    let reversed = Catalog::from_records(reversed_records)?;
    for budget in [None, Some(DEFAULT_COMPACT_BUDGET_CHARS)] {
        let forward = engine.render(&catalog, budget)?;
        let backward = engine.render(&reversed, budget)?;
        if forward != backward {
            failures.push(format!(
                "render differs when records are reversed (budget {budget:?})"
            ));
        }
    }

    let large_fixture = Fixture::new().expanded(PROBE_CLONE_ROUNDS);
    let large = Catalog::from_records(large_fixture.records().iter().cloned())?;
    let on_demand = OnDemandRenderer.render(&large, Some(PROBE_COMPACT_BUDGET))?;
    if on_demand.chars > PROBE_COMPACT_BUDGET {
        failures.push(format!(
            "on_demand render uses {} chars, budget is {PROBE_COMPACT_BUDGET}",
            on_demand.chars
        ));
    }
    let compact_default = CompactCatalogRenderer.render(&large, None)?;
    if compact_default.chars > DEFAULT_COMPACT_BUDGET_CHARS {
        failures.push(format!(
            "compact default render uses {} chars, budget is {DEFAULT_COMPACT_BUDGET_CHARS}",
            compact_default.chars
        ));
    }
    let compact_tight = CompactCatalogRenderer.render(&large, Some(PROBE_COMPACT_BUDGET))?;
    if compact_tight.chars > PROBE_COMPACT_BUDGET {
        failures.push(format!(
            "compact render uses {} chars, budget is {PROBE_COMPACT_BUDGET}",
            compact_tight.chars
        ));
    }
    if compact_default.omitted == 0 || !compact_default.text.contains("more (use the skill tool") {
        failures.push("compact default render did not omit skills over budget".to_owned());
    }

    let full = FullCatalogRenderer.render(&large, Some(1))?;
    let full_unlimited = FullCatalogRenderer.render(&large, None)?;
    if full != full_unlimited {
        failures.push("full catalog renderer changed bytes under a budget".to_owned());
    }

    Ok(check_result(
        CHECK_DETERMINISTIC_RENDER,
        failures,
        "rendering is deterministic, order-independent, clock-independent and within compact budgets"
            .to_owned(),
    ))
}

/// Verify every retrieved skill resolves to a real catalog record.
pub fn check_references_resolve<D, I, R, C>(engine: &SkillEngine<D, I, R, C>) -> Result<CheckResult>
where
    D: SkillDiscovery,
    I: SkillIndex,
    R: SkillRetriever,
    C: CatalogRenderer,
{
    let catalog = engine.refresh()?;
    let mut failures = Vec::new();
    let mut queries: Vec<String> = PROBE_QUERIES.map(str::to_owned).to_vec();
    queries.extend(catalog.names());
    let mut hits_seen = 0usize;
    for query in &queries {
        let hits = engine.retrieve(&catalog, &RetrieveRequest::new(query))?;
        for hit in hits {
            hits_seen += 1;
            if catalog.get(&hit.name).is_none() {
                failures.push(format!(
                    "retrieved skill {:?} does not resolve in the catalog",
                    hit.name
                ));
            }
            if !hit.score.is_finite() {
                failures.push(format!(
                    "retrieved skill {:?} has non-finite score",
                    hit.name
                ));
            }
        }
    }
    Ok(check_result(
        CHECK_REFERENCES_RESOLVE,
        failures,
        format!("{hits_seen} retrieved hit(s) resolve to catalog records"),
    ))
}

/// Verify loader bodies match `record.content_hash`.
pub fn check_loader_hashes<L>(records: &[SkillRecord], loader: &L) -> Result<CheckResult>
where
    L: SkillLoader,
{
    let mut failures = Vec::new();
    let mut checked = 0usize;
    for record in records {
        match loader.load(record) {
            Ok(loaded) => {
                checked += 1;
                if ContentHash::of(loaded.body.as_bytes()) != record.content_hash {
                    failures.push(format!(
                        "loaded body hash for {:?} does not match record content hash",
                        record.name
                    ));
                }
            }
            Err(error) => failures.push(format!("load {:?} failed: {error}", record.name)),
        }
    }
    Ok(check_result(
        CHECK_LOADER_HASH,
        failures,
        format!("{checked} loaded body hash(es) match record content hashes"),
    ))
}

/// Verify untrusted records are excluded under [`TrustFilter::TrustedOnly`].
pub fn check_trust_filter<D, I, R, C>(engine: &SkillEngine<D, I, R, C>) -> Result<CheckResult>
where
    D: SkillDiscovery,
    I: SkillIndex,
    R: SkillRetriever,
    C: CatalogRenderer,
{
    let catalog = engine.refresh()?;
    let untrusted: Vec<String> = catalog
        .iter()
        .filter(|(_, record)| record.trust == SkillTrust::Untrusted)
        .map(|(name, _)| name.to_owned())
        .collect();
    let mut queries: Vec<String> = PROBE_QUERIES.map(str::to_owned).to_vec();
    queries.extend(catalog.names());
    queries.extend(untrusted.iter().cloned());
    let mut failures = Vec::new();
    let mut restricted_hits = 0usize;
    for query in &queries {
        let request = RetrieveRequest::new(query.as_str()).trust(TrustFilter::TrustedOnly);
        let hits = engine.retrieve(&catalog, &request)?;
        for hit in hits {
            restricted_hits += 1;
            let Some(record) = catalog.get(&hit.name) else {
                failures.push(format!(
                    "restricted hit {:?} is not in the catalog",
                    hit.name
                ));
                continue;
            };
            if record.trust != SkillTrust::Trusted {
                failures.push(format!(
                    "untrusted skill {:?} returned under TrustedOnly",
                    hit.name
                ));
            }
        }
    }
    Ok(check_result(
        CHECK_TRUST_FILTER,
        failures,
        format!(
            "{restricted_hits} trust-restricted hit(s) are all trusted; {} untrusted record(s) excluded",
            untrusted.len()
        ),
    ))
}

/// Verify the `catalog` preset reproduces the current `<available_skills>`
/// golden fixture bytes.
pub fn check_catalog_golden() -> Result<CheckResult> {
    let records: Vec<SkillRecord> = GOLDEN_SKILLS
        .iter()
        .map(|(name, description)| SkillRecord::new(*name, *description, ContentHash::of(*name)))
        .collect();
    let engine = crate::presets::catalog(StaticDiscovery::new(records));
    let catalog = engine.refresh()?;
    let rendered = engine.render(&catalog, None)?;
    let mut failures = Vec::new();
    if rendered.text != GOLDEN_CATALOG_TEXT {
        failures.push(format!(
            "catalog preset rendered {:?}, expected {:?}",
            rendered.text, GOLDEN_CATALOG_TEXT
        ));
    }
    Ok(check_result(
        CHECK_CATALOG_GOLDEN,
        failures,
        "catalog preset matches the golden <available_skills> bytes".to_owned(),
    ))
}

/// Run all five invariant checks against `engine` and `loader` using
/// `fixture` records for the loader hash check.
pub fn verify_invariants<D, I, R, C, L>(
    engine: &SkillEngine<D, I, R, C>,
    loader: &L,
    fixture: &Fixture,
) -> Result<InvariantReport>
where
    D: SkillDiscovery,
    I: SkillIndex,
    R: SkillRetriever,
    C: CatalogRenderer,
    L: SkillLoader,
{
    let checks = vec![
        check_deterministic_render(engine)?,
        check_references_resolve(engine)?,
        check_loader_hashes(fixture.records(), loader)?,
        check_trust_filter(engine)?,
        check_catalog_golden()?,
    ];
    Ok(InvariantReport { checks })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chars_per_4_rounds_up_and_zeroes_empty() {
        assert_eq!(CharsPer4.count(""), 0);
        assert_eq!(CharsPer4.count("a"), 1);
        assert_eq!(CharsPer4.count("abcd"), 1);
        assert_eq!(CharsPer4.count("abcde"), 2);
    }

    #[test]
    fn fixed_clock_advances_and_records_calls() {
        let clock = FixedClock::new(10, 5);
        assert_eq!(clock.start_ms(), 10);
        assert_eq!(clock.step_ms(), 5);
        assert_eq!(clock.peek_ms(), 10);
        assert_eq!(clock.now_ms(), 10);
        assert_eq!(clock.now_ms(), 15);
        assert_eq!(clock.calls(), 2);
    }

    #[test]
    fn fixture_is_deterministic_and_expands() {
        let fixture = Fixture::new();
        assert_eq!(fixture, Fixture::new());
        assert_eq!(fixture.len(), 6);
        let names: Vec<&str> = fixture.records().iter().map(|r| r.name.as_str()).collect();
        assert!(names.contains(&SCENARIO_RELEASE));
        assert!(
            fixture
                .records()
                .iter()
                .any(|r| r.scope == SkillScope::Builtin)
        );
        assert!(
            fixture
                .records()
                .iter()
                .any(|r| r.scope == SkillScope::User)
        );
        assert!(
            fixture
                .records()
                .iter()
                .any(|r| r.scope == SkillScope::Project)
        );
        assert!(
            fixture
                .records()
                .iter()
                .any(|r| r.trust == SkillTrust::Untrusted)
        );
        assert!(fixture.records().iter().any(|r| !r.requires.is_empty()));
        for record in fixture.records() {
            assert_eq!(
                record.content_hash,
                ContentHash::of(record.body.as_deref().unwrap().as_bytes())
            );
        }
        let expanded = fixture.expanded(2);
        assert_eq!(expanded.len(), 18);
        assert_eq!(expanded, fixture.expanded(2));
        for record in expanded.records() {
            assert_eq!(
                record.content_hash,
                ContentHash::of(record.body.as_deref().unwrap().as_bytes())
            );
        }
    }

    #[test]
    fn case_matches_substring_exact_and_predicate() {
        let contains = Case::new("q", ["gold"]);
        assert!(contains.is_correct(&Answer::new("loaded gold skill")));
        assert!(!contains.is_correct(&Answer::new("other")));

        let exact = Case::exact("q", ["gold"], "gold");
        assert!(exact.is_correct(&Answer::new("gold")));
        assert!(!exact.is_correct(&Answer::new("gold extra")));

        let checked = Case::new("q", ["gold"]).with_checker(|answer| answer.text == "custom");
        assert!(checked.is_correct(&Answer::new("custom")));
        assert!(!checked.is_correct(&Answer::new("gold")));
    }

    #[test]
    fn reciprocal_rank_tracks_gold_position_and_cutoff() {
        let gold = vec!["b".to_owned()];
        assert_eq!(reciprocal_rank(&["a".into(), "b".into()], &gold, 2), 0.5);
        assert_eq!(reciprocal_rank(&["a".into(), "b".into()], &gold, 1), 0.0);
        assert_eq!(reciprocal_rank(&[], &gold, 3), 0.0);
    }
}
