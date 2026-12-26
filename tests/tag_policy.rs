#![cfg(feature = "deserialize")]

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Value, json};
use serde_saphyr::{
    Error, Options, TagPolicy, Tagged, from_str_with_options, iter_from_str_with_options, options,
    read_with_options,
};

fn policy(tag_policy: TagPolicy) -> Options {
    options! { tag_policy: tag_policy }
}

#[test]
fn legacy_flag_requires_a_policy_that_rejects_unsupported_tags() {
    for mode in [
        TagPolicy::Default,
        TagPolicy::RejectUnsupported,
        TagPolicy::RejectUnsupportedAndBinary,
        TagPolicy::Reject,
    ] {
        let mut opts = policy(mode);
        opts.reject_unsupported_tags = true;
        opts.validate().unwrap();
        let error = from_str_with_options::<String>("!custom x", opts.clone()).unwrap_err();
        if mode == TagPolicy::Reject {
            assert!(matches!(
                error.without_snippet(),
                Error::TagNotAllowed { .. }
            ));
        } else {
            assert!(matches!(
                error.without_snippet(),
                Error::UnsupportedTag { .. }
            ));
        }
        let result = from_str_with_options::<String>("!!binary SGk=", opts);
        assert_eq!(
            result.is_ok(),
            matches!(mode, TagPolicy::Default | TagPolicy::RejectUnsupported)
        );
    }

    for mode in [TagPolicy::Accept, TagPolicy::RejectBinary] {
        let mut opts = policy(mode);
        opts.reject_unsupported_tags = true;
        assert!(matches!(opts.validate(), Err(Error::InvalidOptions { .. })));
        assert!(matches!(
            from_str_with_options::<String>("", opts.clone()),
            Err(Error::InvalidOptions { .. })
        ));
        let mut docs = iter_from_str_with_options::<String>("ok\n--- ok", opts);
        assert!(matches!(
            docs.next(),
            Some(Err(Error::InvalidOptions { .. }))
        ));
        assert!(docs.next().is_none());
    }
}

#[test]
fn unsupported_and_binary_tags_are_independent() {
    for mode in [
        TagPolicy::Default,
        TagPolicy::Accept,
        TagPolicy::RejectUnsupported,
    ] {
        let value = from_str_with_options::<String>("!!binary SGk=", policy(mode)).unwrap();
        assert_eq!(value, "Hi");
    }
    for mode in [
        TagPolicy::Default,
        TagPolicy::Accept,
        TagPolicy::RejectBinary,
    ] {
        let value = from_str_with_options::<Tagged<String>>("!binary SGk=", policy(mode)).unwrap();
        assert_eq!(value, Tagged("SGk=".into(), Some("!binary".into())));
    }
    for mode in [
        TagPolicy::RejectUnsupported,
        TagPolicy::RejectUnsupportedAndBinary,
    ] {
        let error = from_str_with_options::<IgnoredAny>("!custom text", policy(mode)).unwrap_err();
        assert!(matches!(
            error.without_snippet(),
            Error::UnsupportedTag { tag, .. } if tag == "!custom"
        ));
    }
}

#[test]
fn reject_binary_prevents_decoding_a_configuration_name() {
    #[derive(Debug, Deserialize)]
    struct Config {
        name: String,
    }

    // NVIDIA/NemoClaw#12472
    let yaml = "name: !!binary ZXhwbG9yZS10MTA=";
    let strict = policy(TagPolicy::RejectUnsupported);
    let config = from_str_with_options::<Config>(yaml, strict).unwrap();
    assert_eq!(config.name, "explore-t10");

    let opts = policy(TagPolicy::RejectUnsupportedAndBinary);
    let error = from_str_with_options::<Config>(yaml, opts).unwrap_err();
    assert!(matches!(
        error.without_snippet(),
        Error::TagNotAllowed { tag, location } if tag == "!!binary" && location.column() == 7
    ));
}

#[test]
fn binary_policies_use_the_resolved_tag_before_decoding() {
    for mode in [
        TagPolicy::RejectBinary,
        TagPolicy::RejectUnsupportedAndBinary,
    ] {
        for yaml in [
            "!!binary SGk=",
            "!<tag:yaml.org,2002:binary> SGk=",
            "%TAG !y! tag:yaml.org,2002:\n--- !y!binary SGk=",
            "ignored: [!!binary invalid-base64]",
        ] {
            let error = from_str_with_options::<IgnoredAny>(yaml, policy(mode)).unwrap_err();
            assert!(
                matches!(error.without_snippet(), Error::TagNotAllowed { .. }),
                "{yaml:?}: {error:?}"
            );
        }
        let value = from_str_with_options::<String>("!!str SGk=", policy(mode)).unwrap();
        assert_eq!(value, "SGk=");
        let mut opts = policy(mode);
        opts.ignore_binary_tag_for_string = true;
        let error = from_str_with_options::<String>("!!binary SGk=", opts).unwrap_err();
        assert!(matches!(
            error.without_snippet(),
            Error::TagNotAllowed { .. }
        ));
    }
    let yaml = "%TAG !! !\n--- !!binary SGk=";
    let value = from_str_with_options::<String>(yaml, policy(TagPolicy::RejectBinary)).unwrap();
    assert_eq!(value, "SGk=");
}

