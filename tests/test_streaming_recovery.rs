#![cfg(feature = "deserialize")]
//! Tests for streaming reader error recovery.

use serde::Deserialize;
use std::io::Cursor;

#[derive(Debug, Deserialize, PartialEq)]
struct Point {
    x: i32,
    y: i32,
}

/// Test that after a deserialization error, the iterator recovers and continues
/// to the next document.
#[test]
fn streaming_reader_recovers_after_deserialization_error() {
    // First document has a type error (y is not a number)
    // Second document is valid
    let yaml = b"x: 1\ny: not_a_number\n---\nx: 10\ny: 20\n";
    let mut reader = Cursor::new(&yaml[..]);

    let results: Vec<Result<Point, _>> = serde_saphyr::read(&mut reader).collect();

    assert_eq!(
        results.len(),
        2,
        "Should have 2 results (1 error + 1 success)"
    );
    assert!(results[0].is_err(), "First document should fail");
    assert!(results[1].is_ok(), "Second document should succeed");
    assert_eq!(results[1].as_ref().unwrap(), &Point { x: 10, y: 20 });
}

/// Test recovery with multiple errors followed by valid documents.
#[test]
fn streaming_reader_recovers_multiple_errors() {
    // Doc 1: error (missing y)
    // Doc 2: error (wrong type for x)
    // Doc 3: valid
    // Doc 4: valid
    let yaml = b"x: 1\n---\nx: bad\ny: 2\n---\nx: 100\ny: 200\n---\nx: 300\ny: 400\n";
    let mut reader = Cursor::new(&yaml[..]);

    let results: Vec<Result<Point, _>> = serde_saphyr::read(&mut reader).collect();

    assert_eq!(results.len(), 4, "Should have 4 results");
    assert!(
        results[0].is_err(),
        "First document should fail (missing y)"
    );
    assert!(results[1].is_err(), "Second document should fail (bad x)");
    assert!(results[2].is_ok(), "Third document should succeed");
    assert_eq!(results[2].as_ref().unwrap(), &Point { x: 100, y: 200 });
    assert!(results[3].is_ok(), "Fourth document should succeed");
    assert_eq!(results[3].as_ref().unwrap(), &Point { x: 300, y: 400 });
}

/// Test that error in the last document doesn't cause issues.
#[test]
fn streaming_reader_error_in_last_document() {
    // Doc 1: valid
    // Doc 2: error (no more documents after)
    let yaml = b"x: 5\ny: 6\n---\nx: bad\ny: bad\n";
    let mut reader = Cursor::new(&yaml[..]);

    let results: Vec<Result<Point, _>> = serde_saphyr::read(&mut reader).collect();

    assert_eq!(results.len(), 2, "Should have 2 results");
    assert!(results[0].is_ok(), "First document should succeed");
    assert_eq!(results[0].as_ref().unwrap(), &Point { x: 5, y: 6 });
    assert!(results[1].is_err(), "Second document should fail");
}

/// Test recovery when error occurs mid-document with nested structure.
#[test]
fn streaming_reader_recovers_from_nested_error() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Nested {
        name: String,
        point: Point,
    }

    // Doc 1: error in nested structure
    // Doc 2: valid
    let yaml =
        b"name: first\npoint:\n  x: 1\n  y: bad\n---\nname: second\npoint:\n  x: 2\n  y: 3\n";
    let mut reader = Cursor::new(&yaml[..]);

    let results: Vec<Result<Nested, _>> = serde_saphyr::read(&mut reader).collect();

    assert_eq!(results.len(), 2, "Should have 2 results");
    assert!(results[0].is_err(), "First document should fail");
    assert!(results[1].is_ok(), "Second document should succeed");
    assert_eq!(
        results[1].as_ref().unwrap(),
        &Nested {
            name: "second".to_string(),
            point: Point { x: 2, y: 3 }
        }
    );
}

/// Test that all valid documents work without recovery needed.
#[test]
fn streaming_reader_all_valid_documents() {
    let yaml = b"x: 1\ny: 2\n---\nx: 3\ny: 4\n---\nx: 5\ny: 6\n";
    let mut reader = Cursor::new(&yaml[..]);

    let results: Vec<Result<Point, _>> = serde_saphyr::read(&mut reader).collect();

    assert_eq!(results.len(), 3, "Should have 3 results");
    assert!(results.iter().all(|r| r.is_ok()), "All should succeed");
    assert_eq!(results[0].as_ref().unwrap(), &Point { x: 1, y: 2 });
    assert_eq!(results[1].as_ref().unwrap(), &Point { x: 3, y: 4 });
    assert_eq!(results[2].as_ref().unwrap(), &Point { x: 5, y: 6 });
}

/// Test recovery with explicit document markers.
#[test]
fn streaming_reader_recovers_with_explicit_markers() {
    // Using explicit document start (---) and end (...) markers
    let yaml = b"---\nx: bad\ny: 1\n...\n---\nx: 10\ny: 20\n...\n";
    let mut reader = Cursor::new(&yaml[..]);

    let results: Vec<Result<Point, _>> = serde_saphyr::read(&mut reader).collect();

    assert_eq!(results.len(), 2, "Should have 2 results");
    assert!(results[0].is_err(), "First document should fail");
    assert!(results[1].is_ok(), "Second document should succeed");
    assert_eq!(results[1].as_ref().unwrap(), &Point { x: 10, y: 20 });
}

