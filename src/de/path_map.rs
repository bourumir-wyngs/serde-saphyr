//! YAML paths and their source locations, recorded during deserialization.
//!
//! Use [`PathMap::locations_exact`] for a value and [`PathMap::key_locations_exact`]
//! for its mapping key. For a missing value, [`PathMap::locations_exact_or_ancestor`]
//! finds the nearest recorded parent without guessing a different spelling.
//! See [`crate::Deserializer::with_path_map`] for key spelling and coverage.
//!
//! Validation libraries may use Rust field identifiers such as `user_id` for
//! a YAML key spelled `userId`. [`PathKey::segments`] exposes the individual keys
//! and indices. [`PathMap::locations_for`] resolves the path to its YAML use and
//! definition locations, allowing spelling differences and ancestor fallback.
//!
//! Matching rules for [`PathMap::locations_for`]:
//! - Paths must have the same length. All but the final key-to-index fallback also
//!   require the same per-segment kind (key vs index).
//! - Segment names are first normalized by stripping Rust raw-identifier prefixes (`r#type` →
//!   `type`) to work around reserved-keyword field names.
//! - `PathMap::search` runs multiple passes from most exact to most fuzzy:
//!   1. Direct lookup (exact `Path` equality).
//!   2. Whole-path ASCII case-insensitive match.
//!   3. Token-sequence match: split on separators and common casing/digit boundaries
//!      (`user_id`, `userId`, `user-id` → tokens `user`, `id`).
//!   4. Collapsed match: drop all non-alphanumeric characters and compare ASCII-lowercased.
//!   5. Key-to-index fallback for validation paths produced by custom deserialization
//!      that transforms sequences into maps.
//!
//! Any non-direct pass succeeds only if it yields exactly one candidate; otherwise the result is
//! considered ambiguous.

use crate::location::Locations;

use std::borrow::Cow;
use std::collections::HashMap;

/// Kind of a segment returned by [`PathKey::segments`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PathKind {
    /// A mapping key, including keys that happen to contain only digits.
    Key,
    /// A sequence index.
    Index,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PathSegment {
    pub(crate) kind: PathKind,
    pub(crate) name: String,
}

impl From<&str> for PathSegment {
    fn from(value: &str) -> Self {
        Self {
            kind: PathKind::Key,
            name: value.to_owned(),
        }
    }
}

impl From<String> for PathSegment {
    fn from(value: String) -> Self {
        Self {
            kind: PathKind::Key,
            name: value,
        }
    }
}

impl<'a> From<Cow<'a, str>> for PathSegment {
    fn from(value: Cow<'a, str>) -> Self {
        Self {
            kind: PathKind::Key,
            name: value.into_owned(),
        }
    }
}

impl From<usize> for PathSegment {
    fn from(value: usize) -> Self {
        Self {
            kind: PathKind::Index,
            name: value.to_string(),
        }
    }
}

/// A structured path to a deserialized value.
///
/// Use `PathKey::from("servers")` for a top-level mapping key or [`Self::new`]
/// for the document root. `PathKey::from` accepts `&str`, `&String` and `String`.
/// Extend the path with [`Self::join_key`] and
/// [`Self::join_index`], then pass it to a [`PathMap`].
///
/// Each string is one literal YAML key, including any dots or brackets.
/// `PathKey::from("")` refers to a key with an empty name.
///
/// # Example
///
/// Find the port of the second server. The YAML key `http.port` is a single
/// segment, even though it contains a dot and Serde calls the field `port`.
///
/// ```rust
/// use serde::Deserialize;
/// use serde_saphyr::{path_map::PathKey, with_deserializer_from_str};
///
/// #[derive(Deserialize)]
/// struct Server {
///     #[serde(rename = "http.port")]
///     port: u16,
/// }
///
/// let yaml = "- http.port: 80\n- http.port: 443\n";
/// let (servers, paths) = with_deserializer_from_str(yaml, |de| {
///     de.deserialize_with_path_map::<Vec<Server>>()
/// })?;
///
/// // Use PathKey::new() for the root. PathKey::from("") selects an empty key.
/// let second = PathKey::new().join_index(1);
/// let port = second.join_key("http.port");
/// let loc = paths.locations_exact(&port).unwrap().reference_location;
/// assert_eq!(servers[1].port, 443);
/// assert_eq!((loc.line(), loc.column()), (2, 14));
///
/// // A mapping key named "1" is distinct from sequence index 1.
/// assert!(!paths.contains_exact(&PathKey::from("1")));
/// # Ok::<(), serde_saphyr::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct PathKey {
    segments: Vec<PathSegment>,
}

impl From<&str> for PathKey {
    /// Start a path with one literal YAML mapping key.
    ///
    /// Use [`PathKey::new()`] for the document root. An empty string selects
    /// the empty key in a YAML mapping such as `"": value`.
    ///
    /// ```rust
    /// use serde_saphyr::path_map::{PathKey, PathKind};
    ///
    /// let root = PathKey::new();         // The document root has no segments.
    /// let empty_key = PathKey::from(""); // One key whose name is empty.
    /// let port = PathKey::from("port");  // One key named "port".
    /// assert_eq!(root.segments().count(), 0);
    /// assert_eq!(empty_key.segments().next(), Some((PathKind::Key, "")));
    /// assert_eq!(port.segments().next(), Some((PathKind::Key, "port")));
    /// ```
    fn from(key: &str) -> Self {
        Self::new().join_key(key)
    }
}

