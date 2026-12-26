//! Core data model: content hashes, skill records, catalogs, requests and
//! presets.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

/// Default number of hits returned when a request gives no limit.
pub const DEFAULT_RETRIEVE_LIMIT: usize = 5;

/// Names of all built-in presets, in stable order.
pub const PRESET_NAMES: [&str; 3] = ["catalog", "on_demand", "lexical"];

/// SHA-256 content hash rendered as a lowercase hex string.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    /// Hash exact skill source bytes.
    pub fn of(bytes: impl AsRef<[u8]>) -> Self {
        Self(Sha256::digest(bytes.as_ref()).into())
    }

    /// Raw digest bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for ContentHash {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        if value.len() != 64 {
            return Err(Error::InvalidInput(format!(
                "content hash must be 64 hex characters, got {}",
                value.len()
            )));
        }
        let mut bytes = [0u8; 32];
        for (index, chunk) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            let text = std::str::from_utf8(chunk).map_err(|_| {
                Error::InvalidInput("content hash must be lowercase hex characters".to_owned())
            })?;
            bytes[index] = u8::from_str_radix(text, 16)
                .map_err(|_| Error::InvalidInput(format!("invalid content hash: {value}")))?;
        }
        Ok(Self(bytes))
    }
}

impl Serialize for ContentHash {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for ContentHash {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

macro_rules! string_enum {
    ($name:ident, $invalid:literal, { $($variant:ident => $text:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $(
                #[doc = concat!("`", $text, "`")]
                $variant,
            )+
        }

        impl $name {
            /// Lowercase string name used in serde and configuration.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl FromStr for $name {
            type Err = Error;

            fn from_str(value: &str) -> Result<Self> {
                match value {
                    $($text => Ok(Self::$variant)),+,
                    other => Err(Error::InvalidInput(format!(
                        "unknown {}: {other} (expected one of: {})",
                        $invalid,
                        [$($text),+].join(", ")
                    ))),
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

string_enum!(SkillScope, "skill scope", {
    Builtin => "builtin",
    User => "user",
    Project => "project",
});

string_enum!(SkillTrust, "skill trust", {
    Trusted => "trusted",
    Untrusted => "untrusted",
});

/// A skill as handed to the engine by a host adapter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRecord {
    /// Unique skill name.
    pub name: String,
    /// Short description shown in catalogs and indexed for retrieval.
    pub description: String,
    /// Optional body kept on disk until needed. Supplied when a host wants
    /// body indexing or loading through the engine.
    #[serde(default)]
    pub body: Option<String>,
    /// Frontmatter tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Prerequisite skill names.
    #[serde(default)]
    pub requires: Vec<String>,
    /// Where the skill came from.
    pub scope: SkillScope,
    /// Host location (`builtin:name` or a file path).
    #[serde(default)]
    pub location: String,
    /// Trust metadata.
    pub trust: SkillTrust,
    /// Hash of the exact skill source bytes.
    pub content_hash: ContentHash,
}

impl SkillRecord {
    /// Create a record with default tags, prerequisites and trusted user scope.
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        content_hash: ContentHash,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            body: None,
            tags: Vec::new(),
            requires: Vec::new(),
            scope: SkillScope::User,
            location: String::new(),
            trust: SkillTrust::Trusted,
            content_hash,
        }
    }

    /// Attach the skill body.
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// Append one tag.
    pub fn tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }

    /// Replace the tag list.
    pub fn tags<I, S>(mut self, tags: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.tags = tags.into_iter().map(Into::into).collect();
        self
    }

    /// Replace the prerequisite list.
    pub fn requires<I, S>(mut self, requires: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.requires = requires.into_iter().map(Into::into).collect();
        self
    }

    /// Set the skill scope.
    pub fn scope(mut self, scope: SkillScope) -> Self {
        self.scope = scope;
        self
    }

    /// Set the host location.
    pub fn location(mut self, location: impl Into<String>) -> Self {
        self.location = location.into();
        self
    }

    /// Set the trust metadata.
    pub fn trust(mut self, trust: SkillTrust) -> Self {
        self.trust = trust;
        self
    }
}

/// A loaded skill: the record plus the body bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadedSkill {
    /// Record the body was loaded for.
    pub record: SkillRecord,
    /// Loaded body.
    pub body: String,
}

/// Ordered skill catalog. Name collisions keep the last discovered record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Catalog {
    records: BTreeMap<String, SkillRecord>,
}

impl Catalog {
    /// Build a catalog from discovered records.
    ///
    /// Later records win on a name collision, matching prefix discovery
    /// precedence. Empty names are rejected.
    pub fn from_records(records: impl IntoIterator<Item = SkillRecord>) -> Result<Self> {
        let mut catalog = BTreeMap::new();
        for record in records {
            if record.name.trim().is_empty() {
                return Err(Error::InvalidInput(
                    "skill record name must not be empty".to_owned(),
                ));
            }
            catalog.insert(record.name.clone(), record);
        }
        Ok(Self { records: catalog })
    }

