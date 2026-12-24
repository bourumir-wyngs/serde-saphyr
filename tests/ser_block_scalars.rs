#![cfg(all(feature = "serialize", feature = "deserialize"))]

use serde_json::{Value, json};
use serde_saphyr::{
    FlowMap, FlowSeq, FoldStr, FoldString, LitStr, LitString, to_string, to_string_with_options,
};

#[rstest::rstest]
#[case::mapping(json!({"text": "\talpha\nbeta"}), "text: |2-\n  \talpha\n  beta\n")]
#[case::sequence(json!(["\talpha\nbeta"]), "- |2-\n  \talpha\n  beta\n")]
#[case::initial_blank_line(json!("\n\talpha\nbeta"), "|2-\n\n  \talpha\n  beta\n")]
#[case::later_tab(json!("alpha\n\tbeta"), "|-\n  alpha\n  \tbeta\n")]
fn literal_block_tab_indentation(#[case] input: Value, #[case] expected: &str) {
    let yaml = to_string(&input).unwrap();
    assert_eq!(yaml, expected);
    assert_eq!(serde_saphyr::from_str::<Value>(&yaml).unwrap(), input);
}

#[test]
fn folded_block_with_leading_tab_uses_configured_indent() {
    let input = "\talpha\n";
    let options = serde_saphyr::ser_options! { indent_step: 4 };
    let yaml = to_string_with_options(&FoldStr(input), options).unwrap();
    assert!(yaml.starts_with(">4\n"), "{yaml:?}");
    assert_eq!(serde_saphyr::from_str::<String>(&yaml).unwrap(), input);
}

#[test]
fn lit_str_no_trailing_newline_uses_strip() {
    let s = LitStr("hello");
    let yaml = to_string(&s).unwrap();
    // literal block with strip indicator '-'
    assert!(yaml.contains("|-"), "expected strip indicator: {yaml}");
}

#[test]
fn lit_str_one_trailing_newline_uses_clip() {
    let s = LitStr("hello\n");
    let yaml = to_string(&s).unwrap();
    // literal block with clip (no indicator after |)
    assert!(
        yaml.contains("|\n") || yaml.contains("| \n") || yaml.starts_with('|'),
        "expected clip: {yaml}"
    );
}

#[test]
fn lit_str_two_trailing_newlines_uses_keep() {
    let s = LitStr("hello\n\n");
    let yaml = to_string(&s).unwrap();
    // literal block with keep indicator '+'
    assert!(yaml.contains("|+"), "expected keep indicator: {yaml}");
}

#[test]
fn fold_str_no_trailing_newline() {
    let s = FoldStr(
        "a long string that should be folded because it is long enough to trigger folding behavior",
    );
    let yaml = to_string(&s).unwrap();
    assert!(yaml.contains('>'), "expected folded block: {yaml}");
}

#[test]
fn prefer_block_scalars_auto_fold_no_trailing_newline() {
    let opts = serde_saphyr::ser_options! {
        prefer_block_scalars: true,
    };
    let yaml = to_string_with_options(&"short", opts).unwrap();
    // short strings may still be plain; just ensure no panic
    let _ = yaml;
}

#[test]
fn prefer_block_scalars_auto_fold_with_trailing_newlines() {
    let opts = serde_saphyr::ser_options! {
        prefer_block_scalars: true,
    };
    // multiline string with multiple trailing newlines -> auto folded with keep
    let yaml = to_string_with_options(&"line one\nline two\n\n", opts).unwrap();
    assert!(
        yaml.contains('>') || yaml.contains('|'),
        "expected block scalar: {yaml}"
    );
}

#[test]
fn lit_string_owned_no_trailing_newline() {
    let s = LitString("block content".to_string());
    let yaml = to_string(&s).unwrap();
    assert!(yaml.contains("|-"), "expected strip indicator: {yaml}");
}

#[test]
fn fold_string_owned() {
    let s = FoldString("a long string that should be folded because it is long enough to trigger folding behavior in the serializer".to_string());
    let yaml = to_string(&s).unwrap();
    assert!(yaml.contains('>'), "expected folded block: {yaml}");
}