impl From<&String> for PathKey {
    /// Copy one mapping key while leaving the original string available.
    fn from(key: &String) -> Self {
        Self::from(key.as_str())
    }
}

impl From<String> for PathKey {
    /// Start a path with one mapping key, taking ownership of its string.
    /// An empty string is still a key. Use [`PathKey::new()`] for the root.
    fn from(key: String) -> Self {
        Self::new().join_key(key)
    }
}

impl PathKey {
    /// Construct a path referring to the root value.
    /// To select an empty mapping key, use `PathKey::from("")`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Return this path extended with a mapping key.
    #[must_use]
    pub fn join_key(mut self, key: impl Into<String>) -> Self {
        self.segments.push(PathSegment {
            kind: PathKind::Key,
            name: key.into(),
        });
        self
    }

    /// Return this path extended with a sequence index.
    #[must_use]
    pub fn join_index(mut self, index: usize) -> Self {
        self.segments.push(index.into());
        self
    }

    /// Iterate over this path's segments from the root toward the value.
    ///
    /// Each item contains the segment kind and its text, borrowed from this path.
    /// Segment text is preserved; indices built with [`Self::join_index`] are decimal strings.
    /// The root path has no segments. Iteration does not allocate.
    ///
    /// ```rust
    /// use serde_saphyr::path_map::{PathKey, PathKind};
    ///
    /// let path = PathKey::from("items").join_index(2).join_key("name");
    /// assert_eq!(path.segments().collect::<Vec<_>>(), vec![
    ///     (PathKind::Key, "items"),
    ///     (PathKind::Index, "2"),
    ///     (PathKind::Key, "name"),
    /// ]);
    /// ```
    pub fn segments(&self) -> impl Iterator<Item = (PathKind, &str)> {
        self.segments
            .iter()
            .map(|seg| (seg.kind, seg.name.as_str()))
    }

    fn len(&self) -> usize {
        self.segments.len()
    }

    fn leaf(&self) -> Option<&str> {
        self.segments.last().map(|seg| seg.name.as_str())
    }
}

#[cfg(any(test, feature = "garde", feature = "validator"))]
fn format_path_with_resolved_leaf(path: &PathKey, resolved_leaf: Cow<'_, str>) -> String {
    // For a root path, the caller supplies its localized label as the resolved leaf.
    if path.segments.is_empty() {
        return resolved_leaf.into_owned();
    }
    let mut out = String::new();
    let last_index = path.segments.len().saturating_sub(1);

    for (idx, seg) in path.segments.iter().enumerate() {
        match seg.kind {
            PathKind::Index => {
                out.push('[');
                out.push_str(&seg.name);
                out.push(']');
            }
            PathKind::Key => {
                if idx > 0 {
                    out.push('.');
                }
                if idx == last_index {
                    out.push_str(&resolved_leaf);
                } else {
                    out.push_str(&seg.name);
                }
            }
        }
    }

    if out.is_empty() {
        "<root>".to_owned()
    } else {
        out
    }
}

#[cfg(feature = "garde")]
pub(crate) fn path_key_from_garde(path: &garde::error::Path) -> PathKey {
    use garde::error::Kind;

    let mut segs: Vec<PathSegment> = path
        .__iter()
        .map(|(k, s)| match k {
            Kind::Index => PathSegment {
                kind: PathKind::Index,
                name: s.as_str().to_owned(),
            },
            _ => PathSegment {
                kind: PathKind::Key,
                name: s.as_str().to_owned(),
            },
        })
        .collect();
    segs.reverse();

    PathKey { segments: segs }
}

