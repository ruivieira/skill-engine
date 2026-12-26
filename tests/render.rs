use skill_engine::traits::CatalogRenderer;
use skill_engine::{
    Catalog, CompactCatalogRenderer, ContentHash, DEFAULT_COMPACT_BUDGET_CHARS,
    FullCatalogRenderer, OnDemandRenderer, SkillRecord,
};
use test_case::test_case;

fn skill(name: &str, description: &str) -> SkillRecord {
    SkillRecord::new(
        name,
        description,
        ContentHash::of(format!("{name}\n{description}")),
    )
}

fn catalog(records: impl IntoIterator<Item = SkillRecord>) -> Catalog {
    Catalog::from_records(records).unwrap()
}

#[test]
fn golden_empty_catalog_bytes() {
    let rendered = FullCatalogRenderer.render(&catalog([]), None).unwrap();
    assert_eq!(
        rendered.text,
        "\n\n<available_skills>\nNo skills available.\n</available_skills>"
    );
    assert_eq!(rendered.chars, rendered.text.chars().count());
    assert_eq!(rendered.included, Vec::<String>::new());
    assert_eq!(rendered.omitted, 0);
}

#[test_case(
    vec![("test-skill", "A test skill")],
    "\n\n<available_skills>\n- test-skill: A test skill\n</available_skills>"
    ; "single"
)]
#[test_case(
    vec![("zebra", "Z skill"), ("alpha", "A skill"), ("middle", "M skill")],
    "\n\n<available_skills>\n- alpha: A skill\n- middle: M skill\n- zebra: Z skill\n</available_skills>"
    ; "sorted"
)]
fn golden_catalog_bytes(records: Vec<(&str, &str)>, expected: &str) {
    let records = records
        .into_iter()
        .map(|(name, description)| skill(name, description));
    let rendered = FullCatalogRenderer.render(&catalog(records), None).unwrap();
    assert_eq!(rendered.text, expected);
    assert_eq!(rendered.chars, expected.chars().count());
}

#[test]
fn description_punctuation_and_newlines_stay_identical_to_lua_concatenation() {
    let rendered = FullCatalogRenderer
        .render(
            &catalog([skill(
                "release",
                "Cut a release\nand: tag it, \"now\"!\t-- end",
            )]),
            None,
        )
        .unwrap();
    assert_eq!(
        rendered.text,
        "\n\n<available_skills>\n- release: Cut a release\nand: tag it, \"now\"!\t-- end\n</available_skills>"
    );
    assert_eq!(rendered.chars, rendered.text.chars().count());
}

#[test]
fn catalog_render_is_order_independent_and_budget_ignored() {
    let records = vec![
        skill("zebra", "Z skill"),
        skill("alpha", "A skill"),
        skill("middle", "M skill"),
    ];
    let mut reversed = records.clone();
    reversed.reverse();
    let forward = FullCatalogRenderer.render(&catalog(records), None).unwrap();
    let backward = FullCatalogRenderer
        .render(&catalog(reversed), Some(1))
        .unwrap();
    assert_eq!(forward, backward);
    assert_eq!(forward.included, vec!["alpha", "middle", "zebra"]);
}

#[test]
fn on_demand_lists_names_tags_and_guidance_without_descriptions() {
    let rendered = OnDemandRenderer
        .render(
            &catalog([
                skill("alpha", "long hidden description").tag("git"),
                skill("beta", "another hidden description").tags(["sql", "db"]),
            ]),
            None,
        )
        .unwrap();
    assert_eq!(
        rendered.text,
        format!(
            "{}{}\n- alpha [git]\n- beta [sql, db]\n</available_skills>",
            "\n\n<available_skills>\n",
            skill_engine::render::ON_DEMAND_GUIDANCE
        )
    );
    assert!(!rendered.text.contains("hidden description"));
    assert_eq!(rendered.included, vec!["alpha", "beta"]);
    assert_eq!(rendered.omitted, 0);
}

#[test]
fn on_demand_empty_catalog_matches_catalog_bytes() {
    let rendered = OnDemandRenderer.render(&catalog([]), None).unwrap();
    assert_eq!(
        rendered.text,
        "\n\n<available_skills>\nNo skills available.\n</available_skills>"
    );
}

#[test]
fn on_demand_omits_whole_lines_under_budget() {
    let records = (0..8).map(|index| skill(&format!("skill-{index}"), "hidden"));
    let catalog = catalog(records);
    let full = OnDemandRenderer.render(&catalog, None).unwrap();
    let budget = full.chars - 12;
    let rendered = OnDemandRenderer.render(&catalog, Some(budget)).unwrap();
    assert!(rendered.chars <= budget);
    assert_eq!(rendered.included.len() + rendered.omitted, 8);
    assert!(rendered.omitted > 0);
    assert!(rendered.text.contains("- +"));
    assert!(
        rendered
            .text
            .ends_with("(use the skill tool to search)\n</available_skills>")
    );
    for name in &rendered.included {
        assert!(rendered.text.contains(&format!("- {name}")));
    }
}

#[test]
fn compact_clips_description_on_whole_scalars() {
    let long = "é".repeat(200);
    let rendered = CompactCatalogRenderer
        .render(&catalog([skill("alpha", &long)]), None)
        .unwrap();
    let expected_clip: String = long.chars().take(80).collect();
    assert!(
        rendered
            .text
            .contains(&format!("- alpha: {expected_clip}..."))
    );
    assert_eq!(rendered.chars, rendered.text.chars().count());
}

#[test]
fn compact_uses_default_budget_and_omission_line() {
    let records = (0..50).map(|index| {
        skill(
            &format!("skill-{index}"),
            "a description long enough to fill the compact catalog block",
        )
    });
    let rendered = CompactCatalogRenderer
        .render(&catalog(records), None)
        .unwrap();
    assert!(rendered.chars <= DEFAULT_COMPACT_BUDGET_CHARS);
    assert!(rendered.omitted > 0);
    assert_eq!(rendered.included.len() + rendered.omitted, 50);
    assert!(rendered.text.contains("- +"));
}

#[test]
fn compact_empty_catalog_matches_catalog_bytes() {
    let rendered = CompactCatalogRenderer.render(&catalog([]), None).unwrap();
    assert_eq!(
        rendered.text,
        "\n\n<available_skills>\nNo skills available.\n</available_skills>"
    );
}
