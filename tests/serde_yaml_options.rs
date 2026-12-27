#![cfg(feature = "deserialize")]

use serde::Deserialize;
use serde_json::{Value, json};
use serde_saphyr::budget::BudgetBreach;
use serde_saphyr::{
    Options, budget, from_multiple_with_options, from_str_with_options, serde_yaml,
};
use std::collections::BTreeMap;

#[test]
fn scalars_follow_the_target_type() {
    let yaml = "[yes, OFF, True, 0755, 1_000, 0XFF, 0xFF, null, .inf]";
    let value: Value = from_str_with_options(yaml, serde_yaml!()).unwrap();
    let expected = json!(["yes", "OFF", true, "0755", "1_000", "0XFF", 255, null, null]);
    assert_eq!(value, expected);
    assert!(from_str_with_options::<bool>("yes", serde_yaml!()).is_err());
    assert!(from_str_with_options::<u32>("'42'", serde_yaml!()).is_err());

    #[derive(Deserialize)]
    struct Fields {
        name: String,
        empty: String,
        data: String,
    }

    let yaml = "!custom name: null\nempty:\ndata: !!binary SGVsbG8=\n";
    let fields: Fields = from_str_with_options(yaml, serde_yaml!()).unwrap();
    assert_eq!(fields.name, "null");
    assert_eq!(fields.empty, "");
    assert_eq!(fields.data, "SGVsbG8=");
}

#[test]
fn visitors_handle_duplicates_and_receive_literal_merge_keys() {
    let yaml = "a: 1\na: 2\n";
    let map: BTreeMap<String, u8> = from_str_with_options(yaml, serde_yaml!()).unwrap();
    assert_eq!(map["a"], 2);

    #[derive(Deserialize)]
    struct Record {
        #[serde(rename = "a")]
        _a: u8,
    }
    assert!(from_str_with_options::<Record>(yaml, serde_yaml!()).is_err());

    let yaml = "base: &b {a: 1}\ncopy: {<<: *b}\n";
    let value: Value = from_str_with_options(yaml, serde_yaml!()).unwrap();
    assert_eq!(value["copy"], json!({"<<": {"a": 1}}));
}

#[test]
fn document_positions_and_local_tag_names_are_preserved() {
    let yaml = "---\n--- null\n--- !Add 5\n---\nkey: \u{feff}text\n";
    let docs = from_multiple_with_options::<Value>(yaml, serde_yaml!()).unwrap();
    let expected = json!([null, null, {"Add": 5}, {"key": "\u{feff}text"}]);
    assert_eq!(Value::Array(docs), expected);
}

#[test]
fn parser_uses_libyaml_block_indentation() {
    assert!(from_str_with_options::<String>("|\ntext\n", serde_yaml!()).is_err());
}

#[test]
fn comments_and_snippets_follow_the_default_options() {
    let defaults = Options::default();
    let opts = serde_yaml!();
    assert_eq!(opts.emit_comments, defaults.emit_comments);
    assert_eq!(opts.with_snippet, defaults.with_snippet);
}

#[test]
fn resource_limits_are_inherited() {
    let defaults = Options::default();
    let opts = serde_yaml!();
    opts.validate().unwrap();
    assert_eq!(opts.budget_scope, defaults.budget_scope);
    assert_eq!(
        opts.alias_limits.max_total_replayed_events,
        defaults.alias_limits.max_total_replayed_events
    );
    let budget = opts.budget.unwrap();
    let default_budget = defaults.budget.unwrap();
    assert_eq!(budget.max_nodes, default_budget.max_nodes);
    assert_eq!(budget.max_depth, default_budget.max_depth);
    assert_eq!(budget.max_documents, default_budget.max_documents);
}

#[test]
fn overrides_take_precedence() {
    let opts = serde_yaml! {
        strict_booleans: false,
        budget: budget! { max_documents: 1 },
    };
    let value: Value = from_str_with_options("[yes, 0755]", opts.clone()).unwrap();
    assert_eq!(value, json!([true, "0755"]));
    let err = from_multiple_with_options::<bool>("yes\n--- no", opts).unwrap_err();
    assert!(matches!(
        err.budget_breach(),
        Some(BudgetBreach::Documents { documents: 2 })
    ));
}
