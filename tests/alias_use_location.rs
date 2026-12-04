#![cfg(feature = "deserialize")]

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::Deserialize;
use serde_saphyr::{DefaultMessageFormatter, Error, Localizer, Location, SnippetMode};

const SCALAR: &str = "name: &n eighty\nport: *n\n";
const MAPPING: &str = "base: &b\n  port: eighty\ncopy: *b\n";

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Port {
    port: u16,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Config {
    name: Option<String>,
    port: Option<u16>,
    base: Option<BTreeMap<String, String>>,
    copy: Option<Port>,
}

fn parse(yaml: &str, reader: bool, snippet: bool) -> Error {
    let options = serde_saphyr::options! { with_snippet: snippet };
    if reader {
        serde_saphyr::from_reader_with_options::<_, Config>(yaml.as_bytes(), options).unwrap_err()
    } else {
        serde_saphyr::from_str_with_options::<Config>(yaml, options).unwrap_err()
    }
}

#[test]
fn plain_aliases_distinguish_use_definition_and_failure_locations() {
    for (yaml, expected) in [
        (
            SCALAR,
            "invalid u16 (defined at line 1, column 10) (used at line 2, column 7)",
        ),
        (
            MAPPING,
            "invalid u16 at line 2, column 9 (defined at line 2, column 3) (used at line 3, column 7)",
        ),
    ] {
        for reader in [false, true] {
            let error = parse(yaml, reader, true);
            assert_eq!(error.without_snippet().to_string(), expected);
            assert_eq!(
                error.render_with_options(serde_saphyr::render_options! {
                    snippets: SnippetMode::Off,
                }),
                expected
            );
            let plain = parse(yaml, reader, false);
            assert!(!matches!(plain, Error::WithSnippet { .. }));
            assert_eq!(plain.to_string(), expected);
        }
    }
}

#[rstest::rstest]
#[case("\u{754c}", 7)]
#[case("e\u{0301}", 6)]
fn definition_marker_aligns_with_anchored_scalar(#[case] key: &str, #[case] indent: usize) {
    // Keep the Unicode alignment regression for both rendering paths.
    for gap in ["", "# gap\n# gap\n"] {
        let yaml = format!("{key}: &n eighty\n{gap}port: *n\n");
        let expected = format!(
            "1 | {key}: &n eighty\n  | {spaces}^ defined here",
            spaces = " ".repeat(indent)
        );
        for reader in [false, true] {
            let rendered = parse(&yaml, reader, true).to_string();
            assert!(rendered.contains(&expected), "{rendered}");
        }
    }
}

#[test]
fn reader_reports_the_location_of_an_evicted_anchor_definition() {
    for gap in ["\n# padding".repeat(400), format!(" #{}", "x".repeat(4000))] {
        let yaml = format!("name: &n eighty{gap}\nport: *n\n");
        let streamed = parse(&yaml, true, true).to_string();
        assert!(streamed.contains("port: *n"), "{streamed}");
        assert!(streamed.contains("^ the value is used here"), "{streamed}");
        assert_eq!(
            streamed.lines().last(),
            Some("defined here at line 1, column 10"),
            "{streamed}"
        );

        let buffered = parse(&yaml, false, true).to_string();
        assert!(
            buffered.contains("name: &n eighty") && buffered.contains("^ defined here"),
            "{buffered}"
        );
    }
}

#[test]
fn same_line_alias_shares_a_window_only_when_the_definition_is_visible() {
    let yaml = "{name: &n eighty, port: *n}\n";
    let distance = yaml.find("*n").unwrap() - yaml.find("eighty").unwrap();
    for (radius, combined) in [(distance, true), (distance - 1, false)] {
        let err = serde_saphyr::from_str_with_options::<Config>(
            yaml,
            serde_saphyr::options! { crop_radius: radius },
        )
        .unwrap_err();
        let rendered = err.to_string();
        assert_eq!(
            rendered.contains("comes indirectly from the anchor"),
            !combined,
            "{rendered}"
        );
        assert!(
            rendered.contains("defined here") && rendered.contains("the value is used here"),
            "{rendered}"
        );
        // Both windows retain the alias or the definition even at the clipping boundary.
        assert!(
            rendered.contains("eighty") && rendered.contains("*n"),
            "{rendered}"
        );
    }
}

#[test]
fn adjacent_markers_align_after_storage_and_display_cropping() {
    // Context lines in a large window can already be cropped when the error is stored.
    let key = "x".repeat(100);
    let yaml = format!(
        "{key}: &n eighty # {}\r\nport:{}*n\r\n",
        "x".repeat(5000),
        " ".repeat(101)
    );
    let err = serde_saphyr::from_str_with_options::<Config>(
        &yaml,
        serde_saphyr::options! { crop_radius: 12 },
    )
    .unwrap_err();
    let rendered = err.to_string();
    let mut lines = rendered.lines();
    for (token, marker) in [
        ("eighty", "^ defined here"),
        ("*n", "^ the value is used here"),
    ] {
        let source = lines.find(|line| line.contains(token)).expect("source row");
        let label = lines.next().expect("marker row");
        assert!(source.contains('\u{2026}'), "{rendered}");
        let (prefix, _) = source.split_once(token).unwrap();
        assert_eq!(
            label.find(marker),
            Some(prefix.chars().count()),
            "{rendered}"
        );
    }
}

#[cfg(feature = "include")]
#[test]
fn alias_of_included_scalar_marks_the_definition_in_its_own_source() {
    let yaml = "name: &n !include value.yaml\nport: *n\n";
    let options =
        serde_saphyr::options! {}.with_include_resolver(|req: serde_saphyr::IncludeRequest| {
            assert_eq!(req.spec, "value.yaml");
            Ok(serde_saphyr::ResolvedInclude::new(
                req.spec,
                req.spec,
                serde_saphyr::InputSource::from_string("eighty\n".into()),
            ))
        });
    let error = serde_saphyr::from_str_with_options::<Config>(yaml, options).unwrap_err();
    let rendered = error.to_string();
    assert!(
        rendered.contains("2 | port: *n\n  |       ^ the value is used here"),
        "{rendered}"
    );
    assert!(rendered.contains(" ::: value.yaml:1:1\n"), "{rendered}");
    assert!(
        rendered.contains("1 | eighty\n  | ^ defined here"),
        "{rendered}"
    );
}

#[test]
fn empty_anchor_definition_at_end_of_line_shares_the_alias_excerpt() {
    let yaml = "- &n\n- *n\n";
    let error = serde_saphyr::from_str::<(Option<u16>, u16)>(yaml).unwrap_err();
    let locations = error.locations().unwrap();
    assert_eq!(locations.defined_location.span().len(), 0);
    let rendered = error.to_string();
    assert_eq!(rendered.matches("1 | - &n").count(), 1, "{rendered}");
    assert!(
        rendered.contains("1 | - &n\n  |     ^ defined here"),
        "{rendered}"
    );
    assert!(
        rendered.contains("2 | - *n\n  |   ^ the value is used here"),
        "{rendered}"
    );
}

struct Labels;

impl Localizer for Labels {
    fn attach_location<'a>(&self, base: Cow<'a, str>, loc: Location) -> Cow<'a, str> {
        Cow::Owned(format!("{base} [failure {}:{}]", loc.line(), loc.column()))
    }

    fn alias_defined_at(&self, loc: Location) -> String {
        format!(" [definition {}:{}]", loc.line(), loc.column())
    }

    fn alias_used_at(&self, loc: Location) -> String {
        format!(" [use {}:{}]\n\u{1b}", loc.line(), loc.column())
    }
}

