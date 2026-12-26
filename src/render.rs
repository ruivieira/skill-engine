//! Deterministic catalog rendering policies.
//!
//! Rendering is pure: records are sorted by name, no clock or randomness is
//! read, and `chars` counts Unicode scalar values.

use crate::error::Result;
use crate::model::{Catalog, RenderedCatalog, SkillRecord};
use crate::traits::CatalogRenderer;

/// Opening of the `<available_skills>` block, including the leading blank
/// line the current Nigiri skill list uses.
pub const AVAILABLE_SKILLS_OPEN: &str = "\n\n<available_skills>\n";
/// Closing of the `<available_skills>` block.
pub const AVAILABLE_SKILLS_CLOSE: &str = "\n</available_skills>";
/// Block body when the catalog is empty.
pub const NO_SKILLS_AVAILABLE: &str = "No skills available.";
/// Default character budget for the compact lexical catalog.
pub const DEFAULT_COMPACT_BUDGET_CHARS: usize = 800;
/// Maximum description characters in the compact lexical catalog.
pub const COMPACT_DESCRIPTION_CLIP_CHARS: usize = 80;
/// Suffix appended to a clipped compact description.
pub const DESCRIPTION_CLIP_SUFFIX: &str = "...";
/// Guidance line prepended to an on-demand listing.
pub const ON_DEMAND_GUIDANCE: &str =
    "Use the skill tool with a query to search for a skill, then call it with a name to load it.";

pub(crate) fn empty_block() -> RenderedCatalog {
    let text = format!("{AVAILABLE_SKILLS_OPEN}{NO_SKILLS_AVAILABLE}{AVAILABLE_SKILLS_CLOSE}");
    RenderedCatalog {
        chars: text.chars().count(),
        text,
        included: Vec::new(),
        omitted: 0,
    }
}

/// Sort catalog records by name for order-independent rendering.
fn sorted_records(catalog: &Catalog) -> Vec<SkillRecord> {
    let mut records = catalog.records();
    records.sort_by(|a, b| a.name.cmp(&b.name));
    records
}

fn omission_line(omitted: usize) -> String {
    format!("- +{omitted} more (use the skill tool to search)")
}

/// Fit whole lines into the block under an optional character budget.
fn fit_block(
    header: &str,
    lines: &[String],
    names: &[String],
    budget: Option<usize>,
) -> RenderedCatalog {
    let assemble = |count: usize| {
        let mut text = String::from(header);
        for (index, line) in lines.iter().take(count).enumerate() {
            if index > 0 {
                text.push('\n');
            }
            text.push_str(line);
        }
        let omitted = lines.len() - count;
        if omitted > 0 {
            if count > 0 {
                text.push('\n');
            }
            text.push_str(&omission_line(omitted));
        }
        text.push_str(AVAILABLE_SKILLS_CLOSE);
        (text, omitted)
    };

    let (count, text, omitted) = match budget {
        None => {
            let (text, omitted) = assemble(lines.len());
            (lines.len(), text, omitted)
        }
        Some(budget) => {
            let mut chosen = None;
            for count in (0..=lines.len()).rev() {
                let (text, omitted) = assemble(count);
                if text.chars().count() <= budget {
                    chosen = Some((count, text, omitted));
                    break;
                }
            }
            chosen.unwrap_or_else(|| {
                let (text, omitted) = assemble(0);
                (0, text, omitted)
            })
        }
    };

    RenderedCatalog {
        chars: text.chars().count(),
        included: names.iter().take(count).cloned().collect(),
        text,
        omitted,
    }
}

/// Renderer reproducing the current Nigiri `<available_skills>` bytes exactly.
///
/// `budget_chars` is ignored so the default catalog bytes cannot drift.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FullCatalogRenderer;