/// Test that budget limits are enforced while skipping after a deserialization error.
#[test]
fn streaming_recovery_respects_budget_limits_while_skipping() {
    // Doc 1: deserialization error (x is wrong type for Point)
    // Then a very large sequence in the same document that should exceed max_events
    // while the recovery path skips to the next document boundary.
    // Doc 2: valid but should not be reached because budget is exhausted first.
    let mut yaml = String::from("x: bad\ny: 1\nspill:\n");
    for _ in 0..500 {
        yaml.push_str("  - 1\n");
    }
    yaml.push_str("---\nx: 10\ny: 20\n");

    let mut reader = Cursor::new(yaml.into_bytes());
    let options = serde_saphyr::options! {
        budget: serde_saphyr::budget! {
            max_events: 64,
        },
    };

    let mut iter = serde_saphyr::read_with_options::<_, Point>(&mut reader, options);

    let first = iter.next().expect("expected first result");
    assert!(first.is_err(), "First document should fail");

    // Recovery skipping should consume budget and stop iteration before doc 2.
    assert!(
        iter.next().is_none(),
        "Iterator should stop after budget exhaustion"
    );
}

#[test]
fn per_document_node_limit_ends_iteration() {
    use serde_saphyr::budget::BudgetBreach;

    let options = serde_saphyr::options! {
        budget: serde_saphyr::budget! { max_nodes: 4 },
    };
    let mut input = b"a\n---\n[1,2,3,4,5,6]\n---\nc\n".as_slice();
    let mut docs = serde_saphyr::read_with_options::<_, serde_json::Value>(&mut input, options);

    assert_eq!(docs.next().unwrap().unwrap(), "a");
    let error = docs.next().unwrap().unwrap_err();
    assert!(matches!(
        error.budget_breach(),
        Some(BudgetBreach::Nodes { nodes: 5 })
    ));
    assert!(docs.next().is_none());
}

#[test]
fn syntax_errors_are_reported_for_each_malformed_document() {
    let yaml = concat!(
        "text: |\n",
        "  first\n",
        "  ---\n",
        "  last\n",
        "---\n",
        "broken: [\n",
        "---\n",
        "bad: \"\\q\"\n",
        "  ---\n",
        "---suffix\n",
        "--- {after: 42}\n",
    );
    let mut reader = yaml.as_bytes();
    let mut docs = serde_saphyr::read::<_, serde_json::Value>(&mut reader);

    assert_eq!(
        docs.next().unwrap().unwrap(),
        serde_json::json!({ "text": "first\n---\nlast\n" })
    );
    for line in [6, 8] {
        let error = docs.next().expect("missing syntax error").unwrap_err();
        assert!(matches!(
            error.without_snippet(),
            serde_saphyr::Error::ExternalMessage { .. }
        ));
        assert_eq!(error.location().unwrap().line(), line);
    }
    assert_eq!(
        docs.next().unwrap().unwrap(),
        serde_json::json!({ "after": 42 })
    );
    assert!(docs.next().is_none());
    assert!(docs.next().is_none());
}

#[test]
fn recovery_reads_past_a_syntax_error_only_on_the_next_call() {
    use std::cell::Cell;
    use std::io::{self, Read};

    struct DisconnectedTail<'a>(&'a Cell<bool>);

    impl Read for DisconnectedTail<'_> {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            assert!(
                self.0.get(),
                "recovery read ahead before returning the syntax error"
            );
            Err(io::ErrorKind::ConnectionReset.into())
        }
    }

    let syntax_error_returned = Cell::new(false);
    let prefix = b"@invalid\n# padding for ordinary scanner lookahead\n";
    let mut reader = prefix
        .as_slice()
        .chain(DisconnectedTail(&syntax_error_returned));
    let mut docs = serde_saphyr::read::<_, serde_json::Value>(&mut reader);

    let syntax_error = docs.next().unwrap().unwrap_err();
    let location = syntax_error.location().unwrap();
    assert_eq!((location.line(), location.column()), (1, 1));
    syntax_error_returned.set(true);

    let io_error = docs
        .next()
        .expect("I/O failure during recovery")
        .unwrap_err();
    assert!(matches!(
        io_error.without_snippet(),
        serde_saphyr::Error::IOError { cause } if cause.kind() == io::ErrorKind::ConnectionReset
    ));
    assert!(docs.next().is_none());
}

#[test]
fn recovery_discards_the_abandoned_documents_budget_depth() {
    let yaml = concat!(
        "items:\n",
        "  - nested: first\n",
        "    invalid: \"\\q\"\n",
        "---\n",
        "items:\n",
        "  - nested: second\n",
    );
    let options = serde_saphyr::options! {
        budget: serde_saphyr::budget! { max_depth: 3 },
    };
    let mut reader = yaml.as_bytes();
    let mut docs = serde_saphyr::read_with_options::<_, serde_json::Value>(&mut reader, options);

    let syntax_error = docs.next().unwrap().unwrap_err();
    assert_eq!(syntax_error.location().unwrap().line(), 3);
    assert_eq!(
        docs.next().unwrap().unwrap(),
        serde_json::json!({ "items": [{ "nested": "second" }] })
    );
    assert!(docs.next().is_none());
}