#[test]
fn alias_use_hook_is_independent_and_escaped() {
    let formatter = DefaultMessageFormatter.with_localizer(&Labels);
    assert_eq!(
        parse(MAPPING, false, false).render_with_formatter(&formatter),
        r"invalid u16 [failure 2:9] [definition 2:3] [use 3:7]\n\u{1b}"
    );
    assert_eq!(
        serde_saphyr::from_str::<u16>("eighty")
            .unwrap_err()
            .without_snippet()
            .render_with_formatter(&formatter),
        "invalid u16 [failure 1:1]"
    );
}

#[test]
fn alias_use_remains_explicit_with_missing_or_coincident_definition() {
    for same_location in [false, true] {
        let mut error = parse(SCALAR, false, false);
        let Error::AliasError { locations, .. } = &mut error else {
            panic!("expected an alias error");
        };
        locations.defined_location = if same_location {
            locations.reference_location
        } else {
            Location::UNKNOWN
        };
        assert_eq!(
            error.to_string(),
            "invalid u16 at line 1, column 10 (used at line 2, column 7)"
        );
    }
}

#[test]
fn unknown_alias_use_keeps_the_definition_only_fallback() {
    assert_eq!(
        serde_saphyr::DefaultEnglishLocalizer.alias_used_at(Location::UNKNOWN),
        ""
    );
    let mut error = parse(SCALAR, false, false);
    let Error::AliasError { locations, .. } = &mut error else {
        panic!("expected an alias error");
    };
    locations.reference_location = Location::UNKNOWN;
    assert_eq!(error.to_string(), "invalid u16 at line 1, column 10");
    let formatter = DefaultMessageFormatter.with_localizer(&Labels);
    assert_eq!(
        error.render_with_formatter(&formatter),
        "invalid u16 [failure 1:10]"
    );
}

#[test]
fn snippet_and_miette_do_not_embed_plain_alias_use_suffixes() {
    let error = parse(SCALAR, false, true);
    let formatter = DefaultMessageFormatter.with_localizer(&Labels);
    let rendered = error.render_with_formatter(&formatter);
    assert!(rendered.contains("the value is used here"), "{rendered}");
    assert!(rendered.contains("defined here"), "{rendered}");
    assert!(!rendered.contains("[use"), "{rendered}");
    assert!(!rendered.contains("[definition"), "{rendered}");
    assert!(!rendered.contains("[failure"), "{rendered}");

    #[cfg(feature = "miette")]
    {
        let report = serde_saphyr::miette::to_miette_report_with_formatter(
            &error,
            SCALAR,
            "config.yaml",
            &formatter,
        );
        assert_eq!(report.to_string(), "invalid u16");
        let labels: Vec<_> = report.labels().expect("alias labels").collect();
        assert!(
            labels
                .iter()
                .any(|label| label.label() == Some("the value is used here"))
        );
    }
}