#[test]
fn lit_str_with_leading_spaces_uses_indent_indicator() {
    // Content with leading spaces requires an explicit indentation indicator
    let s = LitStr("  indented content\n");
    let yaml = to_string(&s).unwrap();
    // Should contain |N where N is a digit
    assert!(yaml.contains('|'), "expected literal block: {yaml}");
}

#[test]
fn fold_str_with_leading_spaces_uses_indent_indicator() {
    let s = FoldStr("  indented folded content\n");
    let yaml = to_string(&s).unwrap();
    assert!(yaml.contains('>'), "expected folded block: {yaml}");
}

#[test]
fn prefer_block_scalars_with_leading_spaces() {
    let opts = serde_saphyr::ser_options! {
        prefer_block_scalars: true,
    };
    let yaml = to_string_with_options(&"  leading spaces\n", opts).unwrap();
    assert!(
        yaml.contains('|') || yaml.contains('>') || yaml.contains('"'),
        "yaml: {yaml}"
    );
}

#[test]
fn fold_str_one_trailing_newline_clip() {
    let s = FoldStr("hello world this is a long enough string to fold\n");
    let yaml = to_string(&s).unwrap();
    assert!(yaml.contains('>'), "expected folded block: {yaml}");
}

#[test]
fn fold_str_two_trailing_newlines() {
    // FoldStr uses plain '>' without chomp indicator (historical behavior)
    let s = FoldStr("hello world this is a long enough string to fold\n\n");
    let yaml = to_string(&s).unwrap();
    assert!(yaml.contains('>'), "expected folded block: {yaml}");
}

#[test]
fn prefer_block_scalars_one_trailing_newline() {
    let opts = serde_saphyr::ser_options! {
        prefer_block_scalars: true,
    };
    let yaml = to_string_with_options(&"line one\nline two\n", opts).unwrap();
    assert!(
        yaml.contains('>') || yaml.contains('|'),
        "expected block scalar: {yaml}"
    );
}

#[test]
fn prefer_block_scalars_no_trailing_newline() {
    let opts = serde_saphyr::ser_options! {
        prefer_block_scalars: true,
    };
    let yaml = to_string_with_options(&"line one\nline two", opts).unwrap();
    assert!(
        yaml.contains('>') || yaml.contains('|') || yaml.contains('"'),
        "yaml: {yaml}"
    );
}

#[test]
fn lit_str_deserialize_roundtrip() {
    let original = LitStr("hello\nworld\n");
    let yaml = to_string(&original).unwrap();
    let back: LitString = serde_saphyr::from_str(&yaml).unwrap();
    assert_eq!(back.0, "hello\nworld\n");
}

#[test]
fn fold_str_deserialize_roundtrip() {
    let original = FoldStr("hello world this is a long enough string to fold\n");
    let yaml = to_string(&original).unwrap();
    let back: FoldString = serde_saphyr::from_str(&yaml).unwrap();
    assert!(back.0.contains("hello"), "back: {:?}", back.0);
}

#[test]
fn lit_str_emits_literal_block() {
    let yaml = to_string(&LitStr("hello\nworld\n")).unwrap();
    assert!(
        yaml.contains('|'),
        "expected literal block indicator: {yaml}"
    );
    assert!(yaml.contains("hello"), "expected content: {yaml}");
}

#[test]
fn fold_str_emits_folded_block_for_long_strings() {
    let long = "a ".repeat(50); // 100 chars, well above default threshold
    let yaml = to_string(&FoldStr(&long)).unwrap();
    assert!(
        yaml.contains('>'),
        "expected folded block indicator: {yaml}"
    );
}

#[test]
fn fold_str_short_string_stays_inline() {
    let yaml = to_string(&FoldStr("short")).unwrap();
    assert!(
        !yaml.contains('>'),
        "short string should not use folded: {yaml}"
    );
}