impl CatalogRenderer for FullCatalogRenderer {
    fn render(&self, catalog: &Catalog, _budget_chars: Option<usize>) -> Result<RenderedCatalog> {
        if catalog.is_empty() {
            return Ok(empty_block());
        }
        let records = sorted_records(catalog);
        let names: Vec<String> = records.iter().map(|record| record.name.clone()).collect();
        let lines: Vec<String> = records
            .iter()
            .map(|record| format!("- {}: {}", record.name, record.description))
            .collect();
        Ok(fit_block(AVAILABLE_SKILLS_OPEN, &lines, &names, None))
    }
}

/// Compact on-demand listing: one name line per skill, optional tags, and a
/// guidance line for searching with the `skill` tool. Descriptions are not
/// rendered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OnDemandRenderer;

impl CatalogRenderer for OnDemandRenderer {
    fn render(&self, catalog: &Catalog, budget_chars: Option<usize>) -> Result<RenderedCatalog> {
        if catalog.is_empty() {
            return Ok(empty_block());
        }
        let records = sorted_records(catalog);
        let names: Vec<String> = records.iter().map(|record| record.name.clone()).collect();
        let lines: Vec<String> = records
            .iter()
            .map(|record| {
                if record.tags.is_empty() {
                    format!("- {}", record.name)
                } else {
                    format!("- {} [{}]", record.name, record.tags.join(", "))
                }
            })
            .collect();
        let header = format!("{AVAILABLE_SKILLS_OPEN}{ON_DEMAND_GUIDANCE}\n");
        Ok(fit_block(&header, &lines, &names, budget_chars))
    }
}

/// Clip a description to a single line and at most
/// [`COMPACT_DESCRIPTION_CLIP_CHARS`] characters.
fn clip_description(description: &str) -> String {
    let collapsed = description.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= COMPACT_DESCRIPTION_CLIP_CHARS {
        return collapsed;
    }
    let clipped: String = collapsed
        .chars()
        .take(COMPACT_DESCRIPTION_CLIP_CHARS)
        .collect();
    format!("{clipped}{DESCRIPTION_CLIP_SUFFIX}")
}

/// Compact `<available_skills>` block with clipped description lines under a
/// character budget (default [`DEFAULT_COMPACT_BUDGET_CHARS`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompactCatalogRenderer;

