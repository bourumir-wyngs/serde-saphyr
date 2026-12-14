#![cfg(all(feature = "serialize", feature = "deserialize"))]
mod tests {
    use serde::Deserialize;
    use serde_saphyr::budget::{BudgetBreach, BudgetReport};
    use serde_saphyr::{DuplicateKeyPolicy, Error, from_reader};
    use serde_saphyr::{
        from_str, from_str_multiple, from_str_multiple_with_options, from_str_with_options,
    };
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    fn unwrap_snippet(err: &Error) -> &Error {
        match err {
            Error::WithSnippet { error, .. } => error,
            other => other,
        }
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Details {
        city: String,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Person {
        name: String,
        age: usize,
        details: Details,
    }

    #[test]
    fn simple_nested_struct() {
        let y = "name: John\nage: 80\ndetails: { city: Paris }\n";
        let p: Person = from_str(y).unwrap();
        assert_eq!(p.name, "John");
        assert_eq!(p.age, 80);
        assert_eq!(p.details.city, "Paris");
    }

    #[test]
    fn simple_nested_struct_from_reader() {
        let y = "name: John\nage: 80\ndetails: { city: Paris }\n";
        let reader = std::io::Cursor::new(y.as_bytes().to_owned());
        let p: Person = from_reader(reader).unwrap();
        assert_eq!(p.name, "John");
        assert_eq!(p.age, 80);
        assert_eq!(p.details.city, "Paris");
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Named {
        name: String,
    }

    #[test]
    fn anchors_and_aliases_map_clone() {
        let y = "a: &A { name: John }\nb: *A\n";
        let m: HashMap<String, Named> = from_str(y).unwrap();
        assert_eq!(m.get("a").unwrap().name, "John");
        assert_eq!(m.get("b").unwrap().name, "John");
    }

    #[test]
    fn legacy_misplaced_bracket_in_flow_sequence_is_accepted() {
        #[derive(Debug, Deserialize, PartialEq)]
        struct Cfg {
            key: Vec<usize>,
        }

        let yaml = r#"
            key: [ 1, 2, 2
            ] # this sits wrongly but okay
        "#;

        let cfg: Cfg = from_str(yaml).unwrap();
        assert_eq!(cfg.key, vec![1, 2, 2]);
    }

    #[test]
    fn multiple_documents_deserialize_into_vec() {
        let yaml = "---\nname: John\nage: 80\ndetails:\n  city: Paris\n---\nname: Jane\nage: 42\ndetails:\n  city: London\n";
        let people: Vec<Person> = from_str_multiple(yaml).unwrap();
        assert_eq!(people.len(), 2);
        assert_eq!(people[0].name, "John");
        assert_eq!(people[1].name, "Jane");
    }

    #[test]
    fn multiple_documents_preserves_tagged_string_nullish_scalar() {
        let yaml = "--- !!str null
---
plain
";
        let values: Vec<String> = from_str_multiple(yaml).unwrap();
        assert_eq!(values, vec!["null", "plain"]);
    }

    #[test]
    fn multiple_documents_still_skips_explicit_null() {
        let yaml = "--- null
---
plain
";
        let values: Vec<String> = from_str_multiple(yaml).unwrap();
        assert_eq!(values, vec!["plain"]);
    }

    #[test]
    fn budget_violation_is_reported() {
        use std::collections::HashMap;

        let options = serde_saphyr::options! {
            with_snippet: false,
            budget: serde_saphyr::budget! {
                max_nodes: 1,
            },
        };

        let yaml = "a: 1\n";
        let err = from_str_with_options::<HashMap<String, String>>(yaml, options).unwrap_err();
        assert!(matches!(err, Error::Budget { .. }));
        assert!(matches!(
            err.budget_breach(),
            Some(BudgetBreach::Nodes { nodes: 2 })
        ));
        assert!(
            err.to_string()
                .contains("node count 2 exceeds Budget::max_nodes (1)")
        );
    }

    #[test]
    fn event_budget_error_names_the_configured_limit() {
        let options = serde_saphyr::options! {
            budget: serde_saphyr::budget! { max_events: 3 },
        };
        let err = from_str_with_options::<Vec<u8>>("[1, 2, 3]", options).unwrap_err();
        assert!(matches!(
            err.budget_breach(),
            Some(BudgetBreach::Events { events: 4 })
        ));
        assert!(
            err.to_string()
                .contains("event count 4 exceeds Budget::max_events (3)")
        );
    }

    #[test]
    fn immediate_budget_violation_delivers_report_once() {
        let reports = Rc::new(RefCell::new(Vec::<BudgetReport>::new()));
        let callback_reports = Rc::clone(&reports);
        let options = serde_saphyr::options! {
            budget: serde_saphyr::budget! {
                max_nodes: 1,
            },
        }
        .with_budget_report(move |report| callback_reports.borrow_mut().push(report));

        let err = from_str_with_options::<HashMap<String, String>>("a: 1\n", options).unwrap_err();
        assert!(matches!(
            unwrap_snippet(&err),
            Error::Budget {
                breach: BudgetBreach::Nodes { .. },
                ..
            }
        ));

        let reports = reports.borrow();
        assert_eq!(reports.len(), 1);
        assert!(matches!(
            reports[0].breached.as_ref(),
            Some(BudgetBreach::Nodes { nodes }) if *nodes == 2
        ));
    }

    #[test]
    fn successful_parse_delivers_budget_report_once() {
        let reports = Rc::new(RefCell::new(Vec::<BudgetReport>::new()));
        let callback_reports = Rc::clone(&reports);
        let options = serde_saphyr::options! {}
            .with_budget_report(move |report| callback_reports.borrow_mut().push(report));

        let value = from_str_with_options::<HashMap<String, String>>("a: 1\n", options).unwrap();
        assert_eq!(value.get("a").map(String::as_str), Some("1"));

        let reports = reports.borrow();
        assert_eq!(reports.len(), 1);
        assert!(reports[0].breached.is_none());
    }

    #[test]
    fn multiple_documents_budget_violation() {
        use std::collections::HashMap;

        let options = serde_saphyr::options! {
            budget: serde_saphyr::budget! {
                max_nodes: 1,
            },
        };

        let yaml = "a: 1\n---\nb: 2\n";
        let err = from_str_multiple_with_options::<HashMap<String, String>, Vec<_>>(yaml, options)
            .unwrap_err();
        assert!(matches!(
            unwrap_snippet(&err),
            Error::Budget {
                breach: BudgetBreach::Nodes { .. },
                ..
            }
        ));
    }

    #[test]
    fn multiple_documents_peek_scan_error_has_snippet() {
        let err =
            from_str_multiple::<String, Vec<_>>("@\n").expect_err("reserved indicator should fail");

        assert!(
            matches!(err, Error::WithSnippet { .. }),
            "expected snippet wrapper, got: {err:?}"
        );
        assert!(matches!(
            unwrap_snippet(&err),
            Error::ExternalMessage { .. }
        ));

        let rendered = err.to_string();
        assert!(
            rendered.contains("--> <input>:1:1"),
            "expected snippet location, got: {rendered}"
        );
        assert!(
            rendered.contains('@'),
            "expected offending input in snippet, got: {rendered}"
        );
    }

    #[test]
    fn anchor_with_nested_nonanchored_container_records_balanced_events() {
        #[derive(Deserialize, Debug, PartialEq)]
        struct Inner {
            m: String,
        }
        #[derive(Deserialize, Debug, PartialEq)]
        struct Outer {
            k: Inner,
        }

        let y = "a: &A { k: { m: v } }\nb: *A\n";
        let m: HashMap<String, Outer> = from_str(y).unwrap();
        assert_eq!(m["a"].k.m, "v");
        assert_eq!(m["b"].k.m, "v");
    }

    // ---------- YAML 1.2 floats ----------
    #[derive(Debug, Deserialize)]
    struct Floats {
        a: f64,
        b: f64,
        c: f32,
    }

    #[test]
    fn yaml12_float_specials() {
        let y = "a: .nan\nb: +.inf\nc: -.inf\n";
        let v: Floats = from_str(y).unwrap();
        assert!(v.a.is_nan());
        assert!(v.b.is_infinite() && v.b.is_sign_positive());
        assert!(v.c.is_infinite() && (v.c.is_sign_negative() as bool));
    }

    // ---------- Duplicate key policy ----------
    #[test]
    fn duplicate_keys_error_policy() {
        let y = "a: 1\na: 2\n";
        let err = from_str::<HashMap<String, i32>>(y).unwrap_err();
        assert!(matches!(
            unwrap_snippet(&err),
            Error::DuplicateMappingKey {
                key: Some(key),
                ..
            } if key == "a"
        ));
    }

    #[test]
    fn custom_tagged_string_key_has_distinct_yaml_key_identity() {
        let y = "a: 1\n!foo a: 2\n";
        let actual = from_str::<HashMap<String, i32>>(y)
            .expect("the custom tag makes this a distinct YAML key node");

        // The target type intentionally erases YAML tags, so HashMap's own key
        // equality still lets the later deserialized String value replace the first.
        assert_eq!(actual, HashMap::from([("a".to_owned(), 2)]));
    }

    #[test]
    fn duplicate_keys_first_wins_policy() {
        let y = "a: 1\na: 2\nb: 3\n";
        let opt = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::FirstWins,
        };
        let m = from_str_with_options::<HashMap<String, i32>>(y, opt).unwrap();
        assert_eq!(m.get("a"), Some(&1));
        assert_eq!(m.get("b"), Some(&3));
        assert_eq!(m.len(), 2);
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Background {
        color: String,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct BackgroundRoot {
        target: Background,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct BackgroundNestedRoot {
        background: Background,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct BackgroundRootWithBase {
        base: HashMap<String, String>,
        target: Background,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    enum BackgroundNode {
        Background { color: String },
    }

    #[test]
    fn duplicate_keys_last_wins_direct_struct() {
        let y = "color: red\ncolor: blue\n";
        let opt = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::LastWins,
        };
        let bg = from_str_with_options::<Background>(y, opt).unwrap();
        assert_eq!(bg.color, "blue");
    }

    #[test]
    fn duplicate_keys_last_wins_nested_struct() {
        let y = "background:\n  color: red\n  color: blue\n";
        let opt = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::LastWins,
        };
        let root = from_str_with_options::<BackgroundNestedRoot>(y, opt).unwrap();
        assert_eq!(root.background.color, "blue");
    }

    #[test]
    fn duplicate_keys_last_wins_struct_variant() {
        let y = "Background:\n  color: red\n  color: blue\n";
        let opt = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::LastWins,
        };
        let node = from_str_with_options::<BackgroundNode>(y, opt).unwrap();
        assert_eq!(
            node,
            BackgroundNode::Background {
                color: "blue".to_owned(),
            }
        );
    }

    #[test]
    fn duplicate_keys_first_wins_direct_struct() {
        let y = "color: red\ncolor: blue\n";
        let opt = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::FirstWins,
        };
        let bg = from_str_with_options::<Background>(y, opt).unwrap();
        assert_eq!(bg.color, "red");
    }

    #[test]
    fn duplicate_keys_error_direct_struct() {
        let y = "color: red\ncolor: blue\n";
        let opt = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::Error,
        };
        let err = from_str_with_options::<Background>(y, opt).unwrap_err();
        assert!(matches!(
            unwrap_snippet(&err),
            Error::DuplicateMappingKey {
                key: Some(key),
                ..
            } if key == "color"
        ));
    }

    #[test]
    fn duplicate_keys_last_wins_direct_struct_from_merge_source() {
        let y = r#"
target:
  <<: { color: red, color: blue }
"#;
        let opt = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::LastWins,
        };
        let root = from_str_with_options::<BackgroundRoot>(y, opt).unwrap();
        assert_eq!(root.target.color, "blue");
    }

    #[test]
    fn duplicate_keys_last_wins_struct_treats_merge_key_as_ordinary_when_configured() {
        #[derive(Debug, Deserialize, PartialEq)]
        struct HasMergeLikeField {
            #[serde(rename = "<<")]
            merge_like: HashMap<String, String>,
        }

        let y = r#"
<<: { color: blue }
"#;

        let opt = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::LastWins,
            merge_keys: serde_saphyr::options::MergeKeyPolicy::AsOrdinary,
        };

        let got = from_str_with_options::<HasMergeLikeField>(y, opt).unwrap();
        assert_eq!(
            got.merge_like.get("color").map(String::as_str),
            Some("blue")
        );
    }

