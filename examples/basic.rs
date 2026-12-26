use skill_engine::{
    Catalog, ContentHash, LexicalConfig, RetrieveRequest, SkillRecord, StaticDiscovery, catalog,
    lexical,
};

fn main() -> skill_engine::Result<()> {
    let records = vec![
        SkillRecord::new(
            "git-release",
            "Cut a tagged release and open the changelog pull request",
            ContentHash::of("git-release body"),
        )
        .body("Read the changelog, propose a semver bump and tag after confirmation.")
        .tag("git")
        .tag("release"),
        SkillRecord::new(
            "code-review",
            "Review a pull request for correctness and style",
            ContentHash::of("code-review body"),
        )
        .body("Read the diff and comment on risks.")
        .tag("review"),
        SkillRecord::new(
            "sql-migration",
            "Write a database schema migration",
            ContentHash::of("sql-migration body"),
        )
        .body("Create a migration file and test it.")
        .tag("sql"),
    ];

    let display = catalog(StaticDiscovery::new(records.clone()));
    let shown: Catalog = display.refresh()?;
    println!("default catalog:{}", display.render(&shown, None)?.text);

    let search = lexical(StaticDiscovery::new(records), LexicalConfig::default());
    let indexed = search.refresh()?;
    println!("\ncompact catalog:{}", search.render(&indexed, None)?.text);
    for query in ["cut a release", "review pull request", "git-release"] {
        println!("\nquery: {query}");
        for hit in search.retrieve(&indexed, &RetrieveRequest::new(query).limit(2))? {
            println!("  {} ({:.3}) {:?}", hit.name, hit.score, hit.matched_fields);
        }
    }
    Ok(())
}