/// YAML locations recorded while deserializing a document.
///
/// Enable the `path_map` feature and use [`crate::with_deserializer_from_str`]
/// to return a typed value and its source locations in one pass. Build a
/// [`PathKey`] from YAML key names and zero-based sequence indices.
///
/// # Examples
///
/// ## Locate a value after checking a configuration
///
/// [`crate::Deserializer::deserialize_with_path_map`] reads both limits as
/// integers. The application checks their order and uses [`Self::locations_exact`]
/// to point to the `4` on the second line.
///
/// ```rust
/// use serde::Deserialize;
/// use serde_saphyr::{path_map::PathKey, with_deserializer_from_str};
///
/// #[derive(Deserialize)]
/// struct Limits { min: u16, max: u16 }
///
/// let yaml = "min: 6\nmax: 4\n";
/// let (limits, paths) = with_deserializer_from_str(yaml, |de| {
///     de.deserialize_with_path_map::<Limits>()
/// })?;
///
/// assert!(limits.max < limits.min);
/// let path = PathKey::from("max");
/// let loc = paths.locations_exact(&path).unwrap().reference_location;
/// assert_eq!((loc.line(), loc.column()), (2, 6));
/// # Ok::<(), serde_saphyr::Error>(())
/// ```
///
/// ## Locate an unknown key with `serde_ignored`
///
/// [`crate::Deserializer::with_path_map`] lets an adapter drive deserialization.
/// Here we collect unknown top-level keys and use [`Self::key_locations_exact`]
/// to highlight `old.tls` on line 2 even though its value starts on line 3.
///
/// ```rust
/// use serde::Deserialize;
/// use serde_ignored::Path;
/// use serde_saphyr::{path_map::PathKey, with_deserializer_from_str};
///
/// #[derive(Deserialize)]
/// struct Config { port: u16 }
///
/// let yaml = "port: 443\nold.tls:\n  enabled: true\n";
/// let mut ignored = Vec::new();
/// let (config, paths) = with_deserializer_from_str(yaml, |de| {
///     de.with_path_map(|de| {
///         serde_ignored::deserialize::<_, _, Config>(de, |path| {
///             if let Path::Map { parent: Path::Root, key } = path {
///                 // Keep the dot in the key as part of a single segment.
///                 ignored.push(PathKey::from(key));
///             }
///         })
///     })
/// })?;
///
/// assert_eq!(config.port, 443);
/// let loc = paths.key_locations_exact(&ignored[0]).unwrap().reference_location;
/// assert_eq!((loc.line(), loc.column()), (2, 1));
/// # Ok::<(), serde_saphyr::Error>(())
/// ```
///
/// # Recorded paths
///
/// Paths follow the YAML values visited by Serde.
/// For a typed externally tagged enum, `Tcp: {port: 80}`
/// gives the path `Tcp.port`, while `!Tcp {port: 80}` gives `port`.
/// Wrappers such as [`crate::Spanned`] introduce no extra segments.
///
/// This is a record of deserialization. Complex mapping keys may have no string
/// segment, and custom deserializers and merge processing can change which paths
/// are visited. An unrecorded path does not prove that a key was absent in the input.
///
/// Descendants share their parent paths. The map stores one node per distinct
/// path prefix and one copy of each key or index under its parent. This includes
/// ignored fields visited by Serde. The parser's node and scalar budgets limit
/// the input to recording. There is no separate byte limit for the map.
///
#[cfg_attr(
    any(feature = "garde", feature = "validator"),
    doc = "Use the map attached to [`crate::Error::ValidationError`] to look up each [`crate::ValidationIssue::path`]."
)]
#[cfg_attr(
    feature = "garde",
    doc = "For garde, the validation map omits enum variant names and includes the tuple field index `[0]` of newtype variants. Manual path maps follow the YAML representation."
)]
#[derive(Debug, Clone)]
pub struct PathMap {
    // An indexed trie lets siblings share the entire path to their parent.
    // Flat storage also keeps Clone and Drop independent of the YAML depth.
    nodes: Vec<PathNode>,
}

const ROOT: usize = 0;

#[derive(Debug, Clone, Default)]
struct PathNode {
    // A prefix can exist without having a recorded value of its own.
    entry: Option<PathEntry>,
    children: HashMap<PathSegment, usize>,
}

#[derive(Debug, Clone)]
struct PathEntry {
    value: Locations,
    key: Option<Locations>,
}

impl PathMap {
    /// Whether this exact path was recorded. Uses the same matching rules as
    /// [`Self::locations_exact`], including for explicitly null or empty values.
    #[must_use]
    pub fn contains_exact(&self, path: &PathKey) -> bool {
        self.exact(&path.segments).is_some()
    }

    /// Return the value locations for this exact path, or `None` if unrecorded.
    ///
    /// Key spelling and case must match. The key `"0"` and index `0` are distinct.
    /// Use [`Self::locations_exact_or_ancestor`] for a missing field or
    /// [`Self::locations_for`] for validation paths with different spellings.
    #[must_use]
    pub fn locations_exact(&self, path: &PathKey) -> Option<Locations> {
        self.exact(&path.segments).map(|entry| entry.value)
    }

    /// Return the mapping key's use and definition sites for an exact path.
    ///
    /// Use this to highlight an unknown setting even when its value starts on
    /// another line. Returns `None` for unrecorded paths, the root, sequence
    /// indices and synthetic segments without a YAML key.
    ///
    /// ```
    /// use serde_saphyr::{path_map::PathKey, with_deserializer_from_str};
    /// use std::collections::BTreeMap;
    ///
    /// let (_, paths) = with_deserializer_from_str("ports:\n  - 80\n", |de| {
    ///     de.deserialize_with_path_map::<BTreeMap<String, Vec<u16>>>()
    /// })?;
    /// let ports = PathKey::from("ports");
    /// assert_eq!(paths.key_locations_exact(&ports).unwrap().reference_location.line(), 1);
    /// assert_eq!(paths.locations_exact(&ports).unwrap().reference_location.line(), 2);
    /// # Ok::<(), serde_saphyr::Error>(())
    /// ```
    #[must_use]
    pub fn key_locations_exact(&self, path: &PathKey) -> Option<Locations> {
        self.exact(&path.segments).and_then(|entry| entry.key)
    }

