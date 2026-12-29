#![cfg(all(feature = "serialize", feature = "deserialize"))]

include!("../examples/surgical_editing.rs");

#[test]
fn shared_revision_example() -> Result<()> {
    main()
}

#[test]
fn edits_only_the_scalar_and_preserves_aliases() -> Result<()> {
    let yaml = "# Zürich\r\nrepos:\r\n  - rev: &pin v1  # v1\r\n  - rev: *pin\r\n  - rev: v1";
    let edited = update_revision(yaml, 0, "v2.0")?;
    assert_eq!(
        edited,
        "# Zürich\r\nrepos:\r\n  - rev: &pin v2.0  # v1\r\n  - rev: *pin\r\n  - rev: v1"
    );
    assert_eq!(revision(&edited, 1)?.value, "v2.0");
    assert!(update_revision(yaml, 1, "v2.0").is_err());
    Ok(())
}

#[test]
fn keeps_quote_style_and_escapes_the_replacement() -> Result<()> {
    let yaml = r#"repos: [{rev: 'v1#old'}, {rev: "v1"}]"#;
    let edited = update_revision(yaml, 0, "it's#new")?;
    let edited = update_revision(&edited, 1, r#"v"2"#)?;
    assert_eq!(edited, r#"repos: [{rev: 'it''s#new'}, {rev: "v\"2"}]"#);
    Ok(())
}

#[test]
fn quotes_ambiguous_and_flow_sensitive_revisions() -> Result<()> {
    let yaml = "repos: [{rev: v1}]";
    for next in ["1.10", "a,b", "v2 # tag"] {
        let edited = update_revision(yaml, 0, next)?;
        assert_eq!(edited, format!("repos: [{{rev: \"{next}\"}}]"));
    }
    Ok(())
}

#[test]
fn an_unchanged_revision_keeps_its_escape_spelling() -> Result<()> {
    let yaml = r#"repos: [{rev: "v\x31"}]"#;
    assert_eq!(update_revision(yaml, 0, "v1")?, yaml);
    Ok(())
}

#[test]
fn rejects_missing_and_block_revisions() {
    for yaml in [
        "repos: []",
        "repos: [{repo: local}]",
        "repos:\n  - rev: |\n      v1\n",
    ] {
        assert!(update_revision(yaml, 0, "v2").is_err());
    }
}
