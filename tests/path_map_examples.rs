#![cfg(feature = "path_map")]
#![allow(
    dead_code,
    reason = "The tests call the example helpers directly, leaving each main unused."
)]

// Include each example in its own module to exercise its private helpers
// without copying the implementation or exposing a test API.

mod path_map {
    include!("../examples/path_map.rs");

    #[test]
    fn reports_alias_null_and_omission_in_source_order() {
        assert_eq!(
            check(YAML).unwrap(),
            [
                "5:18: pools[1].maxReplicas is 4 but minReplicas is 6 (value defined at 3:25)",
                "7:18: pools[2].maxReplicas cannot be null",
                "near 8:5: pools[3].maxReplicas is missing",
            ]
        );
    }
}

mod path_map_ignored {
    include!("../examples/path_map_ignored.rs");

    #[test]
    fn warning_points_to_the_dotted_key_above_its_value() {
        let (config, warnings) = load(YAML).unwrap();
        assert_eq!(config.servers[1].port, 443);
        assert_eq!(warnings, [r#"4:5: Unknown setting "old.tls""#]);
    }
}

mod path_map_migration {
    include!("../examples/path_map_migration.rs");

    #[test]
    fn reports_both_legacy_keys_even_with_null_and_multiline_values() {
        assert_eq!(
            load(LEGACY).unwrap_err(),
            "1:1: `sort` belongs under `set`\n\
             2:1: `allow-symlink` was removed. Use `external-symlinks` instead"
        );
    }

    #[test]
    fn an_empty_value_still_has_a_key() {
        let error = load("sort:\n").unwrap_err();
        assert_eq!(error, "1:1: `sort` belongs under `set`");
    }

    #[test]
    fn accepts_current_keys_and_ignores_unrelated_extensions() {
        let config = load(CURRENT).unwrap();
        assert_eq!(config.set.sort.as_deref(), Some("size"));
        assert!(!config.external_symlinks);

        let config = load("extension: {sort: null}\nexternal-symlinks: true").unwrap();
        assert!(config.external_symlinks);
        assert!(config.set.sort.is_none());
    }
}

mod path_map_settings {
    include!("../examples/path_map_settings.rs");

    #[test]
    fn omitted_fields_keep_defaults_but_explicit_null_overrides_them() {
        for yaml in ["{}", "", "# use defaults\n"] {
            let settings = load(yaml, defaults()).unwrap();
            assert_eq!(settings.font_size, 14);
            assert_eq!(settings.nickname.as_deref(), Some("reader"));
        }
        let settings = load("nickname: null", defaults()).unwrap();
        assert_eq!(settings.font_size, 14);
        assert_eq!(settings.nickname, None);
        assert_eq!(
            load("null", defaults()).unwrap_err(),
            "expected a settings mapping"
        );
    }

    #[test]
    fn errors_use_the_original_yaml_key_or_value_location() {
        let error = load("font_size:\n  large", defaults()).unwrap_err();
        assert!(error.starts_with("2:3: font_size:"), "{error}");
        assert_eq!(
            load("font_size: 30", defaults()).unwrap_err(),
            "1:12: font_size must be between 11 and 20"
        );
        assert_eq!(
            load("obsolete:\n  true", defaults()).unwrap_err(),
            "1:1: unknown setting \"obsolete\""
        );
    }

    #[test]
    fn invalid_defaults_have_no_yaml_location() {
        let mut values = defaults();
        values.insert("font_size".into(), json!("large"));
        let error = load("nickname: null", values).unwrap_err();
        assert!(error.starts_with("font_size:"), "{error}");

        let mut values = defaults();
        values.insert("font_size".into(), json!(30));
        assert_eq!(
            load("nickname: null", values).unwrap_err(),
            "font_size must be between 11 and 20"
        );
    }
}