    /// Return the value locations for this path or its nearest recorded ancestor.
    ///
    /// Each lookup follows [`Self::locations_exact`], preserving spelling, case
    /// and segment kind. For example, a missing `server.time_out` can resolve to
    /// `server` even when `server.timeOut` exists. Probes only prefixes of the
    /// path, including the root. Returns `None` if none were recorded.
    #[must_use]
    pub fn locations_exact_or_ancestor(&self, path: &PathKey) -> Option<Locations> {
        let mut node = &self.nodes[ROOT];
        let mut nearest = node.entry.as_ref();
        for segment in &path.segments {
            let Some(&child) = node.children.get(segment) else {
                break;
            };
            node = &self.nodes[child];
            nearest = node.entry.as_ref().or(nearest);
        }
        nearest.map(|entry| entry.value)
    }

    /// Find the use and definition locations associated with a path.
    ///
    /// Tries an exact match, then the spelling and key-to-index matching rules
    /// described in this module. Each non-exact matching pass requires a unique
    /// candidate. If the full path cannot be resolved, tries its nearest ancestors
    /// in turn, including the root. An ambiguous child can therefore resolve to a
    /// recorded parent, but never to an arbitrarily chosen child.
    ///
    /// An empty path returns the root location when one was recorded. Returns
    /// `None` when neither the path nor any ancestor can be resolved. Not every
    /// value has a recorded location, particularly with custom deserialization.
    ///
    /// Locations remain relative to their YAML sources, regardless of rendering
    /// options such as [`crate::RenderOptions::line_offset`].
    ///
    /// ```rust
    /// use serde_saphyr::{path_map::PathKey, with_deserializer_from_str};
    /// use std::collections::BTreeMap;
    ///
    /// let (_, map) = with_deserializer_from_str("items: [a, b]", |de| {
    ///     de.deserialize_with_path_map::<BTreeMap<String, Vec<String>>>()
    /// })?;
    /// let items = PathKey::from("items");
    /// let parent = map.locations_exact(&items).unwrap();
    /// let missing = items.join_index(2);
    /// assert!(!map.contains_exact(&missing));
    /// assert_eq!(map.locations_for(&missing), Some(parent));
    /// # Ok::<(), serde_saphyr::Error>(())
    /// ```
    ///
    /// With `garde` or `validator` enabled, each validation issue supplies a path to look up.
    ///
    /// ```rust
    /// # #[cfg(any(feature = "garde", feature = "validator"))]
    /// # {
    /// use serde_saphyr::{Error, Locations};
    ///
    /// fn validation_locations(error: &Error) -> Vec<Option<Locations>> {
    ///     match error.without_snippet() {
    ///         Error::ValidationError { issues, locations, .. } => issues.iter()
    ///             .map(|issue| locations.locations_for(&issue.path))
    ///             .collect(),
    ///         _ => Vec::new(),
    ///     }
    /// }
    /// # }
    /// ```
    #[must_use]
    pub fn locations_for(&self, path: &PathKey) -> Option<Locations> {
        self.resolve(path).0
    }

    /// Use the same lookup for plain messages, snippets and miette. Only the
    /// display layer needs a localized label for the empty path.
    #[cfg(any(feature = "garde", feature = "validator"))]
    pub(crate) fn resolve_for_display(
        &self,
        path: &PathKey,
        l10n: &dyn crate::localizer::Localizer,
    ) -> (Locations, String) {
        let (locations, leaf) = self.resolve(path);
        let label = leaf
            .map(Cow::Borrowed)
            .unwrap_or_else(|| l10n.root_path_label());
        (
            locations.unwrap_or(Locations::UNKNOWN),
            format_path_with_resolved_leaf(path, label),
        )
    }

    pub(crate) fn new() -> Self {
        Self {
            nodes: vec![PathNode::default()],
        }
    }

    // Rendering a validation error must apply the same line offset to a key
    // and its value, including in a custom formatter's temporary display map.
    #[cfg(any(feature = "garde", feature = "validator"))]
    pub(crate) fn all_locations(&self) -> impl Iterator<Item = &Locations> {
        self.nodes
            .iter()
            .filter_map(|node| node.entry.as_ref())
            .flat_map(|entry| std::iter::once(&entry.value).chain(&entry.key))
    }

    #[cfg(any(feature = "garde", feature = "validator"))]
    pub(crate) fn all_locations_mut(&mut self) -> impl Iterator<Item = &mut Locations> {
        self.nodes
            .iter_mut()
            .filter_map(|node| node.entry.as_mut())
            .flat_map(|entry| std::iter::once(&mut entry.value).chain(&mut entry.key))
    }

    // Only a new edge needs storage. Reusing a path keeps its descendants,
    // even when a duplicate key replaces the locations on this node.
    fn child(&mut self, parent: usize, segment: PathSegment) -> usize {
        let next = self.nodes.len();
        let id = *self.nodes[parent].children.entry(segment).or_insert(next);
        if id == next {
            self.nodes.push(PathNode::default());
        }
        id
    }

    pub(crate) fn insert(&mut self, path: PathKey, value: Locations) {
        let mut id = ROOT;
        for segment in path.segments {
            id = self.child(id, segment);
        }
        self.nodes[id].entry = Some(PathEntry { value, key: None });
    }

    fn exact(&self, path: &[PathSegment]) -> Option<&PathEntry> {
        let mut node = &self.nodes[ROOT];
        for segment in path {
            node = &self.nodes[*node.children.get(segment)?];
        }
        node.entry.as_ref()
    }

