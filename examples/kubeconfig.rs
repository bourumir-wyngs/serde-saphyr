// Read current-context from the first YAML document of one kubeconfig file.
// Run with `cargo run --example kubeconfig`.

use serde::Deserialize;
use serde_saphyr::budget::EnforcingPolicy;
use serde_saphyr::{Error, iter_from_str_with_options, options};

// A shell prompt only needs the context name.
#[derive(Deserialize)]
struct KubeConfig {
    #[serde(rename = "current-context")]
    current_context: Option<String>,
}

fn current_context(yaml: &str) -> Result<Option<String>, Error> {
    let opts = options! {
        // By default, next() skips empty and null documents. If the first
        // document is empty, that could select a later document's context.
        skip_null_documents: false,

        // AllContent can defer the alias-to-anchor ratio check until the
        // iterator is exhausted. We call next() only once, so use PerDocument
        // to check the ratio before the first value is returned.
        budget_scope: EnforcingPolicy::PerDocument,
    };

    let mut docs = iter_from_str_with_options::<Option<KubeConfig>>(yaml, opts);
    // An empty stream and a null first document both mean no config.
    // Propagate a parse error instead of falling back to another context.
    let first = docs.next().transpose()?.flatten();
    Ok(first.and_then(|config| config.current_context))
}

const KUBECONFIG: &str = "\
apiVersion: v1
kind: Config
current-context: production
contexts:
  - name: production
    context: {cluster: primary, user: operator}
---
apiVersion: v1
kind: Config
current-context: staging
";

fn main() -> Result<(), Error> {
    if let Some(name) = current_context(KUBECONFIG)? {
        println!("{name}");
    }
    Ok(())
}

#[test]
fn only_the_first_document_selects_the_context() -> Result<(), Error> {
    assert_eq!(current_context(KUBECONFIG)?.as_deref(), Some("production"));
    let empty = "---\n---\ncurrent-context: staging\n";
    let null = "null\n---\ncurrent-context: staging\n";
    assert_eq!(current_context(empty)?, None);
    assert_eq!(current_context(null)?, None);
    Ok(())
}

#[test]
fn invalid_first_document_is_reported() {
    let yaml = "current-context: [invalid]\n---\ncurrent-context: staging\n";
    assert!(current_context(yaml).is_err());
}
