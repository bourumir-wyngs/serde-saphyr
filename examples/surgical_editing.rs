// Change one revision in a simplified pre-commit config. Run with
// cargo run --example surgical_editing

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_saphyr::{DoubleQuoted, SingleQuoted, Spanned, from_str, to_string};

// Only deserialize the fields needed to locate the edit.
#[derive(Deserialize)]
struct Config {
    repos: Vec<Repo>,
}

#[derive(Deserialize)]
struct Repo {
    rev: Option<Spanned<String>>,
}

fn revision(yaml: &str, index: usize) -> Result<Spanned<String>> {
    let config: Config = from_str(yaml)?;
    config
        .repos
        .into_iter()
        .nth(index)
        .and_then(|repo| repo.rev)
        .context("no revision at this repository index")
}

/// Return a copy of `yaml` with the revision at zero-based `index` set to `next`.
/// Updating an anchor definition deliberately updates all its aliases.
fn update_revision(yaml: &str, index: usize, next: &str) -> Result<String> {
    let rev = revision(yaml, index)?;
    ensure!(
        rev.referenced == rev.defined,
        "edit the definition directly"
    );

    // String slices use UTF-8 bytes. The span includes quotes but leaves
    // the anchor, surrounding whitespace and trailing comment untouched.
    let span = rev.defined.span();
    let start = usize::try_from(span.byte_offset().context("missing byte offset")?)?;
    let len = usize::try_from(span.byte_len().context("missing byte length")?)?;
    let end = start.checked_add(len).context("invalid span")?;
    let token = yaml.get(start..end).context("invalid scalar range")?;
    ensure!(
        !token.is_empty() && !token.starts_with(['|', '>']) && !token.contains(['\r', '\n']),
        "expected an inline revision"
    );

    if rev.value == next {
        return Ok(yaml.to_owned());
    }

    // Let the serializer escape the new text. A plain revision may need
    // quotes, for example 1.10 or a comma inside a flow mapping.
    let rendered = if token.starts_with('\'') {
        to_string(&SingleQuoted(next))?
    } else if token.starts_with('"') || next.contains([',', '[', ']', '{', '}']) {
        to_string(&DoubleQuoted(next))?
    } else {
        let options = serde_saphyr::ser_options! { prefer_block_scalars: false };
        serde_saphyr::to_string_with_options(&next, options)?
    };

    // Discard the serializer's document newline. Keep the file's own ending.
    let mut edited = yaml.to_owned();
    edited.replace_range(start..end, rendered.trim_end_matches('\n'));
    let updated = revision(&edited, index)?;
    ensure!(updated.value == next, "edit did not round-trip");
    Ok(edited)
}

fn main() -> Result<()> {
    let yaml = "# Zürich
repos:
  - repo: tools
    rev: &pin 'v1.0'  # shared release
    hooks: [{id: lint}]
  - repo: checks
    rev: *pin
";
    let edited = update_revision(yaml, 0, "v2.0")?;
    assert_eq!(revision(&edited, 1)?.value, "v2.0");
    print!("{edited}");
    Ok(())
}
