# Changelog

## Unreleased

### Binary scalars

- Added `Binary<T>` to emit and require a `!!binary` scalar, including at
  the document root. Write from `AsRef<[u8]>` and read into
  `TryFrom<Vec<u8>>` targets. The wrapper rejects untagged input and
  respects `TagPolicy::RejectBinary`.
- Set `preserve_binary_in_enums_and_flatten: true` to use `Binary<T>` in
  flattened fields and buffered enum payloads. Serde then receives decoded
  bytes for buffered `!!binary` values and binary identifier keys. Text-only
  targets such as a flattened `serde_json::Value` can reject these bytes.
  The option defaults to `false` and is omitted from serialized `Options`.
  Existing string handling, UTF-8 validation and `serde_yaml!()` defaults
  are unchanged.

### Integer formatting

- Added `Octal<T>` and `Hex<T>` to format integers on output while keeping
  the usual input rules. Both write negative values in decimal. `Octal<T>`
  writes Unix permissions as `0o700` instead of `448` (see
  [Pueue #642](https://github.com/Nukesor/pueue/issues/642)).

### Deserialization

- Reduced Serde monomorphization by sharing deserialization code across
  target types. In the [16-struct example from PR #369](https://github.com/bourumir-wyngs/serde-saphyr/pull/369),
  the stripped release binary on x86_64 Linux shrank from 1,840,176 to
  1,524,248 bytes, saving **315,928 bytes (17.17%)**. Savings depend on
  the types used and the build profile.
- With `include` disabled, applications using only strings and slices or only
  readers can now omit the unused Granit scanner. Error snippets use a small
  Unicode-aware renderer and BOM-marked readers decode UTF-8 and UTF-16
  with reusable buffers. Together with smaller mapping-key and alias error
  paths, these changes reduced the stripped 16-struct example above by
  **241,328 bytes (17.10%)** for `from_str` and **573,896 bytes (32.50%)** for
  `from_reader` compared with `77765ab` on x86_64 Linux using Rust 1.100.1.
  See [Reducing binary size](README.md#reducing-binary-size) for application settings.
- Fixed a missing U+FFFD for incomplete BOM-marked input when a read was
  interrupted immediately before EOF.
- Fixed `Spanned<T>` rejecting numeric, borrowed or compound map keys, options
  and newtypes in flattened fields and untagged or internally tagged enums.
  A flattened `Spanned<Struct>` no longer duplicates fields in later maps.
- `Spanned<T>` now counts ordinary newtypes and collections toward `max_depth`
  during YAML replay. For Serde buffers and other formats such as JSON, it
  limits consecutive option and newtype requests to 128 per value.
- Buffered maps containing the private span marker now deserialize as user
  data. `serde_ignored` no longer reports the synthetic marker. Custom
  `__yaml_spanned` visitors now receive the map directly via `visit_map`.
- Raised the minimum `serde_core` version to 1.0.225.
- Avoid allocating a temporary string for the internal marker each time
  `Spanned<T>` reads a YAML node. This optimization was inspired by
  [Meow's YAML tree](https://github.com/meow-rs/meow-rs/pull/827).
- Deprecated `serde_saphyr::figment::Yaml` for Figment 0.10.
  [Figment 0.11](https://github.com/SergioBenitez/Figment/blob/v0.11.0/CHANGELOG.md)
  uses serde-saphyr directly. Enable Figment's `yaml` feature and use
  `figment::providers::YamlExtended` to retain `<<` merges and duplicate-key
  errors. The 0.10 adapter remains available in 3.x. Figment2 is unaffected.
- Added `serde_yaml!()` for migration from `serde_yaml` 0.9. It accepts the
  same field overrides as `options!` and keeps the default resource limits.
  Existing `options!` and `Options::default()` behavior is unchanged.
- Added `Options::tag_policy` to reject every explicit YAML tag (`TagPolicy::Reject`),
  only `!!binary` (`RejectBinary`), unsupported tags (`RejectUnsupported`), or
  both (`RejectUnsupportedAndBinary`). This covers the configuration use case in
  [NemoClaw #12472](https://github.com/NVIDIA/NemoClaw/issues/12472#issuecomment-5888416784).
  `Error::TagNotAllowed` reports the tag and its location before binary
  decoding or include resolution. The default behavior is unchanged. The
  legacy flag `reject_unsupported_tags` is deprecated in the documentation
  and remains supported. Conflicting settings return `Error::InvalidOptions`.
- Preserve UTF-8 byte offsets on scanner errors from strings and byte slices.
  This lets diagnostics highlight the offending character, including in cases
  like [Bevy #27069](https://github.com/bevyengine/bevy/pull/27069), where
  an unquoted backtick in a title left CI reporting only the file name.

### YAML serialization

- Added `quote_scalar` to quote and escape a single string value in hand-formatted
  YAML, as in [Bear’s configuration renderer](https://github.com/rizsotto/Bear/blob/22e4e50f117f1777719bff7531dceb0cd7d2b355/crates/bear/src/config/render.rs#L171-L187).
- Fixed `indent_step: 1` indenting the next value written with the same `Serializer`
  after a list containing a map.

### Command-line tool

- Release builds use link-time optimization, one codegen unit and stripped
  symbols. The CLI keeps panic unwinding. Applications using the library
  continue to control their own build profiles.

## 3.2.0

### Deserialization

- Set `Options::coerce_quoted_scalars` to `true` to accept untagged quoted and
  block scalars in directly typed integer, float, and boolean fields. This lets
  applications migrating from 2.x read generated settings such as `port: "8080"`
  and `enabled: "true"`. The option defaults to `false`. It respects explicit
  tags and existing numeric and boolean policies. Untyped values and strings
  already buffered by another deserializer such as Figment retain their types.
- The default `Reject` policy now accepts non-finite floats in ignored fields.
  `RejectAlways` and `Strict` continue to reject them.
- `Commented<T>` preserves empty `#` lines in captured comments. On sequence
  items, it keeps comments on the dash and before the value in source order.

### Document streams and includes

- Added `iter_from_str` and `iter_from_str_with_options` to read one YAML
  document at a time while borrowing from the input string.
- Multi-document APIs skip empty and null documents by default. Set
  `Options::skip_null_documents` to `false` to preserve their positions and
  deserialize them into the requested type, for example as `None` for `Option<T>`.
- Made `Options::validate()` public so callers can check settings before
  constructing a document iterator.
- Document iterators can resume after an alias error or an indentation error
  on a mapping key. An alias that fails before replay starts no longer causes
  a later `<<` value to be treated as a merge key.
- Empty and comment-only inputs produce one null for both text and reader
  sources. An `!include` containing only comments now preserves the document,
  sequence item, or mapping value it supplies. The reader byte limit counts
  the original blank input.

### Resource limits

- Added `Options::budget_scope` for multi-document strings and byte slices,
  which share one budget by default. `EnforcingPolicy::PerDocument` resets
  structural limits for each document and ignores `max_documents`.
  `PerDocumentCounting` also resets structural limits but enforces
  `max_documents` across the stream, including skipped documents. Reader
  iterators default to `PerDocument` and also accept `PerDocumentCounting`.
- With `serde_derived_types`, older YAML and JSON settings that omit
  `budget_scope` default to `all_content`. Previously stored `Options` in
  positional binary formats such as bincode may need migration.
- Raised the default `Budget::max_nodes` from 250,000 to 1,000,000 for large,
  shallow datasets. Set `max_nodes: 250_000` to keep the previous cap. The
  default event limit is 1,000,000.
- `Budget::max_buffered_comment_events` now uses the `granit-parser` default,
  raising the limit from 32 to 1,024.
- Node and event budget errors now report the observed count and configured
  limit. Developer messages also identify the corresponding `Budget` field.

### Path maps and diagnostics

- Added `Deserializer::with_path_map` and `deserialize_with_path_map` to
  record YAML source locations during deserialization. Enable the `path_map`
  feature directly or through `garde` or `validator`.
- Use `PathMap::contains_exact` to check whether a path was recorded,
  `locations_exact` to locate its value, and `key_locations_exact` to locate
  its mapping key. `locations_exact_or_ancestor` falls back to the nearest
  recorded ancestor using exact path spelling.
- Use `PathKey::from("servers")` to start a path at a mapping key. Like
  `join_key`, it accepts any `Into<String>` key. `PathKey::new()` selects
  the root.
- Path maps now record explicitly tagged scalar keys such as `!!timestamp`,
  `!!int`, and `!!binary`. They also track `Spanned<T>`, externally tagged
  enum payloads, and local tags buffered by Serde for untagged enums.
- Path maps store each parent key once per mapping, reducing memory use for
  nested collections and validation with `garde` or `validator`.
- Validation diagnostics now locate root values, including scalars and
  sequences. Garde errors inside enum variants point to the failing field
  or sequence item in both tag and mapping forms.
- String and reader snippets count LF, CRLF, and lone CR line breaks
  consistently, even when a CRLF pair spans reader buffers. Reader snippets
  use decoded UTF-16LE and UTF-16BE text to place the caret on the correct
  line. String iterators resume from their previous position when locating
  the next error.

### Anchors and aliases

- Directly nested `RcAnchor`, `ArcAnchor`, `RcRecursive`, and `ArcRecursive`
  wrappers share one YAML anchor and round-trip when aliases use the same
  type. Generated anchor numbers can change. A cycle with no node to anchor
  returns a serialization error.
- Anchored, tagged enums such as `&a !V 42` now deserialize when the enum and
  its payload use the same strong anchor wrapper. In `&a {V: &b 42}`, the
  separate anchor on the payload identifies the inner value.
- Self-nesting transparent types that repeatedly wrap the same YAML node in
  one of these four wrappers now return a deserialization depth error before
  the stack overflows.

### YAML serialization

- Enum struct variants now round-trip when an empty collection follows a
  block value. Explicit mapping keys align correctly at custom indentation
  widths.
- Enum variants with data now use braced mappings in flow collections, for
  example `[{New: 1}]`. Variant and field names that exceed YAML's
  1,024-character implicit key limit after quoting use explicit keys in both
  block and flow style.
- Literal and folded string wrappers emit plain or quoted strings inside flow
  collections. When a `FlowSeq` or `FlowMap` value is absent, scalar, or
  already in a flow collection, later fields now keep their own formatting.
- `SpaceAfter` preserves the contents of literal block scalars that keep
  trailing line breaks (`|+`).

## 3.1.0

### Streaming error recovery

Previously, the first YAML syntax error ended iteration. Now, calling `next()`
again makes the reader look for the next recognizable document boundary. This
applies to `read`, `read_with_options`, `read_valid`, `read_with_options_valid`,
`read_validate`, and `read_with_options_validate`.

**Stop at the first error if you need to rule out partial documents.** For
example, an unindented line containing only `---` inside an unterminated quoted
string can look like the start of a document. The reader may then return the
following fragment as an `Ok` value. Deserializing into a Rust struct with
required fields rejects fragments that lack those fields.

- Readers can now recover from rejected tags and unresolved `!include`
  directives at the document root as well as inside collections. Any budget
  breach still ends iteration, including a per-document limit.
- If a root `!include` contains multiple documents, readers now report the
  error before validating or yielding the first included value. Iteration can
  resume at the next outer document.

### Error reporting

- Added `Error::original_error()` to inspect the underlying error through nested
  snippet and alias wrappers while keeping the full diagnostic available.
- `Error::budget_breach()` exposes the typed budget failure even when an alias
  or source snippet wraps the error.
- `Error::from_source` preserves a deserializer adapter's typed error in
  `Error::DeserializationCallback`. Callers can retrieve it with
  `std::error::Error::source` and downcast it to its original type. The updated
  [serde_path_to_error example](examples/serde_path_to_error.rs) uses
  `with_locations` to show the YAML snippet alongside the Serde field path.
- Ordinary `miette` reports now show the error message once and underline the
  same YAML span.

### Deserialization options

- Added `NonFiniteFloatPolicy::RejectAlways` to reject non-finite floats
  (`.inf`, `-.inf`, `.nan`, and their accepted spellings) on direct `f32`/`f64`
  targets as well as in `deserialize_any`.
- Added `NonFiniteFloatPolicy::Strict` and `Error::FloatUnderflow` to reject
  everything `RejectAlways` rejects plus non-zero numeric literals that
  underflow to `0.0`/`-0.0` for the target float type (such as `1e-400` for
  `f64` or `1e-50` for `f32`), while keeping subnormal results and literal
  zeros accepted.
- `Options::emit_comments` is available in every deserialization build. Set it
  to `false` to disable comment capture even if another dependency enables
  `comments`. Omitting it keeps the feature-dependent default, including in
  saved options. Without `comments`, `options! { emit_comments: true }` fails
  to compile. A runtime value of `true` returns `Error::InvalidOptions` before
  reading input. This includes an explicit `true` in a saved options mapping,
  which builds without `comments` previously ignored.
- Enabling angle conversions requires the `robotics` feature, even for untagged
  input. Without it, `options!` rejects a literal `angle_conversions: true` at
  compile time. A runtime value of `true` returns `Error::InvalidOptions`
  before parsing.

### YAML tags and block scalars

- Scalars tagged `!!timestamp` can now deserialize into a `String`.
- With `angle_conversions` disabled, the reader treats `!time`, `!degrees`,
  and `!radians` as unknown application tags, even in builds with `robotics`.
  A default untyped read of `!degrees 90` yields the integer `90`. Strict tag
  checking still rejects these tags when conversions are disabled.
  [Issue #304](https://github.com/bourumir-wyngs/serde-saphyr/issues/304)
- When the first non-empty line of a block scalar starts with a tab, the
  writer emits an explicit indentation indicator such as `|2-`. This lets
  libyaml read the tab as content.

### Reader performance

- Reader-based deserialization now decodes complete UTF-8 characters directly
  from the input buffer. Large reads copy only the bytes retained for error
  snippets.

## 3.0.0

Native diagnostic titles and unnamed root sources now use the formatter's
`Localizer` for the severity labels (`error`, `note`) and the default source
names (`<input>` for strings and slices, `input` for readers).

### Null handling with `null_as_string`

With `null_as_string: true`, each untagged plain key spelled `null`, `Null`,
`NULL`, or `~` compares equal to its quoted text, and an omitted key matches
`''`. The default duplicate key policy rejects each such pair regardless of the
Rust key type. An omitted key and a written `~` now pass the duplicate check
together. Both become `None` in a `BTreeMap<Option<String>, _>`, where the
second value replaces the first. Struct fields also match by spelling, so
`Null` matches a field named `Null`. The option remains disabled by default.

The same option accepts an empty plain scalar (`items:` or a document containing
only `---`) as an empty sequence or mapping for collection targets. Tuples check
the sequence length, and structs apply Serde's missing-field rules. Written null
spellings such as `~` and `null` remain errors for these targets.

### Alias diagnostics

Deserialization and validation errors now mark the alias use and anchor
definition with labeled carets (`^`) in one excerpt when both are visible. A
definition outside the displayed rows or columns, or in another source, gets a
separate excerpt. When an alias refers to a definition in another file and that
file was streamed, the native renderer shows its filename, line, and column
even when the source text is unavailable.
Definition markers also align correctly after wide characters and combining marks.

Here `port` expects a `u16`, but `*n` supplies the string `eighty`. The key
`界` occupies two terminal columns. In rc.2 the definition caret lands one
column before `eighty`.

**Before (rc.2)**

```text
error: line 2 column 7: invalid u16
 --> <input>:2:7
  |
1 | 界: &n eighty
2 | port: *n
  |       ^ the value is used here
  | This value comes indirectly from the anchor at line 1 column 7:
  |
1 | 界: &n eighty
  |       ^ defined here
2 | port: *n
  |
```

**After (3.0.0)**

```text
error: line 2 column 7: invalid u16
 --> <input>:2:7
  |
1 | 界: &n eighty
  |        ^ defined here
2 | port: *n
  |       ^ the value is used here
```

### Include diagnostics

Each `!include` now labels the included filename directly with
`^ included from here`. In this example, `app.yaml` loads `service.yaml`,
which reads an invalid port from `port.yaml`. The diagnostic starts with
the invalid value and follows the include sites back to `app.yaml`. When several
included files fail validation, each issue shows its own include chain.

**Before (rc.2)**

```text
error: line 1 column 1: invalid u16
 --> port.yaml:1:1
  |
1 | eighty
  | ^ invalid u16
included from here:
note: line 1 column 16:
 --> service.yaml:1:16
  |
1 | port: !include port.yaml
  |                ^
included from here:
note: line 1 column 19:
 --> app.yaml:1:19
  |
1 | service: !include service.yaml
  |                   ^
```

**After (3.0.0)**

```text
error: line 1 column 1: invalid u16
 --> port.yaml:1:1
  |
1 | eighty
  | ^ invalid u16

 --> service.yaml:1:16
  |
1 | port: !include port.yaml
  |                ^ included from here

 --> app.yaml:1:19
  |
1 | service: !include service.yaml
  |                   ^ included from here
```

### Fixed

- Inferred mapping keys such as `yes`, `n`, and `off` stay strings by default. Typed boolean keys
  still accept these YAML 1.1 spellings.
- A bare enum name is valid only for a unit variant. A variant that needs data now reports an
  error without consuming the next sequence item or document.
- After a validation error, the document iterator continues with the next YAML document, including
  when reading a `Commented<T>` root.
- By default, null keys such as `null`, `~`, and an omitted key compare equal during duplicate
  detection and merges. With `null_as_string: true`, untagged keys still compare by spelling.
- `Tagged<E>` now preserves the literal `!` when writing an escaped local tag such as `!%21int 7`.

## 3.0.0-rc.2

### Breaking YAML changes

- Quoted and block scalars without an explicit type tag, and scalars tagged with
  standalone `!`, are strings. Integer, float, and boolean fields now reject
  them. For a numeric field, change `depth: "16"` to `depth: 16` or
  `depth: !!int "16"` (#284).
- Unit structs now require YAML null. A mapping, even `{}`, produces
  `UnexpectedValueForUnit` (#294).
- An explicit `!!null` requires an empty scalar, `~`, `null`, `Null`, or `NULL`.
  Quoted spellings such as `!!null "Null"` work, and property interpolation is
  applied before checking the spelling. For `!!null foo`, unit and untyped
  targets report an error, `Option<T>` passes the scalar to `T`, and
  multi-document readers retain the document (#295, #297).

### Added

- Enable `Options::local_tags_as_maps` to preserve local tags in
  `deserialize_any`. For example, a generic value reads `!Add 5` as
  `{"Add": 5}`. Tag names follow the usual map-key rules, and comments stay with
  their tagged payload or sibling. The option defaults to `false` (#289).
- Enable `Options::block_scalar_indent_at_least_one` to require at least one
  column of indentation for auto-detected block scalar content, matching
  libyaml. A column-zero line after a top-level `|` or `>` then ends the scalar.
  The option defaults to `false` and applies to included YAML as well. It uses
  the indentation support in `granit-parser` `3.0.0-rc2`.

### Fixed

- Untyped deserialization preserves both implicitly resolved integers and explicit
  `!!int` values exactly through `i128` and `u128`, including accepted radix-prefixed,
  underscored, and legacy-octal spellings. Visitors without 128-bit support report
  an error for values beyond their range. Beyond the 128-bit range, explicit
  `!!int` reports an error. During implicit inference, plain decimals retain their
  float fallback and the other integer spellings remain strings (#286).
- Each newtype struct now counts toward `max_depth`, so self-nesting types
  report a depth-budget error before exhausting the stack. Depth breaches
  during newtype, alias, or merge deserialization appear in the budget report
  and stop the reader at the offending document (#282).
- Missing-field errors point to the first key in a block mapping or the opening
  `{` in a flow mapping. This also works for buffered enums at the document
  root and when a Serde visitor starts another YAML parse (#296, #299).
- Cropped error snippets report the column in the original source, including
  when multibyte characters precede the error (#285).
- Unknown-field and unknown-variant errors use Serde’s wording for the expected
  names, including when the list is empty (#291, #293).

### Performance improvements

- Reuse the scalar interpolation result when deserializing untyped or ignored
  values, characters, and scalar unit enum variants. Documents that previously
  exceeded `max_total_property_interpolation_work` because these paths charged
  twice for the same interpolation can now pass at the same limit.

## 3.0.0-rc.1

### Breaking YAML changes

This prerelease changes tag interpretation, optional tagged values, mapping-key
identity, document filtering, and tagged unit output. These are behavioral
incompatibilities even when existing Rust code compiles. The corrected semantics
are the defaults; no legacy alias mode is provided. See
[YAML changes in 3.0.0](README.md#yaml-changes-in-300) for all migration details.

- Emit matching local tags on unit enum variants without a redundant `null`
  payload, including through optional and tagged wrappers. Existing explicit
  null payloads remain readable; actual variant fields retain their payload
  representation. Share node-property emission to preserve anchors and spacing.
- Distinguish local application tags from standard YAML types. Without a `%TAG`
  remapping, `!str`, `!int`, `!bool`, `!float`, `!null`, `!seq`, `!map`, `!timestamp`,
  and `!binary` no longer force their similarly named standard types. Use `!!str`,
  `!!int`, and the other standard tags for type annotations. Strict unsupported-tag
  rejection now treats those local names like other application tags.
- Keep bare `!` as the separate non-specific tag: scalars resolve as strings and
  collections keep their ordinary kinds. Remove the false bare `!!` alias and
  redundant local-type shape and integer-key workarounds.
- Resolve matching local YAML tags as enum variant selectors before interpreting
  their payloads (#231). Names such as `!timestamp`, `!str`, `!null`, `!seq`, and
  `!map` work with unit, scalar, sequence, and mapping variants, including through
  `Tagged<T>` serialization. Resolved global tags retain their YAML type semantics.
  Duplicate-key handling preserves resolved local tag identities throughout keys,
  so local selectors no longer collide with global type annotations or untagged
  values. This also distinguishes ordinary `!str foo` from `!!str foo`, and keeps
  local `!int` payload spellings distinct; global `!!int` keys still compare numerically.
  Optional targets preserve the tagged value before interpreting its payload:
  `!timestamp` can select a present unit variant, and `!maybe null` can select a
  present variant with an absent optional payload. Invalid payloads and unknown
  selectors report the same errors as direct enum targets instead of returning `None`.
- Multi-document APIs now retain former local aliases such as `!null` as
  application tags. Untagged and standard-tagged null documents are skipped.
  Optional targets treat application-tagged values as present, including
  values with null-like enum payloads.
- An application-tagged `None`, such as `Tagged(None::<String>, Some("!foo".into()))`,
  still emits `!foo null`, but no longer reads back as absence. Its tag denotes a
  present value and its payload must be valid for the inner type. Use untagged or
  standard-tagged null for `None`; use an optional enum payload for a present value
  whose payload is absent.
- `Options::reject_tagged_field_names` now defaults to `true`, rejecting misplaced
  tags on struct field names. Set it to `false` to retain the previous behavior.
- Rename `Options::underscored_numbers_as_strings` to `Options::allow_numeric_underscores`
  and invert its meaning; the new field defaults to `true`. Replace the old setting
  `underscored_numbers_as_strings: true` with `allow_numeric_underscores: false` to
  disallow underscores in all numeric parsing, including typed integer and float
  keys and values, as well as explicit `!!int`/`!!float` tags. Plain underscored
  scalars remain strings during inference;
  `1_000` and `1000` now stay distinct during duplicate-key checks and merge
  expansion, including inside composite keys
  ([#278](https://github.com/bourumir-wyngs/serde-saphyr/issues/278)). Leave the option
  `true` (the default) to accept numeric underscore separators.
  Disallowed underscores in otherwise valid numbers report
  `Error::NumericUnderscoresDisabled`, rendered as "Underscores are disabled in
  configuration" for developers and "Underscores not allowed" for users. Invalid
  syntax and target-range failures keep their original parser errors.
- Apply numeric spelling policies through shared helpers for typed values,
  explicit numeric tags, implicit inference, and composite-key comparison.
  `leading_zero_numbers_as_strings: true` now rejects redundant leading-zero
  integer spellings in integer and float targets, even with explicit numeric
  tags or legacy octal enabled. Duplicate checks and merge expansion keep those
  spellings distinct from integer keys. Float targets now use the shared integer
  interpretation before float parsing, so legacy `010` means `8.0` and `0x10`
  means `16.0`; integer syntax restrictions apply equally to these conversions.
  Invalid legacy octal spellings and those outside the shared `i128`/`u128`
  parsing range no longer fall back to decimal floats: numeric targets reject
  them and implicit inference retains their text.
  `no_schema` string checks honor configured legacy syntax and the full unsigned
  128-bit range. Tag-specific signed NaN handling is preserved.

### Fixed

- Retain the scalar text in `QuotingRequired` diagnostics for overflowing floats,
  legacy integer separators, and robotics expressions under the active options.
- Preserve radix-prefixed, underscored, and legacy-octal integers outside the
  `i64`/`u64` visitor range as strings during implicit inference, including untagged
  enums and flattened fields. Plain decimal integers retain their float fallback.
- Reject finite robotics results that overflow when converted to `f32`, while
  preserving explicitly non-finite values and expression results.
- Keep scalar parsing temporaries out of recursive collection dispatch so deeply
  nested mappings report the configured depth-budget error without overflowing
  the Windows test-thread stack.

### Added

- Added `Options::lowercase_radix_prefixes_only` (default: `false`) to require
  lowercase integer radix prefixes (`0x`, `0o`, `0b`) in the shared integer parser
  ([#266](https://github.com/bourumir-wyngs/serde-saphyr/issues/266),
  [#280](https://github.com/bourumir-wyngs/serde-saphyr/pull/280)). When enabled,
  uppercase-prefixed plain scalars remain strings during inference, while typed
  integer and float keys/values and explicit `!!int`/`!!float` tags reject them.
  Duplicate-key checks, merge expansion, and composite-key comparison use the
  same restriction.
  Uppercase hexadecimal digits remain accepted with a lowercase prefix (`0xFF`).
  Otherwise valid integers report `Error::UppercaseRadixPrefixDisabled`; malformed
  syntax and target-range failures retain their original errors. This replaces the
  inference-only uppercase-prefix rule from 2.2.0; the default now accepts uppercase
  prefixes consistently in both inference and typed parsing.

## 2.2.0

### Added

- Added opt-in `Options::null_as_string` (default: `false`) to preserve plain
  `null`, `Null`, `NULL`, `~`, and empty scalars as text for string targets in both
  mapping keys and values, including `String`, `&str`, and `Cow<str>`
  ([#267](https://github.com/bourumir-wyngs/serde-saphyr/issues/267)). Explicit `!!null`
  tags remain rejected for strings; `Option<T>`, untyped null inference, mapping-key
  comparison, and `no_schema` quoting requirements keep their existing behavior.
- Added `Options::bom_inside_document_as_content` (default `false`) to preserve a
  BOM at the start of a token inside a document as plain scalar content, including
  in included YAML. A BOM in a document prefix is still skipped.

### Fixed
- Preserve uppercase radix prefixes (`0X`, `0O`, `0B`, including signed forms) as
  strings during implicit type inference, including untagged enums and flattened
  fields (#266). Direct typed integer parsing, explicit `!!int` tags, and mapping-key
  comparison retain their existing behavior.
- Infer plain signed not-a-number spellings (`+.nan`, `-.NaN`, `-.NAN`) as strings
  during implicit type inference, since the YAML 1.2 Core schema allows a sign on
  `.inf` only (#271; [#272](https://github.com/bourumir-wyngs/serde-saphyr/pull/272),
  [#273](https://github.com/bourumir-wyngs/serde-saphyr/pull/273)). This applies under
  every `NonFiniteFloatPolicy`, including untagged enums and flattened fields.
  Also accept these spellings without quotes when `no_schema: true` for string
  values and mapping keys, including `String`, `&str`, and `Cow<str>`. Direct
  untagged float targets continue to accept them as NaN. Explicit `!!float` scalars
  now preserve the supplied NaN sign when deserialized as floats.

### Changed

- Updated to granit-parser 2.2.0. Under-indented quoted scalar continuations in block
  context and tabs before quoted continuations are now accepted by default;
  `strict_indentation: true` continues to reject them.

## 2.1.1

### Fixed
- Fixed 2.1.0 regression empty documents producing errors (#265). Empty document is a valid YAML document.

### Performance improvements
- Significantly reduced allocations when deserializing (#262)

## 2.1.0

### Added

- Added `PropertySyntax::DockerComposeWithNulls`: Compose interpolation where a value that is
  solely a reference to an unset property, or whose expansion is `null`/`~`, becomes YAML null.
  Explicitly empty properties and empty defaults stay empty strings, and `DockerCompose` itself
  is unchanged.
- Added opt-in `Options::reject_tagged_field_names` to catch misplaced tags on
  struct field names, with `Error::TaggedStructFieldName` diagnostics. Struct field names can
  only be strings, `!!str` is still accepted. As other tags can only be ignored, tag on a structure
  field name is almost for sure placed wrongly. This setting will be default in next major release.
- Added `Options::leading_zero_numbers_as_strings` and
  `Options::underscored_numbers_as_strings` to preserve numeric spellings such as
  `0755` and `1_000` as strings in untyped values, including untagged enums and
  flattened fields ([#225](https://github.com/bourumir-wyngs/serde-saphyr/issues/225)).
  Both default to `false`; direct typed parsing, explicit numeric tags, and
  mapping-key comparison keep their existing behavior.
- Added `Error::render_to` to append diagnostics to any `std::fmt::Write` using
  `RenderOptions`, without collecting the complete output in an intermediate string
  ([#221](https://github.com/bourumir-wyngs/serde-saphyr/issues/221)).
- Added `DuplicateKeyPolicy::PassThrough` to delegate repeated explicit mapping entries
  to Serde visitors, matching `serde_yaml`'s handling for structs, standard maps, and custom
  multimap visitors ([#226](https://github.com/bourumir-wyngs/serde-saphyr/issues/226)).
  The default remains `Error`; merge expansion retains its precedence rules. See the README
  migration note for the scope of this option.

### Deprecated

- Deprecated `SerializerOptions::empty_as_braces`. Setting it to `false` emits YAML null
  for empty block collections without tags or anchors. These values do not round-trip into
  collection types. Omit the setting to keep the default `true` and emit `[]` or `{}`.
  Existing serialization behavior remains supported for compatibility.

### Fixed

- Preserve application-tagged null-like documents in multi-document APIs, including
  the `garde` and `validator` integrations. A document such as `!Maybe null` now reaches
  enum dispatch instead of being skipped. This also affects default options: an
  `Option<String>` target receives a `None` item for `!Foo null`, while a `String` target
  reports `NullIntoString`. Untagged null documents and explicit `!!null` are still skipped.
- Resolve tagged enum payloads according to their target type under `no_schema`:
  `!Number 42` can deserialize into a numeric payload, while a string payload still
  requires quoting, as in `!Text "42"`. This applies independently of property interpolation.
- Keep validated and ordinary multi-document APIs consistent for interpolated nulls
  and interpolation work budgets. Reader iterators stop after an interpolation-budget
  breach, including breaches reported through an alias.
- Emit empty lines in literal and folded block scalars without indentation,
  avoiding trailing whitespace while preserving whitespace in the string content
  ([#249](https://github.com/bourumir-wyngs/serde-saphyr/issues/249)).
- Expose the original `std::io::Error` from deserialization failures through
  `std::error::Error::source()`. The outer message is `IO error`, so error chains
  include the underlying cause only once. Standalone Miette, Figment, and Figment2
  diagnostics retain the cause in their messages. Custom Miette formatters retain
  control over the complete message through `MessageFormatter::format_standalone_message`.
- Avoid duplicate messages from `Error::WithSnippet` when following
  `std::error::Error::source()` by forwarding the wrapped error's source.
  Use `without_snippet()` to inspect the wrapped error. Alias errors retain their
  complete source chain, including snippet wrappers, for compatibility.
- Validate recognized scalar tags consistently for numeric, boolean, character,
  and enum targets, including externally tagged enum mapping keys (#235).
  Incompatible tags and tagged null-like payloads no longer bypass validation.
- Apply enabled robotics conversions to untyped reads, skipped fields, and
  flattened values. The local `!time` duration tag is distinct from standard YAML
  `!!timestamp`; robotics tags require the feature and `angle_conversions: true`.
- Reject YAML null when deserializing sequences, mappings, and mapping-based structs instead
  of silently constructing empty values ([#233](https://github.com/bourumir-wyngs/serde-saphyr/issues/233)).
  Blank values and the plain spellings `~`, `null`, `Null`, and `NULL` are handled consistently.
  Write `[]` for an empty sequence or `{}` for an empty mapping. `Option<T>` null handling
  and defaults for absent fields are unchanged; see the README migration notes.
- Tags selecting unit enum variants now reject non-null payloads instead of silently
  discarding them (#236). Use a bare variant name, a tag with empty content, or a
  tag followed by `~` or `null`; quoted strings and collections are rejected.
- Recognize only the standard plain null spellings: empty, `~`, `null`, `Null`, and `NULL`.
  Other capitalization such as `NulL` remains a string instead of being rejected, converted
  to an empty value, or skipped as a document ([#234](https://github.com/bourumir-wyngs/serde-saphyr/issues/234)).
- `strict_booleans: true` now recognizes only the six YAML 1.2 Core boolean spellings.
  Other capitalization such as `tRuE` remains a string during inference, is accepted
  as unquoted text with `no_schema`, and is rejected for boolean targets.
- Recognize only the YAML 1.2 Core spellings of `.inf` and `.nan` during inference (#254).

## 2.0.0

### YAML changes
- Composite mapping keys are not compared regardless of entry order (thanks @yuxi-liu-wired)  .
- Commented<T> now writes its output replacing characters not allowed in comments (non printable) by spaces.

### Added

- Added public `path_map::PathKind`, `PathKey::segments()`, and `PathMap::locations_for()`
  for inspecting validation paths and resolving their YAML use/definition locations,
  including best-effort spelling matches and recorded ancestor/root fallback.
- Added `RenderOptions::line_offset` and `RenderOptions::source_name` for displaying
  embedded YAML diagnostics at their containing document's line numbers and naming
  the root source in snippet headers, including the new
  `miette::to_miette_report_with_options` entry point. Included files retain their own
  names and coordinates, and stored error locations and spans are unchanged.
- Added `PropertySyntax::DockerCompose` for Compose-compatible property interpolation.
- Added the default-enabled `comments` feature, forwarding to granit-parser's matching
  feature. Builds with `default-features = false` must enable it to use `Commented<T>`,
  `CommentPosition`, comment options, or comment budget fields and reports. Without it,
  YAML comments are still accepted and validated, but their text is not retained.
- Added `Options::non_finite_float_policy` with `NonFiniteFloatPolicy::{PassThrough, Reject, AsString}`
  to configure non-finite floats delivered through `deserialize_any`. Explicit policies override
  the legacy boolean; leaving the field unconfigured preserves its behavior.
- Added the `borrowed_context` example showing recursive `Serialize` adapters that borrow
  an existing value tree and per-call formatting context, composing with `Tagged<T>` and
  style wrappers without building a second container tree or using thread-local state.
- Added `SerializerOptions::no_lang_directive` (default `false`) to suppress the
  `%YAML 1.2` directive and its leading `---` marker independently of `yaml_12`'s quoting. 
- Added `from_str_multiple`, `from_bytes_multiple`, and their `_with_options` variants to
  deserialize multiple YAML documents into any `C: Default + Extend<T>`, including vectors,
  queues, sets, and custom accumulators. Values can borrow from the input string or UTF-8 byte
  slice. Explicit type arguments specify both the document and collection types, for example
  `from_str_multiple::<String, Vec<_>>(input)`.
- Added an `error: Box<Error>` field to `Error::AliasError`, which keeps the original error
  when an aliased value fails to deserialize. A custom `MessageFormatter` or `Localizer`
  now applies to that error, and `std::error::Error::source` returns it
  ([#199](https://github.com/bourumir-wyngs/serde-saphyr/issues/199)).

### Changed

- **Breaking:** `from_multiple`, `from_multiple_with_options`, `from_slice_multiple`, and
  `from_slice_multiple_with_options` now accept `T: Deserialize<'de>` so values can borrow from
  the input. They retain their names, single type parameter, and `Vec<T>` returns and are not
  deprecated. Ordinary calls, including `from_multiple::<Config>(input)` and generic callers
  with `T: DeserializeOwned`, continue to work. Function pointers or callbacks accepting arbitrary
  input lifetimes may need forwarding closures, such as `|input| from_multiple::<String>(input)`.
- Updated to granit-parser 2.0.0 and disabled its default features so comment support follows
  serde-saphyr's `comments` feature. Serialization-only builds remain independent of
  granit-parser, including when comment emission is enabled.
- Non-finite floats remain rejected by default in `deserialize_any`, including overflowing
  literals such as `1e999`. Opt into `PassThrough` to preserve them in float-capable visitors,
  untagged enums, and flattened float fields, or `AsString` to receive canonical strings.
  With `PassThrough`, `serde_json::Value` converts them to `Null` without an error.
  Direct `f32`/`f64` deserialization is unchanged.
- **Breaking:** `Error::AliasError` has a new mandatory `error: Box<Error>` field.
  Manual constructors must supply it, and patterns listing every field must add `error` or `..`.
  The variant name is unchanged. Rendering and `source()` use the original error; the
  deserializer still populates `msg` with an `error.to_string()` snapshot for existing handlers.

### Deprecated

- Deprecated `Options::reject_non_finite_typeless_float` in favor of `non_finite_float_policy`.
  When the new field is unconfigured, the boolean retains its original behavior: `true`
  (the default) rejects and `false` converts to strings. Use `Reject` or `AsString`, respectively,
  when migrating. Explicit policies override the boolean. Serialized options that omit both
  fields retain the 1.3.0 behavior of converting non-finite floats to strings;
  `Options::default()` continues to reject them.
- Deprecated the `msg` field of `Error::AliasError` in favor of its structured `error` field.
  Existing `Error::AliasError { msg, .. }` patterns still work with a deprecation warning.

### Fixed

- Recognize only the standard plain null spellings: empty, `~`, `null`, `Null`, and `NULL`.
  Other capitalization such as `NulL` remains a string instead of being rejected, converted
  to an empty value, or skipped as a document ([#234](https://github.com/bourumir-wyngs/serde-saphyr/issues/234)).
- Buffered `LastWins` values and inline merges no longer produce alias errors when no
  alias was used. Replay preserves per-node origins, including genuine nested aliases,
  ordinary value locations, and merge use-sites for `Spanned<T>`.
- `strict_booleans: true` now recognizes only the six YAML 1.2 Core boolean spellings.
  Other capitalization such as `tRuE` remains a string during inference, is accepted
  as unquoted text with `no_schema`, and is rejected for boolean targets.
- Plain alias diagnostics explicitly label the use location with `(used at line X, column Y)`.
  The new `Localizer::alias_used_at` hook controls this suffix independently of failure and
  definition locations. Custom localizers that previously used `attach_location` to format
  or suppress alias-use coordinates should override `alias_used_at` as well.
- Miette diagnostics now localize alias labels, validation messages and summaries, and
  include context. Validation messages honor external-message overrides, and multi-document
  summaries honor custom message formatters. English defaults are unchanged.
  Custom `Localizer` implementations migrating from 1.x must also override
  `anchor_defined_here` to translate the alias anchor-definition label.
- Validation snippet headers now show the actual source name instead of `(defined)` or
  `(defined here)`, including errors in included YAML files.
- Serde invalid-length failures now return `Error::SerdeInvalidLength` with separate
  `len`, `expected`, and `location` fields, allowing custom formatters to inspect them.
  Default diagnostic wording is preserved ([#205, item 6](https://github.com/bourumir-wyngs/serde-saphyr/issues/205)).
- Root validation paths honor `Localizer::root_path_label` in plain, snippet, and
  `miette` diagnostics ([#205, item 5c](https://github.com/bourumir-wyngs/serde-saphyr/issues/205)).
- Plain validation diagnostics separate issues with real newlines while escaping control
  characters inside each issue. Built-in formatters use the new optional
  `MessageFormatter::format_validation_issue_lines` hook; existing custom whole-message
  overrides retain their behavior ([#205, item 5a](https://github.com/bourumir-wyngs/serde-saphyr/issues/205)).
- Nested containers reuse the alias error wrapper for the same use site, preserving the
  outer anchor location while exposing the original error directly through `error`, `source()`,
  and the legacy `msg` field ([#205, item 1](https://github.com/bourumir-wyngs/serde-saphyr/issues/205)).
- Alias diagnostics preserve the precise location of a failing value inside an anchored mapping,
  including fields outside the anchor's snippet window. Plain messages, snippets, and `miette`
  reports include the distinct failing location; equal locations are not repeated.
- Alias error rendering passes the original error to the active `MessageFormatter`, including
  formatters that delegate other variants to the built-in formatter. Plain messages report
  the alias definition and use locations once through the active `Localizer`; snippet and
  `miette` diagnostics use location labels without embedding plain-text location suffixes.
  Custom location formatting and suppression now apply throughout aliased values
  ([#199](https://github.com/bourumir-wyngs/serde-saphyr/issues/199)).
- `std::error::Error::source` exposes the inner error for both `Error::AliasError` and
  `Error::WithSnippet`, preserving the source chain through the default snippet wrapper.
- Made `huge_documents` and `serde_derived_types` enable `deserialize`, fixing isolated feature
  builds with `--no-default-features`, including autopkgtests of Debian team (as [observed](https://dfsg-new-queue.debian.org/reviews/rust-serde-saphyr)).

### Documentation

- Documented the `serde_yaml` migration caveat for null values in `String` fields,
  including when to use `Option<String>`, quoted strings, or `!!str`
  ([#229](https://github.com/bourumir-wyngs/serde-saphyr/issues/229)).

## 1.3.0 Maintenance and performance release

### Fixed

- Integer mapping keys now compare by their parsed numeric value for duplicate detection and merge
  resolution, including inside composite keys (`0xB` and `11` compare equal). Deserializing to strings
  preserves the original spelling; `FirstWins` and `LastWins` retain the selected key's spelling
  and associated value.
- Composite keys containing null-like strings now preserve both the key and its associated value;
  for example, `{{"null": 1}: 2}` now round-trips correctly.
- Null mapping keys now remain distinct from null-like string keys during duplicate detection
  and merge resolution, including inside composite keys.
- Null detection now respects string tags and scalar styles, preserving null-like strings such as
  `!!str null`, including when deserializing to `Option<String>`.
- Explicit numeric tags (`!!int` and `!!float`) now deserialize correctly through `deserialize_any`,
  including quoted and block scalars.
- Floating-point deserialization now rejects incompatible core tags; for example,
  `from_str::<f64>("!!str 1.5")` now returns an error.
- Serialization now escapes U+FFFE and U+FFFF as `\uFFFE` and `\uFFFF`.
- Serialization now preserves newline-only strings in literal block scalars, including
  `LitStr` and `LitString`, by using keep chomping and retaining every empty line.
- Updated the granit-parser revision to preserve document boundaries after zero-indented root
  literal and folded block scalars, including empty strings.
- Preserve string scalars across YAML 1.1 readers (PR #90, thanks @NiklasRosenstein)
- The version increased to 1.3 because it uses granit-parser 1.3, and that is because granit-parser
  added two methods to `Input` for performance improvements. As serde-saphyr re-exports it,
   the version number must be increased to 1.3 as well, even if no new features are added to 
   this crate itself.

## 1.2.0 Maintenance release

### Changed

- Folded property-interpolation depth and work limits into `Budget`; property resource-limit
  failures are now reported through `Error::Budget` and `BudgetBreach`.
- Added the opt-in `Options::reject_unsupported_tags` strict mode. It rejects explicitly tagged
  scalar, sequence, and mapping nodes when their tag is unknown to serde-saphyr; the default remains
  permissive for compatibility with custom tagged enums. YAML 1.1 `!!merge` and `!!value` are
  accepted in this mode only as the exact scalar mapping keys `<<` and `=`, respectively, while
  robotics-only `!degrees` and `!radians` require both the `robotics` crate feature and
  `angle_conversions`, and `!include` requires both the `include` crate feature and a configured
  resolver.
- Enforced the scalar, sequence, or mapping node kinds required by recognized tags even when
  `reject_unsupported_tags` is disabled.
- Hardened serializer indentation handling: `indent_step` is now limited to `1..=64`, all
  serializer entry points validate it, and indentation arithmetic returns an error instead of
  overflowing. We do not consider this breaking because values outside this range does not look sane.
- Validated custom anchor-generator names before emission. Names must be 1–256 bytes and cannot
  contain whitespace, control characters, or YAML flow punctuation; unsupported names now return
  a serialization error.

### Fixes

- Avoided unnecessary quotes around string keys and values containing an inline `#`, such as
  `a#b`, while retaining quotes for leading or whitespace-separated hashes. Borrowed from
  [commit 1119a54](https://github.com/bourumir-wyngs/serde-saphyr/commit/1119a54cc184d2151d53089f6be1b311b0f57e5a)
  under the terms of the Apache/MIT licenses. When property interpolation is configured,
  newly plain values such as `${NAME}#fragment` can interpolate; use `quote_all` to preserve
  literal values.
- Recognized explicit YAML 1.1 `!!merge` keys, including verbatim tags and `%TAG`-expanded
  handles, everywhere implicit `<<` merge keys are supported.
- Recognized the YAML 1.1 `!!value` tag while intentionally treating it as a no-op annotation.
- Accepted valid zero-indented root folded block scalars, including `#`-prefixed content lines.
- Fixed externally tagged `typetag` trait-object deserialization by consuming the closing mapping
  event when a Serde map visitor returns after its final key/value pair, preventing a false
  "multiple YAML documents" error.
- Rejected non-UTF-8 canonical include and root-file paths before resolver policy checks and source
  identity handling, preventing lossy path collisions and policy bypasses on Unix.
- Reported alias-use locations as primary for unsupported-tag and budget failures during replay,
  while retaining the anchor-definition locations as secondary context.

### Testing

- Reviewed yaml test suite, made sure all 350 active IDs and all 402 active cases are represented and documented
  we use  [YAML Test Suite v2022-01-17](https://github.com/yaml/yaml-test-suite/releases/tag/v2022-01-17).
- property test with 1,024 generated cases to check the round trip.
- added tests for [typetag](https://crates.io/crates/typetag).

## 1.1.0 Maintenance release

### Added

- Added granit-parser resource limits to `Budget` (#172):
  - `max_buffered_comment_events` (default: 32)
  - `simple_key_max_lookahead` (default: 1,024 characters)
  - `flow_nesting_limit` (default: 255)

  The limits are applied to parsers created for strings, readers, standalone budget checks, and
  included YAML sources. When the `serde_derived_types` feature is enabled, deserializing an older
  `Budget` representation that omits these fields uses the documented defaults.

### Fixes

- Fixed enums tags for struct variants (#177).
- Improved error message wording (#178).