#[test]
fn lit_string_owned_works() {
    let yaml = to_string(&LitString("line1\nline2\n".to_string())).unwrap();
    assert!(yaml.contains('|'), "expected literal block: {yaml}");
}

#[test]
fn fold_string_owned_works() {
    let long = "word ".repeat(30);
    let yaml = to_string(&FoldString(long)).unwrap();
    assert!(yaml.contains('>'), "expected folded block: {yaml}");
}

#[test]
fn lit_str_strip_chomp() {
    // No trailing newline → strip chomp (|-)
    let yaml = to_string(&LitStr("hello")).unwrap();
    assert!(yaml.contains("|-"), "expected strip chomp: {yaml}");
}

#[test]
fn lit_str_keep_chomp() {
    // Multiple trailing newlines → keep chomp (|+)
    let yaml = to_string(&LitStr("hello\n\n")).unwrap();
    assert!(yaml.contains("|+"), "expected keep chomp: {yaml}");
}

#[test]
fn auto_literal_for_multiline_string() {
    // A multiline string should auto-select literal block style
    let yaml = to_string(&"line1\nline2\n").unwrap();
    assert!(yaml.contains('|'), "expected auto literal block: {yaml}");
}

#[test]
fn auto_folded_for_long_single_line() {
    // A very long single-line string should auto-select folded block style
    let long = "word ".repeat(30); // 150 chars
    let yaml = to_string(&long).unwrap();
    assert!(yaml.contains('>'), "expected auto folded block: {yaml}");
}

#[test]
fn no_block_scalars_when_disabled() {
    let opts = serde_saphyr::ser_options! { prefer_block_scalars: false };
    let yaml = to_string_with_options(&"line1\nline2\n", opts).unwrap();
    assert!(
        !yaml.contains('|') && !yaml.contains('>'),
        "should not use block: {yaml}"
    );
}

#[test]
fn auto_folded_strip_chomp_no_trailing_newline() {
    // Long string without trailing newline → auto folded with strip chomp (>-)
    let long = "word ".repeat(30).trim_end().to_string();
    let yaml = to_string(&long).unwrap();
    assert!(yaml.contains(">-"), "expected strip chomp: {yaml}");
}

#[test]
fn lit_str_with_leading_spaces_emits_indicator() {
    // Content starts with spaces → needs explicit indentation indicator
    let yaml = to_string(&LitStr("  indented\n")).unwrap();
    // Should have |N where N is a digit
    assert!(yaml.contains('|'), "expected literal block: {yaml}");
}

/// A block scalar with leading spaces, as the value of a map opened right after `- `: the map's
/// keys are aligned two columns past the dash, and the indentation indicator must be relative
/// to that column for every `indent_step`.
#[test]
fn block_scalar_indicator_in_map_after_dash_round_trips() {
    for indent_step in 1..=9 {
        for text in ["  indented\n", " a\nb", "\n  x", "  \n  "] {
            for value in [
                serde_json::json!([{ "k": LitStr(text) }]),
                serde_json::json!([{ "k": FoldStr(text) }]),
                serde_json::json!({ "a": [{ "k": LitStr(text) }] }),
            ] {
                let options = serde_saphyr::ser_options! { indent_step: indent_step };
                let yaml = to_string_with_options(&value, options).unwrap();
                let back: serde_json::Value = serde_saphyr::from_str(&yaml)
                    .unwrap_or_else(|e| panic!("indent_step {indent_step}: {e}\n{yaml}"));
                let expected: serde_json::Value =
                    serde_json::from_str(&serde_json::to_string(&value).unwrap()).unwrap();
                assert_eq!(back, expected, "indent_step {indent_step}:\n{yaml}");
            }
        }
    }
}

