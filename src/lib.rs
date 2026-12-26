//! # skill-engine
//!
//! Skill catalogue routing policies with an invariant substrate: deterministic
//! rendering, lexical retrieval with a trigram fallback, replaceable traits,
//! named presets and an opt-in deterministic experiment harness.
//!
//! Discovery and parsing stay in the host. A host adapter supplies
//! [`SkillRecord`] values, the engine indexes and ranks them and renders a
//! deterministic catalog for the prompt prefix or a runtime search result.
//!
//! ## Example
//!
//! ```
//! use skill_engine::{
//!     Catalog, ContentHash, RetrieveRequest, SkillRecord, StaticDiscovery, on_demand,
//! };
//!
//! # fn main() -> skill_engine::Result<()> {
//! let records = vec![
//!     SkillRecord::new("release", "Cut a tagged release", ContentHash::of("release"))
//!         .tag("git"),
//!     SkillRecord::new("review", "Review a pull request", ContentHash::of("review"))
//!         .tag("pr"),
//! ];
//! let engine = on_demand(StaticDiscovery::new(records));
//! let catalog = engine.refresh()?;
//! let rendered = engine.render(&catalog, None)?;
//! assert!(rendered.text.contains("- release [git]"));
//! let hits = engine.retrieve(&catalog, &RetrieveRequest::new("tagged release"))?;
//! assert_eq!(hits[0].name, "release");
//! # Ok(())
//! # }
//! ```
//!
//! Presets: [`presets::catalog`] (default, exact current `<available_skills>`
//! bytes), [`presets::on_demand`] (compact listing plus query search) and
//! [`presets::lexical`] (compact clipped descriptions plus lexical retrieval).
//! The optional `harness` feature adds deterministic fixtures, metrics and
//! invariant checks.

#![deny(rust_2018_idioms)]

pub mod error;
pub mod index;
pub mod lexical;
pub mod model;
pub mod presets;
pub mod render;
pub mod system;
pub mod traits;

#[cfg(feature = "harness")]
pub mod harness;

pub use error::{Error, Result};
pub use index::MemoryIndex;
pub use lexical::{LexicalConfig, LexicalRetriever, NoRetrieval};
pub use model::*;
pub use presets::*;
pub use render::{
    CompactCatalogRenderer, DEFAULT_COMPACT_BUDGET_CHARS, FullCatalogRenderer, ON_DEMAND_GUIDANCE,
    OnDemandRenderer,
};
pub use system::SkillEngine;
pub use traits::{
    CallbackLoader, CatalogRenderer, SkillDiscovery, SkillIndex, SkillLoader, SkillRetriever,
    verify_loaded_body,
};