    fn search<'a>(&'a self, path: &'a [PathSegment]) -> Option<(Locations, &'a str)> {
        // 1) Direct lookup. The root has no leaf and is handled by resolve.
        let leaf = path.last()?;
        if let Some(entry) = self.exact(path) {
            return Some((entry.value, &leaf.name));
        }

        // Multi-pass matching (more exact -> more fuzzy). Each pass succeeds only if it yields
        // exactly one candidate.
        //
        // This is used to bridge Rust field paths (snake_case, etc.) to YAML key spellings
        // recorded during deserialization, without attempting arbitrary rename mapping.

        // 2) Whole-path case-insensitive match (only if unique).
        self.find_unique_by(path, segments_equal_case_insensitive)
            // 3) Token-sequence match (only if unique).
            //
            // Tokenization is stronger than “collapsed” matching: it treats separators and common
            // casing boundaries as token boundaries, reducing false collisions like:
            //   ab_c  vs a_bc  (both collapse to "abc", but tokenize to ["ab","c"] vs ["a","bc"]).
            .or_else(|| self.find_unique_by(path, segments_equal_tokenized_case_insensitive))
            // 4) Loose collapsed match (only if unique): remove all non-alphanumeric characters
            // within each segment and compare case-insensitively.
            .or_else(|| self.find_unique_by(path, segments_equal_collapsed_case_insensitive))
            // 5) Key-to-index fallback (only if unique): allow garde paths that contain map keys
            // to resolve to recorded sequence indices when custom deserialization transforms a
            // YAML sequence into a map keyed by derived IDs.
            .or_else(|| self.find_unique_by(path, segments_equal_key_to_index_fallback))
    }

    /// Location and leaf are independent. The root has no leaf, and an
    /// unrecorded field still has a name to display.
    fn resolve<'a>(&'a self, path: &'a PathKey) -> (Option<Locations>, Option<&'a str>) {
        for len in (1..=path.len()).rev() {
            if let Some((locations, leaf)) = self.search(&path.segments[..len]) {
                // Use the YAML spelling for a full match. An ancestor supplies
                // only the location, so keep the missing field's own name.
                let label = if len == path.len() {
                    Some(leaf)
                } else {
                    path.leaf()
                };
                return (Some(locations), label);
            }
        }
        (
            self.nodes[ROOT].entry.as_ref().map(|entry| entry.value),
            path.leaf(),
        )
    }

    // A prefix can be ambiguous even when only one complete path matches.
    // Walk matching branches depth first, keeping only one iterator per level.
    fn find_unique_by(
        &self,
        target: &[PathSegment],
        matches: impl Fn(&PathSegment, &PathSegment) -> bool,
    ) -> Option<(Locations, &str)> {
        let mut found = None;
        let mut stack = smallvec::SmallVec::<[_; 4]>::new();
        stack.push(self.nodes[ROOT].children.iter());
        while let Some(children) = stack.last_mut() {
            let Some((segment, &child)) = children.next() else {
                stack.pop();
                continue;
            };
            let depth = stack.len();
            let node = &self.nodes[child];
            if depth < target.len() {
                // Skip leaves before doing any spelling or token comparisons.
                if !node.children.is_empty() && matches(&target[depth - 1], segment) {
                    stack.push(node.children.iter());
                }
            } else if let Some(entry) = &node.entry
                && matches(&target[depth - 1], segment)
            {
                if found.is_some() {
                    return None;
                }
                found = Some((entry.value, segment.name.as_str()));
            }
        }
        found
    }
}

fn segments_equal_key_to_index_fallback(target: &PathSegment, candidate: &PathSegment) -> bool {
    // A derived map key can stand for a sequence index only if the whole
    // path identifies one candidate. Never match an index to a mapping key.
    if target.kind == PathKind::Key && candidate.kind == PathKind::Index {
        return !target.name.is_empty() && !candidate.name.is_empty();
    }
    segments_equal_case_insensitive(target, candidate)
}

fn strip_raw_identifier_prefix(s: &str) -> &str {
    // Rust raw identifiers are formatted like `r#type`.
    s.strip_prefix("r#").unwrap_or(s)
}

fn segments_equal_case_insensitive(target: &PathSegment, candidate: &PathSegment) -> bool {
    match (target.kind, candidate.kind) {
        (PathKind::Index, PathKind::Index) => target.name == candidate.name,
        (PathKind::Key, PathKind::Key) => strip_raw_identifier_prefix(&target.name)
            .eq_ignore_ascii_case(strip_raw_identifier_prefix(&candidate.name)),
        _ => false,
    }
}

fn collapse_non_alnum_ascii_lower(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    out.extend(
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase()),
    );
    out
}