    /// Look up a record by exact name.
    pub fn get(&self, name: &str) -> Option<&SkillRecord> {
        self.records.get(name)
    }

    /// Names sorted by Unicode order.
    pub fn names(&self) -> Vec<String> {
        self.records.keys().cloned().collect()
    }

    /// Iterate over `(name, record)` sorted by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &SkillRecord)> {
        self.records
            .iter()
            .map(|(name, record)| (name.as_str(), record))
    }

    /// Records sorted by name.
    pub fn records(&self) -> Vec<SkillRecord> {
        self.records.values().cloned().collect()
    }

    /// Number of records.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// True when the catalog has no records.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

/// Trust filter for retrieval requests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustFilter {
    /// Include every catalog record.
    #[default]
    All,
    /// Exclude untrusted records.
    TrustedOnly,
}

/// Retrieval request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetrieveRequest {
    /// Query or task text.
    pub query: String,
    /// Maximum number of hits; defaults to [`DEFAULT_RETRIEVE_LIMIT`].
    #[serde(default)]
    pub limit: Option<usize>,
    /// Trust filter.
    #[serde(default)]
    pub trust: TrustFilter,
}

impl RetrieveRequest {
    /// Create a request with the default limit and trust filter.
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            limit: None,
            trust: TrustFilter::All,
        }
    }

    /// Set the result limit.
    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }

    /// Set the trust filter.
    pub fn trust(mut self, trust: TrustFilter) -> Self {
        self.trust = trust;
        self
    }
}

/// Deterministic render of a skill catalog for the prompt prefix or a
/// runtime listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderedCatalog {
    /// Rendered text.
    pub text: String,
    /// Unicode scalar value count of `text`.
    pub chars: usize,
    /// Included skill names in render order.
    pub included: Vec<String>,
    /// Number of skills left out by the renderer.
    pub omitted: usize,
}

/// Field a retrieval match touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchField {
    /// Skill name.
    Name,
    /// Skill description.
    Description,
    /// Skill tags.
    Tags,
    /// Skill body.
    Body,
    /// Character trigram fallback.
    Trigram,
}

/// One retrieval hit, best first in the response vector.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkillHit {
    /// Matched skill name.
    pub name: String,
    /// Finite relevance score, higher is better.
    pub score: f64,
    /// Fields that matched the query.
    pub matched_fields: Vec<MatchField>,
}

/// Named routing preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// Current `<available_skills>` render, exact bytes.
    #[default]
    Catalog,
    /// Compact name listing plus query search and load.
    OnDemand,
    /// Compact clipped descriptions plus lexical retrieval.
    Lexical,
}

impl Preset {
    /// Lowercase preset name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Catalog => PRESET_NAMES[0],
            Self::OnDemand => PRESET_NAMES[1],
            Self::Lexical => PRESET_NAMES[2],
        }
    }
}