    #[test]
    fn duplicate_keys_last_wins_struct_explicit_field_still_overrides_merge_source() {
        let y = r#"
target:
  <<: { color: red, color: blue }
  color: green
"#;

        let opt = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::LastWins,
        };

        let root = from_str_with_options::<BackgroundRoot>(y, opt).unwrap();
        assert_eq!(root.target.color, "green");
    }

    #[test]
    fn duplicate_keys_last_wins_direct_struct_from_aliased_merge_source() {
        let y = r#"
base: &B { color: red, color: blue }
target:
  <<: *B
"#;
        let opt = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::LastWins,
        };
        let root = from_str_with_options::<BackgroundRootWithBase>(y, opt).unwrap();
        assert_eq!(root.base.get("color").map(String::as_str), Some("blue"));
        assert_eq!(root.target.color, "blue");
    }

    #[test]
    fn duplicate_keys_first_wins_direct_struct_from_merge_source() {
        let y = r#"
target:
  <<: { color: red, color: blue }
"#;
        let opt = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::FirstWins,
        };
        let root = from_str_with_options::<BackgroundRoot>(y, opt).unwrap();
        assert_eq!(root.target.color, "red");
    }

    #[test]
    fn duplicate_keys_error_direct_struct_from_merge_source() {
        let y = r#"
target:
  <<: { color: red, color: blue }
"#;
        let opt = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::Error,
        };
        let err = from_str_with_options::<BackgroundRoot>(y, opt).unwrap_err();
        assert!(matches!(
            unwrap_snippet(&err),
            Error::DuplicateMappingKey {
                key: Some(key),
                ..
            } if key == "color"
        ));
    }

    #[test]
    fn duplicate_sequence_keys_policies() {
        let y = "?\n  - 1\n  - 2\n: first\n?\n  - 1\n  - 2\n: second\n";

        // Error policy should reject duplicate sequence keys.
        let err = from_str::<HashMap<Vec<i32>, String>>(y).unwrap_err();
        assert!(matches!(
            unwrap_snippet(&err),
            Error::DuplicateMappingKey { key: None, .. }
        ));

        let opt_first = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::FirstWins,
        };
        let first = from_str_with_options::<HashMap<Vec<i32>, String>>(y, opt_first).unwrap();
        assert_eq!(first.get(&vec![1, 2]).map(String::as_str), Some("first"));
        assert_eq!(first.len(), 1);

        let opt_last = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::LastWins,
        };
        let last = from_str_with_options::<HashMap<Vec<i32>, String>>(y, opt_last).unwrap();
        assert_eq!(last.get(&vec![1, 2]).map(String::as_str), Some("second"));
        assert_eq!(last.len(), 1);
    }

    #[derive(Debug, Deserialize, PartialEq, Eq, Hash)]
    struct StructKey {
        a: i32,
        b: String,
    }

    #[test]
    fn duplicate_struct_keys_policies() {
        let y = "?\n  a: 1\n  b: foo\n: 7\n?\n  a: 1\n  b: foo\n: 9\n";

        let err = from_str::<HashMap<StructKey, i32>>(y).unwrap_err();
        assert!(matches!(
            unwrap_snippet(&err),
            Error::DuplicateMappingKey { key: None, .. }
        ));

        let opt_first = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::FirstWins,
        };
        let first = from_str_with_options::<HashMap<StructKey, i32>>(y, opt_first).unwrap();
        assert_eq!(
            first.get(&StructKey {
                a: 1,
                b: "foo".into()
            }),
            Some(&7)
        );
        assert_eq!(first.len(), 1);

        let opt_last = serde_saphyr::options! {
            duplicate_keys: DuplicateKeyPolicy::LastWins,
        };
        let last = from_str_with_options::<HashMap<StructKey, i32>>(y, opt_last).unwrap();
        assert_eq!(
            last.get(&StructKey {
                a: 1,
                b: "foo".into()
            }),
            Some(&9)
        );
        assert_eq!(last.len(), 1);
    }

    mod hardening_policy_fixed_yaml_tests {
        use super::*;
        use serde::Deserialize;
        use serde_saphyr::from_str_with_options;
        use std::collections::HashMap;

        // ---------- Duplicate key policy: LastWins ----------
        #[test]
        fn duplicate_keys_last_wins_policy() {
            let y = "a: 1\na: 2\nb: 3\n";
            let opt = serde_saphyr::options! {
                duplicate_keys: DuplicateKeyPolicy::LastWins,
            };
            let m = from_str_with_options::<HashMap<String, i32>>(y, opt).unwrap();
            assert_eq!(m.get("a"), Some(&2));
            assert_eq!(m.get("b"), Some(&3));
            assert_eq!(m.len(), 2);
        }

        // ---------- Alias-bomb hardening: per-anchor expansion cap ----------
        //
        // NOTE: The previous version placed the anchored node as a *separate root node*,
        // which is invalid when deserializing into a mapping. Here we anchor the value
        // under a key ("defs") so the whole document is a single mapping.
        #[test]
        fn alias_per_anchor_expansion_limit() {
            // Anchor &A once, then reference it three times; cap expansions at 2.
            let y = "defs: &A { k: v }\nx: *A\ny: *A\nz: *A\n";
            let opt = serde_saphyr::options! {
                alias_limits: serde_saphyr::alias_limits! {
                    max_alias_expansions_per_anchor: 2,
                },
            };
            let err = from_str_with_options::<HashMap<String, HashMap<String, String>>>(y, opt)
                .unwrap_err();
            assert!(matches!(
                unwrap_snippet(&err),
                Error::AliasExpansionLimitExceeded { .. }
            ));
        }

        // ---------- Alias-bomb hardening: total replayed events cap ----------
        //
        // We define the anchor under "defs" and then use it twice in "list".
        // Each expansion of [1,2,3,4] injects 6 events (start, 4 scalars, end) → 12 total.
        // With a cap of 10 this must fail.
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Data {
            defs: Vec<u32>,
            list: Vec<Vec<u32>>,
        }

        #[test]
        fn alias_total_replayed_events_limit() {
            let y = "defs: &A [1, 2, 3, 4]\nlist: [*A, *A]\n";
            let opt = serde_saphyr::options! {
                alias_limits: serde_saphyr::alias_limits! {
                    max_total_replayed_events: 10,
                },
            };
            let err = from_str_with_options::<Data>(y, opt).unwrap_err();
            let err = unwrap_snippet(&err);
            assert!(
                matches!(err, Error::AliasReplayLimitExceeded { .. })
                    || matches!(
                        err,
                        Error::AliasError { error, .. }
                            if error.to_string().starts_with("alias replay limit exceeded")
                    )
            );
        }

        // ---------- Alias-bomb hardening: replay stack depth cap ----------
        //
        // Due to the design that *resolves aliases during recording* of anchors,
        // nested alias chains are flattened before use. To still verify the guard,
        // we set the maximum replay stack depth to 0 and trigger a single alias,
        // which must fail immediately.
        #[test]
        fn alias_replay_stack_depth_limit() {
            let y = "defs: &A [1]\nout: *A\n";
            let opt = serde_saphyr::options! {
                alias_limits: serde_saphyr::alias_limits! {
                    max_replay_stack_depth: 0,
                },
            };
            let err = from_str_with_options::<HashMap<String, Vec<u32>>>(y, opt).unwrap_err();
            assert!(matches!(
                unwrap_snippet(&err),
                Error::AliasReplayStackDepthExceeded { .. }
            ));
            assert!(err.budget_breach().is_none());
        }

        #[test]
        fn alias_replay_counts_toward_budget() {
            let yaml = "- &a [1, 2]\n- *a\n";
            for with_snippet in [false, true] {
                let options = serde_saphyr::options! {
                    with_snippet: with_snippet,
                    budget: serde_saphyr::budget! { max_nodes: 4 },
                };
                let err = from_str_with_options::<Vec<Vec<u32>>>(yaml, options).unwrap_err();
                assert_eq!(matches!(err, Error::WithSnippet { .. }), with_snippet);
                assert!(matches!(err.without_snippet(), Error::AliasError { .. }));
                assert!(matches!(
                    err.budget_breach(),
                    Some(BudgetBreach::Nodes { nodes: 5 })
                ));

                let locations = err.locations().unwrap();
                let alias = locations.reference_location;
                let anchor = locations.defined_location;
                assert_eq!(err.location(), Some(alias));
                assert_eq!((alias.line(), alias.column()), (2, 3));
                assert_eq!((anchor.line(), anchor.column()), (1, 6));
            }
        }

        #[test]
        fn merge_key_budget_still_counts_after_alias_value_replay() {
            let y = r#"
base: &base
  x: 1
root:
  keep: *base
  <<: *base
"#;

            let options = serde_saphyr::options! {
                budget: serde_saphyr::budget! {
                    max_merge_keys: 0,
                },
            };

            let err = from_str_with_options::<HashMap<String, serde_json::Value>>(y, options)
                .unwrap_err();
            assert!(matches!(
                unwrap_snippet(&err),
                Error::Budget {
                    breach: BudgetBreach::MergeKeys { .. },
                    ..
                }
            ));
        }

        #[test]
        fn explicitly_tagged_quoted_merge_key_alias_counts_toward_budget() {
            let y = r#"
merge_key: &merge_key !!merge '<<'
defaults: &defaults {a: 1}
target:
  *merge_key : *defaults
"#;

            let allowed_options = serde_saphyr::options! {
                budget: serde_saphyr::budget! {
                    max_merge_keys: 1,
                },
            };
            let parsed =
                from_str_with_options::<HashMap<String, serde_json::Value>>(y, allowed_options)
                    .unwrap();
            assert_eq!(parsed["target"]["a"], 1);

            let options = serde_saphyr::options! {
                budget: serde_saphyr::budget! {
                    max_merge_keys: 0,
                },
            };

            let err = from_str_with_options::<HashMap<String, serde_json::Value>>(y, options)
                .unwrap_err();
            assert!(matches!(err.without_snippet(), Error::AliasError { .. }));
            assert!(matches!(
                err.budget_breach(),
                Some(BudgetBreach::MergeKeys { merge_keys: 1 })
            ));
            let locations = err.locations().expect("alias error must report locations");
            assert_eq!(locations.reference_location.line(), 5);
            assert_eq!(locations.defined_location.line(), 2);
            assert_eq!(err.location().map(|location| location.line()), Some(5));
        }
    }
}