fn segments_equal_collapsed_case_insensitive(
    target: &PathSegment,
    candidate: &PathSegment,
) -> bool {
    match (target.kind, candidate.kind) {
        (PathKind::Index, PathKind::Index) => target.name == candidate.name,
        (PathKind::Key, PathKind::Key) => {
            collapse_non_alnum_ascii_lower(strip_raw_identifier_prefix(&target.name))
                == collapse_non_alnum_ascii_lower(strip_raw_identifier_prefix(&candidate.name))
        }
        _ => false,
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum CharClass {
    Lower,
    Upper,
    Digit,
    Other,
}

fn classify_ascii(c: char) -> CharClass {
    if c.is_ascii_lowercase() {
        CharClass::Lower
    } else if c.is_ascii_uppercase() {
        CharClass::Upper
    } else if c.is_ascii_digit() {
        CharClass::Digit
    } else {
        CharClass::Other
    }
}

fn tokenize_segment(s: &str) -> Vec<String> {
    // 1) Split on any non-alphanumeric separator.
    // 2) Further split each piece on:
    //    - camel/pascal case boundaries (userId -> user + id)
    //    - digit boundaries (sha256Sum -> sha + 256 + sum)
    //    - acronym boundary heuristic (HTTPServer -> http + server)
    let mut tokens = Vec::new();

    for piece in s
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|p| !p.is_empty())
    {
        let chars: Vec<char> = piece.chars().collect();
        if chars.is_empty() {
            continue;
        }

        let mut start = 0usize;
        for i in 1..chars.len() {
            let prev = classify_ascii(chars[i - 1]);
            let curr = classify_ascii(chars[i]);
            let next = chars.get(i + 1).copied().map(classify_ascii);

            let boundary = match (prev, curr) {
                // userId / userID / userID2
                (CharClass::Lower, CharClass::Upper) => true,
                // sha256 / foo2Bar
                (CharClass::Digit, CharClass::Lower | CharClass::Upper) => true,
                (CharClass::Lower | CharClass::Upper, CharClass::Digit) => true,
                // HTTPServer: split before the S in Server (Acronym + Word)
                (CharClass::Upper, CharClass::Upper) if matches!(next, Some(CharClass::Lower)) => {
                    true
                }
                _ => false,
            };

            if boundary {
                if start < i {
                    let tok: String = chars[start..i]
                        .iter()
                        .map(char::to_ascii_lowercase)
                        .collect();
                    if !tok.is_empty() {
                        tokens.push(tok);
                    }
                }
                start = i;
            }
        }

        if start < chars.len() {
            let tok: String = chars[start..]
                .iter()
                .map(char::to_ascii_lowercase)
                .collect();
            if !tok.is_empty() {
                tokens.push(tok);
            }
        }
    }

    tokens
}

fn segments_equal_tokenized_case_insensitive(
    target: &PathSegment,
    candidate: &PathSegment,
) -> bool {
    match (target.kind, candidate.kind) {
        (PathKind::Index, PathKind::Index) => target.name == candidate.name,
        (PathKind::Key, PathKind::Key) => {
            tokenize_segment(strip_raw_identifier_prefix(&target.name))
                == tokenize_segment(strip_raw_identifier_prefix(&candidate.name))
        }
        _ => false,
    }
}

pub(crate) struct PathRecorder {
    // Node indices along the active path, excluding the root.
    stack: Vec<usize>,
    pub(crate) map: PathMap,
    /// Garde identifies enum fields by their Rust field or tuple position.
    pub(crate) garde_enum_paths: bool,
}

impl PathRecorder {
    pub(crate) fn new() -> Self {
        Self {
            stack: Vec::new(),
            map: PathMap::new(),
            garde_enum_paths: false,
        }
    }

    /// Enter `segment` under the active node. A recorded `value` replaces
    /// both locations together. Only a physical mapping key supplies `key`.
    pub(crate) fn push(
        &mut self,
        segment: PathSegment,
        value: Option<Locations>,
        key: Option<Locations>,
    ) {
        let parent = self.stack.last().copied().unwrap_or(ROOT);
        let child = self.map.child(parent, segment);
        if let Some(value) = value {
            self.map.nodes[child].entry = Some(PathEntry { value, key });
        }
        self.stack.push(child);
    }

    pub(crate) fn pop(&mut self) {
        self.stack.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Location;

    fn locs(line: usize, column: usize) -> Locations {
        let l = Location::new(line, column);
        Locations {
            reference_location: l,
            defined_location: l,
        }
    }

    fn p2(a: &str, b: &str) -> PathKey {
        PathKey::from(a).join_key(b)
    }

    #[test]
    fn ignored_sequence_keeps_one_copy_of_its_long_parent_key() {
        #[derive(serde::Deserialize)]
        struct Config {
            known: bool,
        }

        // An explicit key can be longer than the simple-key lookahead limit.
        let key = "k".repeat(16 * 1024);
        let yaml = format!("known: true\n? {key}\n: [{}0]\n", "0,".repeat(255));
        let (config, map) =
            crate::with_deserializer_from_str(&yaml, |de| de.deserialize_with_path_map::<Config>())
                .unwrap();
        assert!(config.known);
        let last = PathKey::from(&key).join_index(255);
        assert_eq!(
            map.locations_exact(&last).unwrap().defined_location.line(),
            3
        );

        // Count retained names directly, independent of allocator and platform.
        let bytes: usize = map
            .nodes
            .iter()
            .flat_map(|node| node.children.keys())
            .filter(|segment| segment.kind == PathKind::Key)
            .map(|segment| segment.name.len())
            .sum();
        assert_eq!(bytes, "known".len() + key.len());
        assert_eq!(map.nodes.len(), 1 + 2 + 256);
    }

    #[test]
    fn fuzzy_matching_checks_complete_paths_across_similar_parents() {
        let mut map = PathMap::new();
        map.insert(PathKey::new(), locs(1, 1));
        map.insert(p2("serverList", "httpPort"), locs(2, 3));
        map.insert(p2("server-list", "other"), locs(3, 4));
        let target = p2("server_list", "http_port");
        assert_eq!(map.resolve(&target), (Some(locs(2, 3)), Some("httpPort")));

        // A branch without a recorded value is never a fallback candidate.
        let prefix = PathKey::from("serverList");
        assert!(!map.contains_exact(&prefix));
        assert_eq!(map.locations_exact_or_ancestor(&prefix), Some(locs(1, 1)));
        map.insert(p2("server-list", "http-port"), locs(4, 5));
        assert_eq!(map.resolve(&target), (Some(locs(1, 1)), Some("http_port")));
    }

    #[test]
    fn revisiting_a_prefix_replaces_its_locations_and_keeps_children() {
        let mut recorder = PathRecorder::new();
        recorder.push("parent".into(), Some(locs(1, 8)), Some(locs(1, 1)));
        recorder.push("child".into(), Some(locs(2, 10)), None);
        recorder.pop();
        recorder.pop();
        recorder.push("parent".into(), Some(locs(3, 8)), None);

        let map = recorder.map;
        let path = PathKey::from("parent");
        assert_eq!(map.nodes.len(), 3);
        assert_eq!(map.locations_exact(&path), Some(locs(3, 8)));
        assert_eq!(map.key_locations_exact(&path), None);
        assert_eq!(
            map.locations_exact(&path.join_key("child")),
            Some(locs(2, 10))
        );
    }

    #[rstest::rstest]
    #[case::root(PathKey::new(), "ROOT", "ROOT")]
    #[case::empty_root_label(PathKey::new(), "", "")]
    #[case::default_root_label(PathKey::new(), "<root>", "<root>")]
    #[case::key(PathKey::from("field"), "renamedField", "renamedField")]
    #[case::nested(
        PathKey::from("items").join_index(2).join_key("name"),
        "displayName",
        "items[2].displayName"
    )]
    #[case::index(PathKey::new().join_index(2), "unused", "[2]")]
    #[case::empty_key(PathKey::from(""), "", "<root>")]
    fn format_path_preserves_root_labels_and_existing_segments(
        #[case] path: PathKey,
        #[case] resolved_leaf: &str,
        #[case] expected: &str,
    ) {
        assert_eq!(
            format_path_with_resolved_leaf(&path, Cow::Borrowed(resolved_leaf)),
            expected
        );
    }

    #[test]
    fn search_direct_hit() {
        let mut m = PathMap::new();
        let k = p2("gp", "a1");
        m.insert(k.clone(), locs(3, 7));

        assert_eq!(m.resolve(&k), (Some(locs(3, 7)), Some("a1")));
    }

    #[test]
    fn fuzzy_ancestor_supplies_the_location_but_keeps_the_missing_leaf() {
        let mut map = PathMap::new();
        map.insert(PathKey::new(), locs(1, 1));
        map.insert(p2("config", "serverList"), locs(2, 3));

        let servers = p2("config", "server_list");
        assert_eq!(
            map.resolve(&servers),
            (Some(locs(2, 3)), Some("serverList"))
        );
        let missing = servers.join_index(1).join_key("http_port");
        assert_eq!(map.resolve(&missing), (Some(locs(2, 3)), Some("http_port")));
    }

    #[test]
    fn public_lookup_exposes_recorded_root_without_requiring_a_leaf_label() {
        let mut map = PathMap::new();
        let root = PathKey::new();
        let missing = root.clone().join_key("missing").join_key("value");
        assert_eq!(map.locations_for(&root), None);
        assert_eq!(map.locations_for(&missing), None);

        map.insert(root.clone(), locs(1, 1));
        assert_eq!(map.locations_for(&root), Some(locs(1, 1)));
        assert_eq!(map.locations_for(&missing), Some(locs(1, 1)));

        map.insert(root.join_key("missing"), locs(2, 3));
        assert_eq!(map.locations_for(&missing), Some(locs(2, 3)));
    }

    #[test]
    fn public_lookup_prefers_exact_matches_and_only_uses_unique_fuzzy_candidates() {
        let mut map = PathMap::new();
        let parent = PathKey::from("config");
        let camel_case = parent.clone().join_key("userId");
        let snake_case = parent.clone().join_key("user_id");
        map.insert(camel_case.clone(), locs(2, 9));
        assert_eq!(map.locations_for(&snake_case), Some(locs(2, 9)));

        map.insert(snake_case.clone(), locs(3, 10));
        assert_eq!(map.locations_for(&camel_case), Some(locs(2, 9)));
        assert_eq!(map.locations_for(&snake_case), Some(locs(3, 10)));
        // Both recorded spellings match this tokenized path; there is no ancestor yet.
        let ambiguous = parent.clone().join_key("User-Id");
        assert_eq!(map.locations_for(&ambiguous), None);

        map.insert(PathKey::new(), locs(1, 1));
        assert_eq!(map.locations_for(&ambiguous), Some(locs(1, 1)));
        map.insert(parent, locs(1, 9));
        assert_eq!(map.locations_for(&ambiguous), Some(locs(1, 9)));
    }

    #[test]
    fn search_case_insensitive_unique() {
        let mut m = PathMap::new();
        m.insert(p2("opwKinematics", "a1"), locs(10, 2));

        assert_eq!(
            m.resolve(&p2("OPWKINEMATICS", "A1")),
            (Some(locs(10, 2)), Some("a1"))
        );
    }

    #[test]
    fn search_case_insensitive_ambiguous() {
        let mut m = PathMap::new();
        m.insert(p2("FOO", "bar"), locs(1, 1));
        m.insert(p2("foo", "bar"), locs(2, 2));

        assert_eq!(m.resolve(&p2("Foo", "BAR")), (None, Some("BAR")));
    }

    #[test]
    fn search_tokenized_unique_snake_vs_camel() {
        let mut m = PathMap::new();
        m.insert(p2("userId", "a1"), locs(5, 9));

        assert_eq!(
            m.resolve(&p2("user_id", "a1")),
            (Some(locs(5, 9)), Some("a1"))
        );
    }

    #[test]
    fn search_tokenized_unique_separators_equivalent() {
        let mut m = PathMap::new();
        // All of these represent the same token sequence ["user","id"].
        m.insert(p2("user-id", "a1"), locs(7, 3));

        assert_eq!(
            m.resolve(&p2("user.id", "a1")),
            (Some(locs(7, 3)), Some("a1"))
        );
        assert_eq!(
            m.resolve(&p2("user id", "a1")),
            (Some(locs(7, 3)), Some("a1"))
        );
        assert_eq!(
            m.resolve(&p2("UserID", "a1")),
            (Some(locs(7, 3)), Some("a1"))
        );
    }

    #[test]
    fn search_tokenized_unique_digit_boundaries() {
        let mut m = PathMap::new();
        m.insert(p2("sha_256_sum", "a1"), locs(9, 4));

        assert_eq!(
            m.resolve(&p2("sha256Sum", "a1")),
            (Some(locs(9, 4)), Some("a1"))
        );
    }

    #[test]
    fn search_tokenized_unique_acronym_boundary() {
        let mut m = PathMap::new();
        m.insert(p2("http_server", "a1"), locs(11, 2));

        assert_eq!(
            m.resolve(&p2("HTTPServer", "a1")),
            (Some(locs(11, 2)), Some("a1"))
        );
    }

    #[test]
    fn search_collapsed_fallback_avoids_token_collision() {
        let mut m = PathMap::new();
        // These collide under fully-collapsed matching ("abc"), but are distinct by tokens.
        m.insert(p2("ab_c", "x"), locs(1, 1));
        m.insert(p2("a_bc", "x"), locs(2, 2));

        // Target tokenizes to ["ab","c"], so we should pick only the first.
        assert_eq!(m.resolve(&p2("abC", "x")), (Some(locs(1, 1)), Some("x")));
    }

    #[test]
    fn search_collapsed_match_unique_after_token_pass_fails() {
        let mut m = PathMap::new();
        m.insert(p2("userid", "a1"), locs(12, 6));

        // Tokenization for "userId" yields ["user","id"], while "userid" yields ["userid"].
        // So token pass does not match; collapsed pass should still bridge it.
        assert_eq!(
            m.resolve(&p2("userId", "a1")),
            (Some(locs(12, 6)), Some("a1"))
        );
    }

    #[test]
    fn search_collapsed_match_ambiguous() {
        let mut m = PathMap::new();
        m.insert(p2("ab_c", "x"), locs(1, 1));
        m.insert(p2("a_bc", "x"), locs(2, 2));

        // Target tokenizes to ["abc"], so the token pass does not match either candidate.
        // Collapsed("abc") == "abc" matches both candidates, so the result must be ambiguous.
        assert_eq!(m.resolve(&p2("abc", "x")), (None, Some("x")));
    }

    #[test]
    fn search_returns_resolved_leaf_segment_when_leaf_is_renamed() {
        let mut m = PathMap::new();
        // YAML key spelling is camelCase, path might be snake_case.
        m.insert(PathKey::from("myField"), locs(1, 10));

        assert_eq!(
            m.resolve(&PathKey::from("my_field")),
            (Some(locs(1, 10)), Some("myField"))
        );
    }

    #[test]
    fn search_strips_raw_identifier_prefix() {
        let mut m = PathMap::new();
        // Rust reserved keywords use raw identifiers in paths (`r#type`), but YAML keys are plain.
        m.insert(PathKey::from("type"), locs(9, 3));

        assert_eq!(
            m.resolve(&PathKey::from("r#type")),
            (Some(locs(9, 3)), Some("type"))
        );
    }

    #[test]
    fn search_handles_index_segments() {
        let mut m = PathMap::new();
        let path = PathKey::from("items").join_index(2).join_key("name");
        m.insert(path, locs(5, 8));

        assert_eq!(
            m.resolve(&PathKey::from("items").join_index(2).join_key("name")),
            (Some(locs(5, 8)), Some("name"))
        );
    }
}