#[test]
fn reject_covers_explicit_tags_on_keys_collections_and_ignored_fields() {
    #[derive(Debug, Deserialize)]
    struct Empty {}

    for yaml in [
        "!!str name: value",
        "? !!seq [key]\n: value",
        "ignored: [! value]",
        "ignored: !custom {nested: value}",
        "ignored: !!map {nested: value}",
        "ignored: !!int [wrong-kind]",
    ] {
        let error = from_str_with_options::<Empty>(yaml, policy(TagPolicy::Reject)).unwrap_err();
        assert!(
            matches!(error.without_snippet(), Error::TagNotAllowed { .. }),
            "{yaml:?}: {error:?}"
        );
    }
}

#[test]
fn reject_allows_untagged_nodes_aliases_and_literal_text() {
    let yaml = "a: &a [1, true, null, '!!str data']\nb: *a\n";
    let value = from_str_with_options::<Value>(yaml, policy(TagPolicy::Reject)).unwrap();
    assert_eq!(value["a"], json!([1, true, null, "!!str data"]));
    assert_eq!(value["b"], value["a"]);
}

#[test]
fn rejected_tags_keep_their_handles_without_snippets() {
    use serde_saphyr::{DefaultMessageFormatter, Localizer, UserMessageFormatter};
    use std::borrow::Cow;

    struct German;
    impl Localizer for German {
        fn tag_not_allowed(&self, tag: &str) -> Cow<'static, str> {
            Cow::Owned(format!("Tag `{tag}` ist nicht erlaubt"))
        }
    }

    let yaml = "%TAG !y! tag:yaml.org,2002:\n--- !y!binary SGk=";
    let opts = options! { tag_policy: TagPolicy::RejectBinary, with_snippet: false };
    let error = from_str_with_options::<String>(yaml, opts).unwrap_err();
    assert!(matches!(
        &error,
        Error::TagNotAllowed { tag, .. } if tag == "!y!binary"
    ));
    let message = error.to_string();
    assert!(message.contains("YAML tag `!y!binary`"));
    assert!(!message.contains("SGk="));

    for rendered in [
        error.render_with_formatter(&DefaultMessageFormatter.with_localizer(&German)),
        error.render_with_formatter(&UserMessageFormatter.with_localizer(&German)),
    ] {
        assert!(rendered.contains("Tag `!y!binary` ist nicht erlaubt"));
    }
}

#[test]
fn rejected_tag_control_characters_are_escaped_when_rendered() {
    let opts = options! { tag_policy: TagPolicy::Reject, with_snippet: false };
    let error = from_str_with_options::<String>("!bad%0Aname value", opts).unwrap_err();
    assert!(matches!(
        &error,
        Error::TagNotAllowed { tag, .. } if tag == "!bad\nname"
    ));
    assert!(error.to_string().contains(r"!bad\nname"));
}

#[test]
fn rejection_points_to_the_tag_after_an_anchor() {
    let yaml = "é: &a !!str value";
    let error = from_str_with_options::<Value>(yaml, policy(TagPolicy::Reject)).unwrap_err();
    let Error::TagNotAllowed { tag, location } = error.without_snippet() else {
        panic!("{error:?}");
    };
    assert_eq!(tag, "!!str");
    assert_eq!((location.line(), location.column()), (1, 7));
    assert_eq!(location.span().offset(), 6);
    assert_eq!(location.span().byte_offset(), Some(7));
    assert_eq!(location.span().len(), 5);
    assert_eq!(location.span().byte_len(), Some(5));
}

#[test]
fn both_iterators_recover_after_tagged_collections_and_explicit_nulls() {
    fn check(mut docs: impl Iterator<Item = Result<Value, Error>>) {
        for (line, expected) in [(1, "!!seq"), (2, "!!null")] {
            let error = docs.next().unwrap().unwrap_err();
            assert!(matches!(
                error.without_snippet(),
                Error::TagNotAllowed { tag, location } if tag == expected && location.line() == line
            ));
        }
        assert_eq!(docs.next().unwrap().unwrap(), "ok");
        assert!(docs.next().is_none());
    }

    let yaml = "items: !!seq [1, 2]\n--- !!null null\n--- ok\n";
    check(iter_from_str_with_options(yaml, policy(TagPolicy::Reject)));
    let mut reader = yaml.as_bytes();
    check(read_with_options(&mut reader, policy(TagPolicy::Reject)));
}

#[cfg(feature = "include")]
#[test]
fn rejected_binary_points_to_the_included_source() {
    use serde_saphyr::{InputSource, ResolvedInclude, from_reader_with_options};

    let root = "config: !include child.yaml\n";
    let opts = policy(TagPolicy::RejectBinary).with_include_resolver(|request| {
        assert_eq!(request.spec, "child.yaml");
        Ok(ResolvedInclude::new(
            request.spec,
            "child.yaml",
            InputSource::from_string("id: 1\nname: !!binary SGk=\n".to_owned()),
        ))
    });

    for error in [
        from_str_with_options::<Value>(root, opts.clone()).unwrap_err(),
        from_reader_with_options::<_, Value>(root.as_bytes(), opts).unwrap_err(),
    ] {
        let Error::TagNotAllowed { tag, location } = error.without_snippet() else {
            panic!("{error:?}");
        };
        assert_eq!(tag, "!!binary");
        // The root is source 1 and its first include is source 2.
        assert_eq!(location.source_id(), 2);
        assert_eq!((location.line(), location.column()), (2, 7));
        assert_eq!(location.span().len(), 8);
    }
}

#[cfg(feature = "include")]
#[test]
fn reject_precedes_include_resolution() {
    let options = policy(TagPolicy::Reject)
        .with_include_resolver(|_| panic!("a rejected tag must not load the file"));
    let error = from_str_with_options::<String>("!include child.yaml", options).unwrap_err();
    assert!(matches!(
        error.without_snippet(),
        Error::TagNotAllowed { .. }
    ));
}