impl fmt::Display for Preset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Preset {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "catalog" => Ok(Self::Catalog),
            "on_demand" => Ok(Self::OnDemand),
            "lexical" => Ok(Self::Lexical),
            other => Err(Error::InvalidInput(format!(
                "unknown skill preset: {other} (expected one of: {})",
                PRESET_NAMES.join(", ")
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;

    const HASH_HEX: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    #[test]
    fn content_hash_round_trips_through_hex_and_serde() {
        let hash = ContentHash::of("hello");
        assert_eq!(hash.to_string(), HASH_HEX);
        assert_eq!(HASH_HEX.parse::<ContentHash>().unwrap(), hash);
        let json = serde_json::to_string(&hash).unwrap();
        assert_eq!(json, format!("\"{HASH_HEX}\""));
        assert_eq!(serde_json::from_str::<ContentHash>(&json).unwrap(), hash);
    }

    #[test_case("" ; "empty")]
    #[test_case("abc" ; "short")]
    #[test_case("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz" ; "non_hex")]
    fn content_hash_rejects_bad_hex(value: &str) {
        assert!(value.parse::<ContentHash>().is_err());
    }

    #[test]
    fn record_builders_set_fields() {
        let hash = ContentHash::of("body");
        let record = SkillRecord::new("release", "Cut a release", hash)
            .body("steps")
            .tag("git")
            .tags(["release", "tags"])
            .requires(["changelog"])
            .scope(SkillScope::Project)
            .location("project:release")
            .trust(SkillTrust::Untrusted);
        assert_eq!(record.name, "release");
        assert_eq!(record.body.as_deref(), Some("steps"));
        assert_eq!(record.tags, vec!["release", "tags"]);
        assert_eq!(record.requires, vec!["changelog"]);
        assert_eq!(record.scope, SkillScope::Project);
        assert_eq!(record.location, "project:release");
        assert_eq!(record.trust, SkillTrust::Untrusted);
        assert_eq!(record.content_hash, hash);
    }

    #[test]
    fn catalog_last_record_wins_and_orders_by_name() {
        let catalog = Catalog::from_records([
            SkillRecord::new("zeta", "first", ContentHash::of("1")),
            SkillRecord::new("alpha", "a", ContentHash::of("2")),
            SkillRecord::new("zeta", "last", ContentHash::of("3")),
        ])
        .unwrap();
        assert_eq!(catalog.names(), vec!["alpha", "zeta"]);
        assert_eq!(catalog.get("zeta").unwrap().description, "last");
        assert_eq!(catalog.len(), 2);
        assert!(!catalog.is_empty());
    }

    #[test]
    fn catalog_rejects_empty_names() {
        assert!(Catalog::from_records([SkillRecord::new("", "x", ContentHash::of("x"))]).is_err());
        assert!(
            Catalog::from_records([SkillRecord::new("   ", "x", ContentHash::of("x"))]).is_err()
        );
    }

    #[test]
    fn public_model_types_round_trip_serde() {
        let record = SkillRecord::new("release", "Cut a release", ContentHash::of("body"))
            .body("body")
            .tag("git")
            .requires(["changelog"])
            .scope(SkillScope::Builtin)
            .location("builtin:release")
            .trust(SkillTrust::Trusted);
        let json = serde_json::to_string(&record).unwrap();
        assert_eq!(serde_json::from_str::<SkillRecord>(&json).unwrap(), record);

        let loaded = LoadedSkill {
            record: record.clone(),
            body: "body".to_owned(),
        };
        let json = serde_json::to_string(&loaded).unwrap();
        assert_eq!(serde_json::from_str::<LoadedSkill>(&json).unwrap(), loaded);

        let catalog = Catalog::from_records([record]).unwrap();
        let json = serde_json::to_string(&catalog).unwrap();
        assert_eq!(serde_json::from_str::<Catalog>(&json).unwrap(), catalog);

        let request = RetrieveRequest::new("release query")
            .limit(3)
            .trust(TrustFilter::TrustedOnly);
        let json = serde_json::to_string(&request).unwrap();
        assert_eq!(
            serde_json::from_str::<RetrieveRequest>(&json).unwrap(),
            request
        );

        let hit = SkillHit {
            name: "release".to_owned(),
            score: 1.5,
            matched_fields: vec![MatchField::Name, MatchField::Trigram],
        };
        let json = serde_json::to_string(&hit).unwrap();
        assert_eq!(serde_json::from_str::<SkillHit>(&json).unwrap(), hit);

        let rendered = RenderedCatalog {
            text: "\n\n<available_skills>\n</available_skills>".to_owned(),
            chars: 39,
            included: vec!["release".to_owned()],
            omitted: 1,
        };
        let json = serde_json::to_string(&rendered).unwrap();
        assert_eq!(
            serde_json::from_str::<RenderedCatalog>(&json).unwrap(),
            rendered
        );
    }

    #[test_case("catalog", Preset::Catalog ; "catalog")]
    #[test_case("on_demand", Preset::OnDemand ; "on_demand")]
    #[test_case("lexical", Preset::Lexical ; "lexical")]
    fn preset_round_trips_from_str_and_display(value: &str, preset: Preset) {
        assert_eq!(value.parse::<Preset>().unwrap(), preset);
        assert_eq!(preset.to_string(), value);
        assert_eq!(
            serde_json::to_string(&preset).unwrap(),
            format!("\"{value}\"")
        );
        assert_eq!(
            serde_json::from_str::<Preset>(&format!("\"{value}\"")).unwrap(),
            preset
        );
    }

    #[test]
    fn preset_rejects_unknown_name() {
        let error = "graph".parse::<Preset>().unwrap_err();
        assert!(error.to_string().contains("unknown skill preset: graph"));
    }

    #[test]
    fn scope_and_trust_round_trip() {
        assert_eq!(
            "builtin".parse::<SkillScope>().unwrap(),
            SkillScope::Builtin
        );
        assert_eq!(
            "untrusted".parse::<SkillTrust>().unwrap(),
            SkillTrust::Untrusted
        );
        assert!("other".parse::<SkillScope>().is_err());
        assert_eq!(
            serde_json::to_string(&SkillScope::Project).unwrap(),
            "\"project\""
        );
        assert_eq!(
            serde_json::to_string(&SkillTrust::Untrusted).unwrap(),
            "\"untrusted\""
        );
    }
}