impl CatalogRenderer for CompactCatalogRenderer {
    fn render(&self, catalog: &Catalog, budget_chars: Option<usize>) -> Result<RenderedCatalog> {
        if catalog.is_empty() {
            return Ok(empty_block());
        }
        let records = sorted_records(catalog);
        let names: Vec<String> = records.iter().map(|record| record.name.clone()).collect();
        let lines: Vec<String> = records
            .iter()
            .map(|record| {
                format!(
                    "- {}: {}",
                    record.name,
                    clip_description(&record.description)
                )
            })
            .collect();
        Ok(fit_block(
            AVAILABLE_SKILLS_OPEN,
            &lines,
            &names,
            Some(budget_chars.unwrap_or(DEFAULT_COMPACT_BUDGET_CHARS)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ContentHash, SkillRecord};
    use crate::traits::CatalogRenderer;

    fn catalog(records: impl IntoIterator<Item = SkillRecord>) -> Catalog {
        Catalog::from_records(records).unwrap()
    }

    fn skill(name: &str, description: &str) -> SkillRecord {
        SkillRecord::new(name, description, ContentHash::of(name))
    }

    #[test]
    fn full_renderer_matches_current_bytes() {
        let renderer = FullCatalogRenderer;
        assert_eq!(
            renderer.render(&catalog([]), None).unwrap().text,
            "\n\n<available_skills>\nNo skills available.\n</available_skills>"
        );
        let rendered = renderer
            .render(
                &catalog([skill("zeta", "Z skill"), skill("alpha", "A skill")]),
                None,
            )
            .unwrap();
        assert_eq!(
            rendered.text,
            "\n\n<available_skills>\n- alpha: A skill\n- zeta: Z skill\n</available_skills>"
        );
        assert_eq!(rendered.chars, rendered.text.chars().count());
        assert_eq!(rendered.included, vec!["alpha", "zeta"]);
        assert_eq!(rendered.omitted, 0);
    }

    #[test]
    fn full_renderer_keeps_description_punctuation_and_newlines() {
        let rendered = FullCatalogRenderer
            .render(
                &catalog([skill("release", "Cut a release\nand: tag it, \"now\"")]),
                None,
            )
            .unwrap();
        assert_eq!(
            rendered.text,
            "\n\n<available_skills>\n- release: Cut a release\nand: tag it, \"now\"\n</available_skills>"
        );
    }

    #[test]
    fn full_renderer_ignores_budget() {
        let rendered = FullCatalogRenderer
            .render(&catalog([skill("alpha", "A skill")]), Some(1))
            .unwrap();
        assert!(rendered.text.contains("- alpha: A skill"));
    }

    #[test]
    fn on_demand_renders_names_tags_and_guidance() {
        let rendered = OnDemandRenderer
            .render(
                &catalog([
                    skill("alpha", "a long description that is not shown").tag("git"),
                    skill("beta", "also hidden").tags(["sql", "db"]),
                ]),
                None,
            )
            .unwrap();
        assert_eq!(
            rendered.text,
            format!(
                "{AVAILABLE_SKILLS_OPEN}{ON_DEMAND_GUIDANCE}\n- alpha [git]\n- beta [sql, db]{AVAILABLE_SKILLS_CLOSE}"
            )
        );
        assert!(!rendered.text.contains("long description"));
        assert_eq!(rendered.included, vec!["alpha", "beta"]);
    }

    #[test]
    fn on_demand_omits_whole_lines_under_budget() {
        let records = (0..6).map(|index| skill(&format!("skill-{index}"), "hidden"));
        let catalog = catalog(records);
        let full = OnDemandRenderer.render(&catalog, None).unwrap();
        let budget = full.chars - 10;
        let rendered = OnDemandRenderer.render(&catalog, Some(budget)).unwrap();
        assert!(rendered.chars <= budget);
        assert!(rendered.omitted > 0);
        assert_eq!(rendered.included.len() + rendered.omitted, 6);
        assert!(rendered.text.contains("- +"));
    }

    #[test]
    fn compact_clips_descriptions_and_flattens_newlines() {
        let long = "line one\nline two ".repeat(20);
        let rendered = CompactCatalogRenderer
            .render(&catalog([skill("alpha", &long)]), None)
            .unwrap();
        let clipped: String = long
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(COMPACT_DESCRIPTION_CLIP_CHARS)
            .collect();
        assert!(rendered.text.contains(&format!("- alpha: {clipped}...")));
        assert!(!rendered.text.contains("line one\nline two"));
    }

    #[test]
    fn compact_uses_default_budget_when_none_given() {
        let records = (0..40).map(|index| {
            skill(
                &format!("skill-{index}"),
                "description that takes up a fair amount of space in the compact block",
            )
        });
        let rendered = CompactCatalogRenderer
            .render(&catalog(records), None)
            .unwrap();
        assert!(rendered.chars <= DEFAULT_COMPACT_BUDGET_CHARS);
        assert!(rendered.omitted > 0);
        assert!(rendered.text.ends_with(&format!(
            "- +{} more (use the skill tool to search)\n</available_skills>",
            rendered.omitted
        )));
    }

    #[test]
    fn renderers_are_order_independent() {
        let forward = [skill("alpha", "a"), skill("beta", "b"), skill("gamma", "c")];
        let mut reversed = forward.to_vec();
        reversed.reverse();
        for renderer in [
            &FullCatalogRenderer as &dyn CatalogRenderer,
            &OnDemandRenderer,
            &CompactCatalogRenderer,
        ] {
            let first = renderer.render(&catalog(forward.clone()), None).unwrap();
            let second = renderer.render(&catalog(reversed.clone()), None).unwrap();
            assert_eq!(first, second);
        }
    }
}
