# skill-engine

Skill catalogue routing policies for agent harnesses: deterministic rendering, lexical retrieval with a trigram fallback, replaceable policy traits, named presets and an opt-in deterministic experiment harness.

Discovery and parsing stay in the host. A host adapter supplies `SkillRecord` values, and the engine indexes, ranks and renders them without network or model dependencies.

## Quick start

```rust
use skill_engine::{
    ContentHash, RetrieveRequest, SkillRecord, StaticDiscovery, on_demand,
};

fn main() -> skill_engine::Result<()> {
    let records = vec![
        SkillRecord::new("release", "Cut a tagged release", ContentHash::of("release"))
            .tag("git"),
        SkillRecord::new("review", "Review a pull request", ContentHash::of("review"))
            .tag("pr"),
    ];
    let engine = on_demand(StaticDiscovery::new(records));
    let catalog = engine.refresh()?;
    println!("{}", engine.render(&catalog, None)?.text);
    let hits = engine.retrieve(&catalog, &RetrieveRequest::new("tagged release"))?;
    assert_eq!(hits[0].name, "release");
    Ok(())
}
```

Run the bundled example with `cargo run --example basic`.

## Presets

| Preset | Catalogue prefix | Retrieval | Status |
| --- | --- | --- | --- |
| `catalog` | Current `<available_skills>` bytes, exact | None (exact-name lookup) | Default |
| `on_demand` | One `- name` line per skill, optional tags, plus search guidance | Lexical BM25F with trigram fallback | Available |
| `lexical` | Compact clipped-description block under a character budget | Lexical BM25F with trigram fallback | Available |
| `graph` | Dependency-aware bundle using `requires` | Prerequisite traversal and budgeted hydration | Deferred |
| `prospective` | Compact listing or bundle | Capability-expanded query through a host callback | Deferred |
| `embedding` | Compact listing or bundle | Semantic retrieval behind a feature flag | Future |

The traits (`SkillDiscovery`, `SkillIndex`, `SkillRetriever`, `CatalogRenderer`, `SkillLoader`) stay replaceable through the `with_*` builders on `SkillEngine`, so the deferred presets do not change the substrate.

## Policies

- **Index**: `MemoryIndex`, an in-memory `BTreeMap` keyed by skill name. Records with the same name and content hash keep their existing entry across rebuilds.
- **Retrieval**: `LexicalRetriever`, BM25F with field weights `name > tags > description > body`. Body indexing is off by default. Identifier and path queries, or queries with no BM25 hits, fall back to character trigram overlap over name, tags and description. Ties break by name ascending. `NoRetrieval` returns nothing.
- **Rendering**: `FullCatalogRenderer` reproduces the exact `<available_skills>` bytes. `OnDemandRenderer` lists names, optional tags and guidance. `CompactCatalogRenderer` renders clipped descriptions under `DEFAULT_COMPACT_BUDGET_CHARS`. All renderers sort by name and count Unicode scalar values.
- **Trust**: `TrustFilter::TrustedOnly` excludes untrusted records from retrieval. `TrustFilter::All` is the default, preserving current visible behaviour.
- **Loading**: `CallbackLoader` wraps a host callback that returns the skill body and verifies it against `SkillRecord::content_hash`.

## Harness

Enable the `harness` feature for a deterministic experiment harness with no network or model calls:

- `Fixture` supplies a deterministic synthetic corpus with builtin, user and project scopes, tags, prerequisites, trust values and content hashes. `Fixture::expanded` clones it to large N for prefix and index measurements.
- `HarnessSession` exposes render, retrieve and load tools and meters prefix characters and tokens, search calls, load calls and loaded body tokens.
- `Host` supplies query expansion and the answering policy. `Case` grades answers by substring, exact match or predicate.
- `run_cases` reports prefix characters and tokens, selection accuracy, MRR@k, load calls, loaded body tokens, task success, index size and informational elapsed milliseconds. Everything except `elapsed_ms` is deterministic from the fixture and configuration.
- `verify_invariants` checks deterministic rendering and compact budgets, that retrieved skills resolve, loader hash verification, trust filtering, and the golden `catalog` preset bytes.

```toml
skill-engine = { version = "0.1", features = ["harness"] }
```

## How it fits Nigiri

Nigiri keeps discovery, frontmatter parsing and loading in its `plugins/skill` Lua plugin. The plugin converts discovered skills into `nigiri.skills` records and calls this crate through the `nigiri.skills` Lua API. The `catalog` preset is the default and renders the same `<available_skills>` bytes as the original Lua renderer, so the default prompt prefix and `skill` tool schema do not move. Trust metadata is recorded on records, but the default Nigiri configuration still shows project skills regardless of folder trust.

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.