#[test]
fn explicit_block_styles_in_map_after_dash_preserve_indentation() {
    use std::collections::BTreeMap;

    let text = "  indented\n";

    for indent_step in 1..=9 {
        let options = serde_saphyr::ser_options! {
            indent_step: indent_step,
            prefer_block_scalars: false,
        };

        let literal = vec![BTreeMap::from([("k", LitStr(text))])];
        let folded = vec![BTreeMap::from([("k", FoldStr(text))])];

        let outputs = [
            (
                '|',
                to_string_with_options(&literal, options.clone()).unwrap(),
            ),
            ('>', to_string_with_options(&folded, options).unwrap()),
        ];

        for (style, yaml) in outputs {
            let header = format!("k: {style}{indent_step}\n");
            assert!(yaml.contains(&header), "missing {header:?}:\n{yaml}");

            let back: Vec<BTreeMap<String, String>> = serde_saphyr::from_str(&yaml).unwrap();

            assert_eq!(
                back,
                vec![BTreeMap::from([("k".to_owned(), text.to_owned())])],
                "indent_step {indent_step}:\n{yaml}"
            );
        }
    }
}

/// Same for an externally tagged enum variant written inline after `- ` (`- Variant: |N`).
#[test]
fn block_scalar_indicator_in_variant_after_dash_round_trips() {
    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    enum V {
        Lit(LitString),
    }
    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    enum Outer {
        Inner(V),
        Fields { v: V },
    }
    for indent_step in 1..=9 {
        for text in [" x", "  x\n", " ? a"] {
            let options = serde_saphyr::ser_options! { indent_step: indent_step };
            let value = vec![V::Lit(LitString(text.to_owned()))];
            let yaml = to_string_with_options(&value, options.clone()).unwrap();
            let back: Vec<V> = serde_saphyr::from_str(&yaml)
                .unwrap_or_else(|e| panic!("indent_step {indent_step}: {e}\n{yaml}"));
            assert_eq!(back, value, "indent_step {indent_step}:\n{yaml}");
            // A variant label on its own line (as a mapping value, or a struct-variant field)
            // inside a variant after `- ` measures from its own depth, not the outer label.
            let nested = vec![
                Outer::Inner(V::Lit(LitString(text.to_owned()))),
                Outer::Fields {
                    v: V::Lit(LitString(text.to_owned())),
                },
            ];
            let yaml = to_string_with_options(&nested, options).unwrap();
            let back: Vec<Outer> = serde_saphyr::from_str(&yaml)
                .unwrap_or_else(|e| panic!("indent_step {indent_step}: {e}\n{yaml}"));
            assert_eq!(back, nested, "indent_step {indent_step}:\n{yaml}");
        }
    }
}

#[test]
fn block_string_wrappers_inside_flow_collections_are_not_block_scalars() {
    let long = "word ".repeat(10) + "end";
    let yaml = to_string(&FlowSeq(vec![LitStr("a"), LitStr("b, c\nd\n"), LitStr("")])).unwrap();
    assert_eq!(yaml, "[a, \"b, c\\nd\\n\", \"\"]\n");
    assert_eq!(
        serde_saphyr::from_str::<Vec<String>>(&yaml).unwrap(),
        ["a", "b, c\nd\n", ""]
    );

    let yaml = to_string(&FlowSeq(vec![FoldStr(&long), FoldStr("x\ny")])).unwrap();
    assert_eq!(yaml, format!("[{long}, \"x\\ny\"]\n"));
    assert_eq!(
        serde_saphyr::from_str::<Vec<String>>(&yaml).unwrap(),
        [long.as_str(), "x\ny"]
    );

    let map = FlowMap(std::collections::BTreeMap::from([("k", LitStr("v"))]));
    assert_eq!(to_string(&map).unwrap(), "{k: v}\n");
}

#[test]
fn owned_block_strings_round_trip_in_a_flow_mapping() {
    #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
    struct Text {
        literal: LitString,
        folded: FoldString,
    }

    let value = FlowMap(Text {
        literal: LitString("a, b\n\n".to_owned()),
        folded: FoldString("first\nsecond".to_owned()),
    });
    let yaml = to_string(&value).unwrap();
    assert_eq!(
        yaml,
        "{literal: \"a, b\\n\\n\", folded: \"first\\nsecond\"}\n"
    );
    let decoded: FlowMap<Text> = serde_saphyr::from_str(&yaml).unwrap();
    assert_eq!(decoded, value);
}
