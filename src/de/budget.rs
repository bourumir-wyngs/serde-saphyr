//! Streaming YAML budget checker using granit-parser.
//!
//! This inspects the parser's event stream and enforces simple budgets to
//! avoid pathological inputs

use super::error::{Error, budget_error};
use super::events::Ev;
use super::tags::{SfTag, is_yaml_merge_tag};
use crate::options::MergeKeyPolicy;
use granit_parser::{Event, Parser, ScanError, Tag};
use smallvec::SmallVec;
use std::collections::HashSet;

const DEFAULT_MAX_SCALAR_BYTES: usize = 64 * 1024 * 1024;
#[cfg(feature = "comments")]
const DEFAULT_MAX_TOTAL_COMMENT_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_SIMPLE_KEY_MAX_LOOKAHEAD: usize = 1024;
const DEFAULT_FLOW_NESTING_LIMIT: usize = 255;
const DEFAULT_MAX_PROPERTY_EXPANSION_DEPTH: usize = 64;
const DEFAULT_MAX_TOTAL_PROPERTY_INTERPOLATION_WORK: usize = 256 * 1024 * 1024;

#[cfg(all(feature = "serde_derived_types", feature = "comments"))]
fn default_max_total_comment_bytes() -> usize {
    DEFAULT_MAX_TOTAL_COMMENT_BYTES
}

#[cfg(feature = "serde_derived_types")]
fn default_max_recorded_anchor_events() -> usize {
    1_000_000
}

#[cfg(feature = "serde_derived_types")]
fn default_max_recorded_anchor_bytes() -> usize {
    64 * 1024 * 1024
}

#[cfg(feature = "comments")]
fn default_max_buffered_comment_events() -> usize {
    granit_parser::Options::default().max_buffered_comment_events
}

#[cfg(feature = "serde_derived_types")]
fn default_simple_key_max_lookahead() -> usize {
    DEFAULT_SIMPLE_KEY_MAX_LOOKAHEAD
}

#[cfg(feature = "serde_derived_types")]
fn default_flow_nesting_limit() -> usize {
    DEFAULT_FLOW_NESTING_LIMIT
}

#[cfg(feature = "serde_derived_types")]
fn default_max_property_expansion_depth() -> usize {
    DEFAULT_MAX_PROPERTY_EXPANSION_DEPTH
}

#[cfg(feature = "serde_derived_types")]
fn default_max_total_property_interpolation_work() -> usize {
    DEFAULT_MAX_TOTAL_PROPERTY_INTERPOLATION_WORK
}

/// Resource budgets for YAML parsing and deserialization.
///
/// The defaults are intentionally permissive for typical configuration files
/// while stopping obvious resource-amplifying inputs. Tune these per your
/// application if you regularly process very large YAML streams.
///
/// Example: using a `Budget` with `from_str_with_options` to parse into a small
/// `Config` struct.
///
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Config {
///     name: String,
///     enabled: bool,
///     retries: i32,
/// }
///
/// let yaml = r#"
///   name: My Application
///   enabled: true
///   retries: 5
/// "#;
///
/// let options = serde_saphyr::options! {
///     budget: serde_saphyr::budget! {
///         // Example override
///         max_documents: 2,
///     },
/// };
///
/// let cfg: Config = serde_saphyr::from_str_with_options(yaml, options).unwrap();
/// assert_eq!(cfg.retries, 5);
/// ```
#[non_exhaustive]
#[derive(Clone, Debug)]
#[cfg_attr(
    feature = "serde_derived_types",
    derive(serde::Serialize, serde::Deserialize)
)]
pub struct Budget {
    /// Hard cap on the size of the input in bytes.
    /// This limit only applies to reader-based input, to avoid resource exhaustion
    /// from large malicious inputs (even when they are valid YAML). String inputs can be
    /// checked by the caller when needed because they are already in memory.
    /// If the limit is exceeded, `serde_saphyr::Error::IOError` is returned with a
    /// `std::io::Error` cause using `ErrorKind::FileTooLarge`.
    ///
    /// If set to None, this check is not active. This may be needed when reading from
    /// stream into iterator, where potentially infinite input may need to be supported.
    ///
    /// Default: 256 Mb
    pub max_reader_input_bytes: Option<usize>,
    /// Maximum number of consecutive comment events the parser may buffer while resolving an
    /// ambiguous collection entry or looking for the next document during recovery.
    ///
    /// `granit-parser` enforces this limit. It defaults to the linked parser's setting.
    /// A value of `0` rejects the first comment that would need buffering.
    #[cfg_attr(
        feature = "serde_derived_types",
        serde(default = "default_max_buffered_comment_events")
    )]
    #[cfg(feature = "comments")]
    pub max_buffered_comment_events: usize,
    /// Maximum number of characters the scanner may inspect while resolving a simple key.
    ///
    /// A key at exactly this limit is accepted. Values above 1,024 relax YAML's simple-key
    /// length restriction, while lower values impose a stricter resource limit.
    ///
    /// Default: 1,024
    #[cfg_attr(
        feature = "serde_derived_types",
        serde(default = "default_simple_key_max_lookahead")
    )]
    pub simple_key_max_lookahead: usize,
    /// Maximum number of simultaneously nested flow collections.
    ///
    /// A value of `0` rejects the first flow collection opener.
    ///
    /// Default: 255
    #[cfg_attr(
        feature = "serde_derived_types",
        serde(default = "default_flow_nesting_limit")
    )]
    pub flow_nesting_limit: usize,
    /// Maximum total parser events (counting every event).
    ///
    /// Default: 1,000,000
    pub max_events: usize,
    /// Maximum number of alias (`*ref`) events allowed.
    ///
    /// Default: 50,000
    pub max_aliases: usize,
    /// Maximal total number of anchors (distinct `&anchor` definitions).
    ///
    /// Default: 50,000
    pub max_anchors: usize,
    /// Maximum cumulative number of event copies attempted for anchor retention.
    ///
    /// An event copied into multiple simultaneously open anchored containers is charged once
    /// for every destination buffer. Scalar anchor buffers and events recorded while replaying
    /// aliases are charged by the same limit.
    ///
    /// Default: `1_000_000` retained event copies.
    #[cfg_attr(
        feature = "serde_derived_types",
        serde(default = "default_max_recorded_anchor_events")
    )]
    pub max_recorded_anchor_events: usize,
    /// Maximum cumulative bytes of owned string payload attempted for retained anchor events.
    ///
    /// This counts owned scalar values and explicit tag spellings before each retained clone.
    /// Borrowed input text is excluded because cloning its [`std::borrow::Cow`] does not copy
    /// the referenced bytes. [`Budget::max_recorded_anchor_events`] separately limits the
    /// fixed-size event storage for both borrowed and owned input.
    ///
    /// Default: `67_108_864` bytes (64 MiB).
    #[cfg_attr(
        feature = "serde_derived_types",
        serde(default = "default_max_recorded_anchor_bytes")
    )]
    pub max_recorded_anchor_bytes: usize,
    /// Maximum nested operator-text expansions in one property interpolation.
    ///
    /// The root scalar is not included. This limit is used only when the `properties`
    /// feature is enabled and a property map is configured, or when
    /// `PropertySyntax::DockerCompose` or `PropertySyntax::DockerComposeWithNulls` is selected
    /// with an empty map.
    ///
    /// Default: 64
    #[cfg_attr(
        feature = "serde_derived_types",
        serde(default = "default_max_property_expansion_depth")
    )]
    pub max_property_expansion_depth: usize,
    /// Maximum cumulative property-interpolation work across one deserialization stream.
    ///
    /// Work is measured in attacker-controlled input bytes inspected while scanning property
    /// references and nested operator text. This limit is used only when the `properties`
    /// feature is enabled and a property map is configured, or when
    /// `PropertySyntax::DockerCompose` or `PropertySyntax::DockerComposeWithNulls` is selected
    /// with an empty map.
    ///
    /// Default: 268,435,456 (256 MiB of byte inspections)
    #[cfg_attr(
        feature = "serde_derived_types",
        serde(default = "default_max_total_property_interpolation_work")
    )]
    pub max_total_property_interpolation_work: usize,
    /// Maximum nesting depth.
    ///
    /// The parser counts nested sequences and mappings. Deserialization counts the
    /// sequences and mappings it enters, including those reached through aliases, and
    /// charges each ordinary newtype struct one level. Options add no depth.
    /// Either count above this limit fails with [`BudgetBreach::Depth`].
    ///
    /// When Serde buffers YAML, [`crate::Spanned`] resumes counting at the
    /// enclosing visitor's active depth. It counts ordinary newtypes and
    /// collections it enters while reading the wrapped value and map keys.
    /// A flattened field shares its parent mapping's level. A depth breach
    /// fails the document even if a later untagged variant matches.
    ///
    /// Adapters such as `erased-serde` that replace the YAML error type skip
    /// this additional replay check. The separate 128-wrapper limit still applies.
    ///
    /// This also raises the parser's block-collection nesting limit as needed.
    /// The separate [`Self::flow_nesting_limit`] remains an independent cap on
    /// flow collections.
    ///
    /// Default: 64
    pub max_depth: usize,
    /// Maximum allowed `!include` nesting depth.
    ///
    /// This limits how many nested included parsers may be active below the root
    /// document at once. A value of `0` disables includes entirely.
    ///
    /// Default: 24
    pub max_inclusion_depth: u32,
    /// Maximum number of YAML documents in the stream, including empty and null documents.
    ///
    /// Default: 1,024. Enforced by [`EnforcingPolicy::AllContent`] and
    /// [`EnforcingPolicy::PerDocumentCounting`]. Ignored by [`EnforcingPolicy::PerDocument`].
    pub max_documents: usize,
    /// Maximum number of *nodes* (SequenceStart/MappingStart/Scalar).
    ///
    /// Each node also counts toward [`Self::max_events`]. Collection ends and
    /// document boundaries count as events only, so the event limit can be
    /// reached first.
    ///
    /// Default: 1,000,000
    pub max_nodes: usize,
    /// Maximum total bytes of scalar contents plus explicit tag spellings.
    ///
    /// Default: 67,108,864 (64 MiB)
    pub max_total_scalar_bytes: usize,
    /// Maximum total bytes of comment contents.
    ///
    /// Comment text may be copied and retained for [`crate::Commented`] support, so this
    /// limit is enforced before deserialization stores comment text.
    ///
    /// Default: 67,108,864 (64 MiB)
    #[cfg_attr(
        feature = "serde_derived_types",
        serde(default = "default_max_total_comment_bytes")
    )]
    #[cfg(feature = "comments")]
    pub max_total_comment_bytes: usize,
    /// Maximum number of merge keys (`<<`) allowed across the stream when merge-key
    /// expansion is enabled.
    ///
    /// Default: 10,000
    pub max_merge_keys: usize,
    /// If `true`, enforce the alias/anchor heuristic.
    ///
    /// The heuristic flags inputs that use an excessive number of aliases
    /// relative to the number of defined anchors.
    ///
    /// Default: true
    pub enforce_alias_anchor_ratio: bool,
    /// Minimum number of aliases required before the alias/anchor ratio
    /// heuristic is evaluated. This avoids tiny-input false positives.
    ///
    /// Default: 100
    pub alias_anchor_min_aliases: usize,
    /// Multiplier used for the alias/anchor ratio heuristic. A breach occurs
    /// when `aliases > alias_anchor_ratio_multiplier * anchors` (after
    /// scanning), once [`Budget::alias_anchor_min_aliases`] is met.
    ///
    /// Default: 10
    pub alias_anchor_ratio_multiplier: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_reader_input_bytes: Some(256 * 1024 * 1024), // 256 Mb
            #[cfg(feature = "comments")]
            max_buffered_comment_events: default_max_buffered_comment_events(),
            simple_key_max_lookahead: DEFAULT_SIMPLE_KEY_MAX_LOOKAHEAD,
            flow_nesting_limit: DEFAULT_FLOW_NESTING_LIMIT,
            max_events: 1_000_000, // plenty for normal configs
            max_aliases: 50_000,   // liberal absolute cap
            max_anchors: 50_000,
            max_recorded_anchor_events: 1_000_000,
            max_recorded_anchor_bytes: 64 * 1024 * 1024,
            max_property_expansion_depth: DEFAULT_MAX_PROPERTY_EXPANSION_DEPTH,
            max_total_property_interpolation_work: DEFAULT_MAX_TOTAL_PROPERTY_INTERPOLATION_WORK,
            max_depth: 64, // protects stack/CPU
            max_inclusion_depth: 24,
            max_documents: 1_024, // doc separator storms
            max_nodes: 1_000_000, // sequences + maps + scalars
            max_total_scalar_bytes: DEFAULT_MAX_SCALAR_BYTES, // 64 MiB of scalar text
            #[cfg(feature = "comments")]
            max_total_comment_bytes: DEFAULT_MAX_TOTAL_COMMENT_BYTES, // 64 MiB of comment text
            max_merge_keys: 10_000, // generous cap for merge keys
            enforce_alias_anchor_ratio: true,
            alias_anchor_min_aliases: 100,
            alias_anchor_ratio_multiplier: 10,
        }
    }
}

impl Budget {
    pub(crate) fn parser_options(&self) -> granit_parser::Options {
        // Preserve the parser's baseline for smaller budgets. For larger budgets,
        // allow the first over-limit container through so callers receive
        // BudgetBreach::Depth rather than a parser error.
        let block_nesting_limit = granit_parser::Options::default()
            .block_nesting_limit
            .max(self.max_depth.saturating_add(1));

        granit_parser::options! {
            simple_key_max_lookahead: self.simple_key_max_lookahead,
            flow_nesting_limit: self.flow_nesting_limit,
            block_nesting_limit: block_nesting_limit,
            // Another dependency may enable upstream comments even when our feature is disabled.
            emit_comments: cfg!(feature = "comments"),
            #[cfg(feature = "comments")]
            max_buffered_comment_events: self.max_buffered_comment_events,
        }
    }
}

/// What tripped the budget (if anything).
#[non_exhaustive]
#[derive(Clone, Debug)]
#[cfg_attr(
    feature = "serde_derived_types",
    derive(serde::Serialize, serde::Deserialize)
)]
pub enum BudgetBreach {
    /// The total number of parser events exceeded [`Budget::max_events`].
    Events {
        /// Total events observed at the moment of the breach.
        events: usize,
    },

    /// The number of alias events (`*ref`) exceeded [`Budget::max_aliases`].
    Aliases {
        /// Total alias events observed at the moment of the breach.
        aliases: usize,
    },

    /// The number of distinct anchors defined exceeded [`Budget::max_anchors`].
    Anchors {
        /// Total distinct anchors observed at the moment of the breach.
        anchors: usize,
    },

    /// The nesting depth exceeded [`Budget::max_depth`].
    ///
    /// The parser counts nested `SequenceStart` and `MappingStart` events. Deserialization
    /// also charges each newtype struct one level, so a newtype-heavy type can breach
    /// this limit while the collection nesting stays within it.
    Depth {
        /// Maximum depth reached when the breach occurred.
        depth: usize,
    },

    /// The include nesting depth exceeded [`Budget::max_inclusion_depth`].
    InclusionDepth {
        /// Include nesting depth reached when the breach occurred.
        depth: u32,
    },

    /// The number of YAML documents exceeded [`Budget::max_documents`].
    Documents {
        /// Total documents observed at the moment of the breach.
        documents: usize,
    },

    /// The number of nodes exceeded [`Budget::max_nodes`].
    ///
    /// Nodes are `SequenceStart`, `MappingStart`, and `Scalar` events.
    Nodes {
        /// Total nodes observed at the moment of the breach.
        nodes: usize,
    },

    /// The cumulative size of scalar contents exceeded [`Budget::max_total_scalar_bytes`].
    ScalarBytes {
        /// Sum of `Scalar.value.len()` over all scalars seen so far.
        total_scalar_bytes: usize,
    },

    /// The cumulative size of comment contents exceeded [`Budget::max_total_comment_bytes`].
    #[cfg(feature = "comments")]
    CommentBytes {
        /// Sum of comment text lengths over all comments seen so far.
        total_comment_bytes: usize,
    },

    /// The number of merge keys (`<<`) exceeded [`Budget::max_merge_keys`].
    MergeKeys {
        /// Total merge keys observed at the moment of the breach.
        merge_keys: usize,
    },

    /// The ratio of aliases to defined anchors is excessive.
    ///
    /// Triggered when [`Budget::enforce_alias_anchor_ratio`] is true and
    /// `aliases > alias_anchor_ratio_multiplier × anchors` (after scanning),
    /// once `aliases >= alias_anchor_min_aliases` to avoid tiny-input
    /// false positives.
    AliasAnchorRatio {
        /// Total alias events seen.
        aliases: usize,
        /// Total distinct anchors defined (by id) in the input.
        anchors: usize,
    },

    /// Unbalanced structure: a closing event was encountered without a matching
    /// opening event (depth underflow). Indicates malformed or truncated input.
    SequenceUnbalanced,

    /// The total number of input bytes exceeded [`Budget::max_reader_input_bytes`].
    InputBytes {
        /// Total number of bytes consumed from the input when the breach occurred.
        input_bytes: usize,
    },

    /// Retained anchor event copies exceeded [`Budget::max_recorded_anchor_events`].
    RecordedAnchorEvents {
        /// Cumulative copies attempted at the moment of the breach.
        recorded_anchor_events: usize,
    },

    /// Owned payload copied into retained anchor events exceeded
    /// [`Budget::max_recorded_anchor_bytes`].
    RecordedAnchorBytes {
        /// Cumulative owned payload bytes attempted at the moment of the breach.
        recorded_anchor_bytes: usize,
    },

    /// Property operator text exceeded [`Budget::max_property_expansion_depth`].
    PropertyExpansionDepth {
        /// Nested expansion depth attempted at the moment of the breach.
        depth: usize,
        /// Configured maximum nested expansion depth.
        max_depth: usize,
    },

    /// Property interpolation exceeded
    /// [`Budget::max_total_property_interpolation_work`].
    PropertyInterpolationWork {
        /// Cumulative work attempted at the moment of the breach.
        work: usize,
        /// Configured maximum cumulative work.
        max_work: usize,
    },
}

/// Summary of the scan (even if no breach).
#[non_exhaustive]
#[derive(Clone, Debug, Default)]
#[cfg_attr(
    feature = "serde_derived_types",
    derive(serde::Serialize, serde::Deserialize)
)]
pub struct BudgetReport {
    /// `Some(..)` if a limit was exceeded; `None` if all budgets were respected.
    pub breached: Option<BudgetBreach>,

    /// Total number of parser events observed.
    pub events: usize,

    /// Total number of alias events (`*ref`).
    pub aliases: usize,

    /// Total number of distinct anchors that were defined (by id).
    pub anchors: usize,

    /// Cumulative number of event copies attempted for anchor retention.
    #[cfg_attr(feature = "serde_derived_types", serde(default))]
    pub recorded_anchor_events: usize,

    /// Cumulative owned string payload bytes attempted for retained anchor events.
    #[cfg_attr(feature = "serde_derived_types", serde(default))]
    pub recorded_anchor_bytes: usize,

    /// Document starts observed, including skipped documents and the first one
    /// over the limit. [`EnforcingPolicy::PerDocument`] leaves this at zero.
    pub documents: usize,

    /// Total number of nodes encountered (scalars + sequence starts + mapping starts).
    pub nodes: usize,

    /// Maximum collection nesting depth (sequences + mappings) the parser reached.
    ///
    /// Levels counted only during deserialization (newtype structs, alias expansion)
    /// are not included, but a depth breach they cause is still recorded in
    /// [`Self::breached`].
    pub max_depth: usize,

    /// Sum of bytes across all scalar values (`Scalar.value.len()`), saturating on overflow.
    pub total_scalar_bytes: usize,

    /// Sum of bytes across all comment values, saturating on overflow.
    #[cfg_attr(feature = "serde_derived_types", serde(default))]
    #[cfg(feature = "comments")]
    pub total_comment_bytes: usize,

    /// Total number of merge keys (`<<`) encountered while merge-key expansion was enabled.
    pub merge_keys: usize,
}

impl BudgetReport {
    fn reset(&mut self) {
        // Resets all fields except "breached" and document count.
        self.events = 0;
        self.aliases = 0;
        self.anchors = 0;
        self.recorded_anchor_events = 0;
        self.recorded_anchor_bytes = 0;
        self.nodes = 0;
        self.max_depth = 0;
        self.total_scalar_bytes = 0;
        #[cfg(feature = "comments")]
        {
            self.total_comment_bytes = 0;
        }
        self.merge_keys = 0;
    }
}

/// Scope over which YAML budget counters are enforced.
///
/// [`Options::budget_scope`](crate::Options::budget_scope) selects the policy for
/// multi-document input. Single-document APIs always use [`Self::AllContent`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(
    feature = "serde_derived_types",
    derive(serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "serde_derived_types", serde(rename_all = "snake_case"))]
pub enum EnforcingPolicy {
    /// Apply one set of counters to the complete input stream.
    #[default]
    AllContent,
    /// Reset counters such as nodes, events and scalar bytes for each document.
    /// [`Budget::max_documents`] is ignored. Reader input bytes and property
    /// interpolation work remain cumulative across the stream.
    PerDocument,
    /// Like [`Self::PerDocument`], but count document starts across the stream
    /// and enforce [`Budget::max_documents`], including empty and null documents.
    PerDocumentCounting,
}

impl EnforcingPolicy {
    fn resets_per_document(self) -> bool {
        matches!(self, Self::PerDocument | Self::PerDocumentCounting)
    }

    /// Preserve unbounded document counts for existing reader iterators.
    pub(crate) fn for_reader_iterator(self) -> Self {
        match self {
            Self::AllContent | Self::PerDocument => Self::PerDocument,
            Self::PerDocumentCounting => Self::PerDocumentCounting,
        }
    }
}

/// Stateful helper that enforces a [`Budget`] while consuming a stream of [`Event`]s.
#[derive(Debug)]
pub(crate) struct BudgetEnforcer {
    budget: Budget,
    report: BudgetReport,
    depth: usize,
    defined_anchors: HashSet<usize>,
    containers: SmallVec<[ContainerState; 64]>,
    /// A raw alias has been charged but has not yet supplied its mapping key or value.
    pending_alias: bool,
    scope: EnforcingPolicy,
    merge_keys: MergeKeyPolicy,
}

#[derive(Clone, Copy, Debug)]
enum ContainerState {
    Sequence {
        from_mapping_value: bool,
    },
    Mapping {
        expecting_key: bool,
        from_mapping_value: bool,
    },
}

#[derive(Clone, Copy)]
enum ContainerKind {
    Sequence,
    Mapping,
}

fn tag_display_len(tag: Option<&Tag>) -> usize {
    tag.map_or(0, |tag| {
        let (handle, suffix) = tag.parts();
        handle.len().saturating_add(suffix.len())
    })
}

impl BudgetEnforcer {
    /// Create a new enforcer for the provided `budget`.
    pub(crate) fn new(budget: Budget, scope: EnforcingPolicy, merge_keys: MergeKeyPolicy) -> Self {
        Self {
            budget,
            report: BudgetReport::default(),
            depth: 0,
            defined_anchors: HashSet::new(),
            containers: SmallVec::new(),
            pending_alias: false,
            scope,
            merge_keys,
        }
    }

    /// Observe a parser [`Event`], updating the internal counters.
    ///
    /// Returns `Err(BudgetBreach)` as soon as a limit is exceeded.
    pub fn observe(&mut self, ev: &Event) -> Result<(), BudgetBreach> {
        self.observe_event(|enforcer| enforcer.observe_inner(ev))
    }

    /// Charge a replayed node without counting its anchor definition again.
    ///
    /// Replay preserves the existing scalar accounting: ordinary tags have already
    /// been charged at their definition, while an explicit merge tag participates
    /// in both merge-key recognition and scalar-byte accounting on every replay.
    pub(crate) fn observe_replay(&mut self, ev: &Ev<'_>) -> Result<(), Error> {
        // The replayed node itself advances the parent, including merge-key checks.
        self.pending_alias = false;
        let result = match ev {
            Ev::Scalar {
                value, tag, style, ..
            } => self.observe_event(|enforcer| {
                let explicit_merge = *tag == SfTag::Merge;
                let tag_bytes = if explicit_merge {
                    "tag:yaml.org,2002:merge".len()
                } else {
                    0
                };
                enforcer.observe_scalar(value, 0, tag_bytes, explicit_merge || style.is_plain())
            }),
            Ev::SeqStart { .. } => self
                .observe_event(|enforcer| enforcer.enter_container(0, 0, ContainerKind::Sequence)),
            Ev::SeqEnd { .. } => {
                self.observe_event(|enforcer| enforcer.leave_container(ContainerKind::Sequence))
            }
            Ev::MapStart { .. } => self
                .observe_event(|enforcer| enforcer.enter_container(0, 0, ContainerKind::Mapping)),
            Ev::MapEnd { .. } => {
                self.observe_event(|enforcer| enforcer.leave_container(ContainerKind::Mapping))
            }
            // The alias reference was charged when it was read. Its recursive
            // placeholder still occupies a scalar node and advances mapping state.
            Ev::RecursiveAlias { .. } => {
                self.observe_event(|enforcer| enforcer.observe_scalar("", 0, 0, true))
            }
            Ev::Taken { location } => {
                return Err(Error::unexpected("consumed event").with_location(*location));
            }
        };
        result.map_err(budget_error)
    }

    fn observe_event(
        &mut self,
        observe: impl FnOnce(&mut Self) -> Result<(), BudgetBreach>,
    ) -> Result<(), BudgetBreach> {
        if let Some(breach) = self.report.breached.as_ref() {
            return Err(breach.clone());
        }
        let result = self.bump_events().and_then(|()| observe(self));
        self.remember_breach(&result);
        result
    }

    fn bump_events(&mut self) -> Result<(), BudgetBreach> {
        self.report.events += 1;
        if self.report.events > self.budget.max_events {
            return Err(BudgetBreach::Events {
                events: self.report.events,
            });
        }
        Ok(())
    }

    fn observe_inner(&mut self, ev: &Event) -> Result<(), BudgetBreach> {
        // Replay always precedes the next raw event. If replay never started,
        // the alias itself occupies one slot, even in recovery or weak recursion.
        if self.pending_alias {
            self.pending_alias = false;
            if let Some(ContainerState::Mapping { expecting_key, .. }) = self.containers.last_mut()
            {
                *expecting_key = !*expecting_key;
            }
        }

        match ev {
            Event::Scalar {
                value,
                style,
                anchor_id,
                tag: tag_opt,
                ..
            } => {
                self.observe_scalar(
                    value,
                    *anchor_id,
                    tag_display_len(tag_opt.as_deref()),
                    tag_opt.as_deref().is_some_and(is_yaml_merge_tag)
                        || tag_opt.is_none() && style.is_plain(),
                )?;
            }
            Event::MappingStart {
                anchor_id,
                tag: tag_opt,
                ..
            } => {
                self.enter_container(
                    *anchor_id,
                    tag_display_len(tag_opt.as_deref()),
                    ContainerKind::Mapping,
                )?;
            }
            Event::MappingEnd { .. } => {
                self.leave_container(ContainerKind::Mapping)?;
            }
            Event::SequenceStart {
                anchor_id,
                tag: tag_opt,
                ..
            } => {
                self.enter_container(
                    *anchor_id,
                    tag_display_len(tag_opt.as_deref()),
                    ContainerKind::Sequence,
                )?;
            }
            Event::SequenceEnd { .. } => {
                self.leave_container(ContainerKind::Sequence)?;
            }
            Event::Alias { .. } => {
                self.bump_aliases()?;
                self.pending_alias = true;
            }
            Event::DocumentStart { .. } => {
                if self.scope.resets_per_document() {
                    self.finalize_document()?;
                    self.report.reset();
                    self.defined_anchors.clear();
                }
                // Recovery may abandon open collections. Even a whole-input budget
                // starts each root at depth zero and retains its previous peak.
                self.depth = 0;
                self.containers.clear();
                if self.scope != EnforcingPolicy::PerDocument {
                    self.report.documents = self.report.documents.saturating_add(1);
                    if self.report.documents > self.budget.max_documents {
                        return Err(BudgetBreach::Documents {
                            documents: self.report.documents,
                        });
                    }
                }
            }
            #[cfg(feature = "comments")]
            Event::Comment { value: text, .. } => {
                self.report.total_comment_bytes =
                    self.report.total_comment_bytes.saturating_add(text.len());
                if self.report.total_comment_bytes > self.budget.max_total_comment_bytes {
                    return Err(BudgetBreach::CommentBytes {
                        total_comment_bytes: self.report.total_comment_bytes,
                    });
                }
            }
            _ => {}
        }

        Ok(())
    }

    /// Charge an alias expanded while collecting an include fragment. Its events
    /// enter the parser stream later, so it occupies no slot in the current mapping.
    #[cfg(any(feature = "include", test))]
    pub(crate) fn observe_alias_reference(&mut self) -> Result<(), BudgetBreach> {
        self.observe_event(Self::bump_aliases)
    }

    /// Return the nesting depth to restore if a replay is abandoned.
    pub(crate) fn container_depth(&self) -> usize {
        self.containers.len()
    }

    /// Discard open replay containers without refunding work or charging synthetic ends.
    pub(crate) fn abandon_replay(&mut self, depth: usize) {
        let Some(&root) = self.containers.get(depth) else {
            // Scalars and completed replays have advanced their parent. If replay
            // never started, the next raw event will settle the pending alias.
            return;
        };
        self.containers.truncate(depth);
        self.depth = depth;

        // Only the outermost replay container can complete a raw mapping value.
        // For a replayed key, entering the container already advanced the parent.
        let from_mapping_value = match root {
            ContainerState::Sequence { from_mapping_value }
            | ContainerState::Mapping {
                from_mapping_value, ..
            } => from_mapping_value,
        };
        if from_mapping_value {
            self.finish_value();
        }
    }

    /// Charge one event clone that is about to be retained in an anchor buffer.
    pub(crate) fn observe_recorded_anchor_event(
        &mut self,
        owned_bytes: usize,
    ) -> Result<(), BudgetBreach> {
        if let Some(breach) = self.report.breached.as_ref() {
            return Err(breach.clone());
        }
        let result = self.observe_recorded_anchor_event_inner(owned_bytes);
        self.remember_breach(&result);
        result
    }

    fn observe_recorded_anchor_event_inner(
        &mut self,
        owned_bytes: usize,
    ) -> Result<(), BudgetBreach> {
        self.report.recorded_anchor_events = self.report.recorded_anchor_events.saturating_add(1);
        if self.report.recorded_anchor_events > self.budget.max_recorded_anchor_events {
            return Err(BudgetBreach::RecordedAnchorEvents {
                recorded_anchor_events: self.report.recorded_anchor_events,
            });
        }

        self.report.recorded_anchor_bytes = self
            .report
            .recorded_anchor_bytes
            .saturating_add(owned_bytes);
        if self.report.recorded_anchor_bytes > self.budget.max_recorded_anchor_bytes {
            return Err(BudgetBreach::RecordedAnchorBytes {
                recorded_anchor_bytes: self.report.recorded_anchor_bytes,
            });
        }

        Ok(())
    }

    fn remember_breach<T>(&mut self, result: &Result<T, BudgetBreach>) {
        if self.report.breached.is_none()
            && let Err(breach) = result
        {
            self.report.breached = Some(breach.clone());
        }
    }

    /// Whether further events would return a breach already recorded for this stream.
    pub(crate) fn has_breached(&self) -> bool {
        self.report.breached.is_some()
    }

    /// Record a breach detected by a deserialization stage that shares this budget.
    pub(crate) fn record_external_breach(&mut self, breach: BudgetBreach) {
        if self.report.breached.is_none() {
            self.report.breached = Some(breach);
        }
    }

    fn bump_aliases(&mut self) -> Result<(), BudgetBreach> {
        self.report.aliases += 1;
        if self.report.aliases > self.budget.max_aliases {
            return Err(BudgetBreach::Aliases {
                aliases: self.report.aliases,
            });
        }
        Ok(())
    }

    fn bump_nodes(&mut self) -> Result<(), BudgetBreach> {
        self.report.nodes += 1;
        if self.report.nodes > self.budget.max_nodes {
            return Err(BudgetBreach::Nodes {
                nodes: self.report.nodes,
            });
        }
        Ok(())
    }

    fn bump_total_scalar_bytes(&mut self, bytes: usize) -> Result<(), BudgetBreach> {
        self.report.total_scalar_bytes = self.report.total_scalar_bytes.saturating_add(bytes);
        if self.report.total_scalar_bytes > self.budget.max_total_scalar_bytes {
            return Err(BudgetBreach::ScalarBytes {
                total_scalar_bytes: self.report.total_scalar_bytes,
            });
        }
        Ok(())
    }

    // Track structural nesting before a mapping or sequence is pushed.
    fn enter_depth(&mut self) -> Result<(), BudgetBreach> {
        self.depth = self.depth.saturating_add(1);
        if self.depth > self.report.max_depth {
            self.report.max_depth = self.depth;
        }
        if self.report.max_depth > self.budget.max_depth {
            return Err(BudgetBreach::Depth {
                depth: self.report.max_depth,
            });
        }
        Ok(())
    }

    // Apply all shared accounting for a mapping or sequence start event.
    fn enter_container(
        &mut self,
        anchor_id: usize,
        tag_bytes: usize,
        kind: ContainerKind,
    ) -> Result<(), BudgetBreach> {
        self.bump_nodes()?;
        self.enter_depth()?;
        self.bump_total_scalar_bytes(tag_bytes)?;
        let from_mapping_value = self.entering_container();
        self.containers.push(match kind {
            ContainerKind::Sequence => ContainerState::Sequence { from_mapping_value },
            ContainerKind::Mapping => ContainerState::Mapping {
                expecting_key: true,
                from_mapping_value,
            },
        });
        self.record_anchor(anchor_id)
    }

    fn record_anchor(&mut self, anchor_id: usize) -> Result<(), BudgetBreach> {
        if anchor_id != 0 && self.defined_anchors.insert(anchor_id) {
            let count = self.defined_anchors.len();
            if count > self.budget.max_anchors {
                self.report.anchors = count;
                return Err(BudgetBreach::Anchors { anchors: count });
            }
        }
        self.report.anchors = self.defined_anchors.len();
        Ok(())
    }

    fn observe_scalar(
        &mut self,
        value: &str,
        anchor_id: usize,
        tag_bytes: usize,
        can_be_merge_key: bool,
    ) -> Result<(), BudgetBreach> {
        self.bump_nodes()?;
        self.bump_total_scalar_bytes(value.len().saturating_add(tag_bytes))?;
        self.record_anchor(anchor_id)?;
        if let Some(ContainerState::Mapping { expecting_key, .. }) = self.containers.last_mut() {
            if *expecting_key {
                if matches!(self.merge_keys, MergeKeyPolicy::Merge)
                    && value == "<<"
                    && can_be_merge_key
                {
                    self.report.merge_keys += 1;
                    if self.report.merge_keys > self.budget.max_merge_keys {
                        return Err(BudgetBreach::MergeKeys {
                            merge_keys: self.report.merge_keys,
                        });
                    }
                }
                *expecting_key = false;
            } else {
                self.finish_value();
            }
        }
        Ok(())
    }

    fn entering_container(&mut self) -> bool {
        if let Some(ContainerState::Mapping { expecting_key, .. }) = self.containers.last_mut() {
            if *expecting_key {
                *expecting_key = false;
                false
            } else {
                true
            }
        } else {
            false
        }
    }

    // Pop the expected container and complete its parent mapping value if needed.
    fn leave_container(&mut self, expected: ContainerKind) -> Result<(), BudgetBreach> {
        self.depth = self
            .depth
            .checked_sub(1)
            .ok_or(BudgetBreach::SequenceUnbalanced)?;

        #[expect(
            clippy::manual_let_else,
            reason = "the equivalent or-pattern is harder to read"
        )]
        let from_mapping_value = match (expected, self.containers.pop()) {
            (ContainerKind::Sequence, Some(ContainerState::Sequence { from_mapping_value }))
            | (
                ContainerKind::Mapping,
                Some(ContainerState::Mapping {
                    from_mapping_value, ..
                }),
            ) => from_mapping_value,
            _ => return Err(BudgetBreach::SequenceUnbalanced),
        };

        if from_mapping_value {
            self.finish_value();
        }
        Ok(())
    }

    fn finish_value(&mut self) {
        if let Some(ContainerState::Mapping { expecting_key, .. }) = self.containers.last_mut() {
            *expecting_key = true;
        }
    }

    /// Consume the enforcer and return the accumulated [`BudgetReport`].
    ///
    /// This should be used after a breach has already been detected.
    pub fn into_report(mut self) -> BudgetReport {
        self.report.anchors = self.defined_anchors.len();
        self.report
    }

    /// Finalize the current document when limits are enforced per document.
    ///
    /// Unlike [`BudgetEnforcer::finalize`], this keeps the enforcer alive so it
    /// can be reset and reused for the next document in a stream.
    pub(crate) fn finalize_document(&mut self) -> Result<(), BudgetBreach> {
        if let Some(breach) = self.report.breached.as_ref() {
            return Err(breach.clone());
        }
        if self.scope.resets_per_document() {
            self.check_post_scan_heuristics()?;
        }
        Ok(())
    }

    fn check_post_scan_heuristics(&mut self) -> Result<(), BudgetBreach> {
        self.report.anchors = self.defined_anchors.len();

        if self.budget.enforce_alias_anchor_ratio
            && self.report.aliases >= self.budget.alias_anchor_min_aliases
            && (self.report.anchors == 0
                || self.report.aliases
                    > self
                        .budget
                        .alias_anchor_ratio_multiplier
                        .saturating_mul(self.report.anchors))
        {
            let breach = BudgetBreach::AliasAnchorRatio {
                aliases: self.report.aliases,
                anchors: self.report.anchors,
            };
            self.report.breached = Some(breach.clone());
            return Err(breach);
        }

        Ok(())
    }

    /// Finalize the enforcement, performing post-scan heuristics (like alias/anchor ratio).
    pub fn finalize(mut self) -> BudgetReport {
        if self.report.breached.is_none() {
            let _ = self.check_post_scan_heuristics();
        }
        self.report
    }
}

/// Check an input `&str` against the given `Budget`.
///
/// Parameters:
/// - `input`: YAML text (UTF-8). If you accept non-UTF-8, transcode before calling.
/// - `budget`: limits to enforce (see [`Budget`]).
///
/// Returns:
/// - `Ok(report)` — `report.breached.is_none()` means **within budget**.
///   If `report.breached.is_some()`, you should **reject** the input.
/// - `Err(ScanError)` — scanning (lexing/parsing) failed.
///
/// Note:
/// - This is **streaming** and does not allocate a DOM.
/// - Depth counts nested `SequenceStart` and `MappingStart`.
/// - Standalone budget checks do not receive [`Options`](crate::Options);
///   merge keys are counted as if merge expansion is enabled, preserving
///   historical behavior.
pub fn check_yaml_budget(
    input: &str,
    budget: Budget,
    scope: EnforcingPolicy,
) -> Result<BudgetReport, ScanError> {
    let parser_options = budget.parser_options();
    let parser = Parser::with_options(granit_parser::StrInput::new(input), parser_options);
    let mut enforcer = BudgetEnforcer::new(budget, scope, MergeKeyPolicy::Merge);

    for item in parser {
        let (ev, _span) = item?;
        if enforcer.observe(&ev).is_err() {
            return Ok(enforcer.into_report());
        }
    }

    Ok(enforcer.finalize())
}

/// Return `true` if the YAML **exceeds** any budget.
///
/// Parameters:
/// - `input`: YAML text (UTF-8).
/// - `budget`: limits to enforce.
///
/// Returns:
/// - `Ok(true)` if a budget was exceeded (reject).
/// - `Ok(false)` if within budget.
/// - `Err(ScanError)` on parser error.
///
/// This only scans the parser event stream; it does not deserialize a YAML value.
pub fn parse_yaml(input: &str, budget: Budget) -> Result<bool, ScanError> {
    let report = check_yaml_budget(input, budget, EnforcingPolicy::AllContent)?;
    Ok(report.breached.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Location;
    use granit_parser::ScalarStyle;
    use std::fmt::Write as _;

    fn replayed_scalar(value: &'static str, tag: SfTag, style: ScalarStyle) -> Ev<'static> {
        Ev::Scalar {
            value: value.into(),
            tag,
            raw_tag: Some("tag:example.com,2026:already-counted".into()),
            original_tag: None,
            style,
            anchor: 42,
            location: Location::UNKNOWN,
        }
    }

    #[test]
    fn replay_charges_nodes_without_redefining_anchors_or_recharging_ordinary_tags() {
        let budget = Budget {
            max_anchors: 0,
            max_total_scalar_bytes: 3,
            max_aliases: 1,
            ..Budget::default()
        };
        let mut enforcer =
            BudgetEnforcer::new(budget, EnforcingPolicy::AllContent, MergeKeyPolicy::Merge);
        enforcer.observe_alias_reference().unwrap();
        for event in [
            Ev::SeqStart {
                anchor: 42,
                tag: SfTag::Seq,
                raw_tag: Some("tag:yaml.org,2002:seq".into()),
                location: Location::UNKNOWN,
            },
            replayed_scalar("abc", SfTag::String, ScalarStyle::plain()),
            Ev::RecursiveAlias {
                anchor: 42,
                location: Location::UNKNOWN,
            },
            Ev::SeqEnd {
                location: Location::UNKNOWN,
            },
        ] {
            enforcer.observe_replay(&event).unwrap();
        }
        let report = enforcer.finalize();
        assert!(report.breached.is_none());
        assert_eq!(report.events, 5);
        assert_eq!(report.nodes, 3);
        assert_eq!(report.anchors, 0);
        assert_eq!(report.aliases, 1);
        assert_eq!(report.max_depth, 1);
        assert_eq!(report.total_scalar_bytes, 3);
    }

    #[test]
    fn replay_preserves_explicit_merge_tags_and_quoted_ordinary_keys() {
        let budget = Budget {
            max_merge_keys: 1,
            max_total_scalar_bytes: 4 + "tag:yaml.org,2002:merge".len(),
            ..Budget::default()
        };
        let mut enforcer =
            BudgetEnforcer::new(budget, EnforcingPolicy::AllContent, MergeKeyPolicy::Merge);
        for event in [
            Ev::MapStart {
                anchor: 42,
                tag: SfTag::None,
                raw_tag: None,
                location: Location::UNKNOWN,
            },
            replayed_scalar("<<", SfTag::Merge, ScalarStyle::single_quoted()),
            Ev::SeqStart {
                anchor: 0,
                tag: SfTag::None,
                raw_tag: None,
                location: Location::UNKNOWN,
            },
            Ev::SeqEnd {
                location: Location::UNKNOWN,
            },
            replayed_scalar("<<", SfTag::None, ScalarStyle::single_quoted()),
            replayed_scalar("", SfTag::None, ScalarStyle::plain()),
            Ev::MapEnd {
                location: Location::UNKNOWN,
            },
        ] {
            enforcer.observe_replay(&event).unwrap();
        }
        let report = enforcer.finalize();
        assert!(report.breached.is_none());
        assert_eq!(report.merge_keys, 1);
        assert_eq!(
            report.total_scalar_bytes,
            4 + "tag:yaml.org,2002:merge".len()
        );
        assert_eq!(report.max_depth, 2);
    }

    #[test]
    fn replay_preserves_first_breach_and_rejects_consumed_events_without_charging() {
        let budget = Budget {
            max_nodes: 0,
            ..Budget::default()
        };
        let mut enforcer =
            BudgetEnforcer::new(budget, EnforcingPolicy::AllContent, MergeKeyPolicy::Merge);
        for _ in 0..2 {
            assert!(matches!(
                enforcer.observe_replay(&replayed_scalar("abc", SfTag::None, ScalarStyle::plain())),
                Err(Error::Budget {
                    breach: BudgetBreach::Nodes { nodes: 1 },
                    ..
                })
            ));
        }
        let location = Location::new(3, 5);
        assert!(matches!(
            enforcer.observe_replay(&Ev::Taken { location }),
            Err(Error::Unexpected { location: actual, .. }) if actual == location
        ));
        let report = enforcer.finalize();
        assert!(matches!(
            report.breached,
            Some(BudgetBreach::Nodes { nodes: 1 })
        ));
        assert_eq!(report.events, 1);
        assert_eq!(report.nodes, 1);
    }

    #[test]
    fn tiny_yaml_ok() {
        let b = Budget::default();
        let y = "a: [1, 2, 3]\n";
        let r = check_yaml_budget(y, b, EnforcingPolicy::AllContent).unwrap();
        assert!(r.breached.is_none());
        assert_eq!(r.documents, 1);
        assert!(r.nodes > 0);
    }

    #[test]
    fn alias_bomb_trips_alias_limit() {
        // A toy alias-bomb-ish input (not huge, just to exercise the check).
        let y = r#"root: &A [1, 2]
a: *A
b: *A
c: *A
d: *A
e: *A
"#;

        let b = Budget {
            max_aliases: 3, // set a tiny limit for the test
            ..Default::default()
        };

        let rep = check_yaml_budget(y, b, EnforcingPolicy::AllContent).unwrap();
        assert!(matches!(rep.breached, Some(BudgetBreach::Aliases { .. })));
    }

    #[test]
    fn finalization_preserves_an_immediate_breach() {
        let budget = Budget {
            max_aliases: 0,
            alias_anchor_min_aliases: 1,
            ..Default::default()
        };
        let mut enforcer =
            BudgetEnforcer::new(budget, EnforcingPolicy::AllContent, MergeKeyPolicy::Merge);

        let breach = enforcer.observe_alias_reference().unwrap_err();
        assert!(matches!(breach, BudgetBreach::Aliases { aliases: 1 }));

        let report = enforcer.finalize();
        assert!(matches!(
            report.breached,
            Some(BudgetBreach::Aliases { aliases: 1 })
        ));
    }

    #[test]
    fn deep_nesting_trips_depth() {
        let mut y = String::new();
        // Keep nesting below saphyr's internal recursion ceiling to ensure
        // the budget check, not the parser, trips first.
        for _ in 0..200 {
            y.push('[');
        }
        for _ in 0..200 {
            y.push(']');
        }

        let b = Budget {
            max_depth: 150,
            ..Default::default()
        };

        let rep = check_yaml_budget(&y, b, EnforcingPolicy::AllContent).unwrap();
        assert!(matches!(rep.breached, Some(BudgetBreach::Depth { .. })));
    }

    #[test]
    fn default_node_limit_allows_one_million_nodes() {
        let mut enforcer = BudgetEnforcer::new(
            Budget::default(),
            EnforcingPolicy::AllContent,
            MergeKeyPolicy::Merge,
        );
        // Exercise the node counter independently of the event limit.
        enforcer.report.nodes = 999_999;
        enforcer.bump_nodes().unwrap();
        assert!(matches!(
            enforcer.bump_nodes(),
            Err(BudgetBreach::Nodes { nodes: 1_000_001 })
        ));
    }

    #[cfg(feature = "comments")]
    #[test]
    fn buffered_comment_limit_inherits_the_parser_default_unless_overridden() {
        let default = granit_parser::Options::default().max_buffered_comment_events;
        assert_eq!(Budget::default().max_buffered_comment_events, default);
        for options in [
            crate::Options::default(),
            crate::options! { budget: None },
            crate::options! { budget: crate::budget! { max_nodes: 10 } },
        ] {
            assert_eq!(
                options.parser_options().max_buffered_comment_events,
                default
            );
        }

        for limit in [0, 32, usize::MAX] {
            let options = crate::options! {
                budget: crate::budget! { max_buffered_comment_events: limit },
            };
            assert_eq!(options.parser_options().max_buffered_comment_events, limit);
        }
    }

    #[test]
    fn parser_block_nesting_limit_tracks_max_depth() {
        let parser_default = granit_parser::Options::default().block_nesting_limit;
        for max_depth in [0, 64, parser_default, parser_default + 1, usize::MAX] {
            let budget = Budget {
                max_depth,
                ..Default::default()
            };
            assert_eq!(
                budget.parser_options().block_nesting_limit,
                parser_default.max(max_depth.saturating_add(1))
            );
        }
    }

    #[test]
    fn anchors_limit_trips() {
        // Three distinct anchors defined on scalar nodes
        let y = "a: &A 1\nb: &B 2\nc: &C 3\n";
        let b = Budget {
            max_anchors: 2,
            ..Default::default()
        };
        let rep = check_yaml_budget(y, b, EnforcingPolicy::AllContent).unwrap();
        assert!(matches!(
            rep.breached,
            Some(BudgetBreach::Anchors { anchors: 3 })
        ));
    }

    #[test]
    fn merge_key_limit_trips() {
        let mut y = String::from("base: &B\n  k: 1\nitems:\n");
        for idx in 0..3 {
            let _ = writeln!(y, "  item{idx}:\n    <<: *B\n    extra: {idx}");
        }

        let b = Budget {
            max_merge_keys: 2,
            ..Default::default()
        };

        let rep = check_yaml_budget(&y, b, EnforcingPolicy::AllContent).unwrap();
        assert!(matches!(
            rep.breached,
            Some(BudgetBreach::MergeKeys { merge_keys }) if merge_keys == 3
        ));
        assert_eq!(rep.merge_keys, 3);
    }

    #[test]
    fn explicit_merge_tag_counts_against_merge_key_limit() {
        let yaml = "root:\n  !!merge <<: { key: value }\n";
        let budget = Budget {
            max_merge_keys: 0,
            ..Default::default()
        };

        let report = check_yaml_budget(yaml, budget, EnforcingPolicy::AllContent).unwrap();

        assert!(matches!(
            report.breached,
            Some(BudgetBreach::MergeKeys { merge_keys: 1 })
        ));
        assert_eq!(report.merge_keys, 1);
    }

    #[test]
    fn merge_key_limit_is_ignored_when_policy_is_as_ordinary() {
        let y = "base: &B\n  k: 1\nroot:\n  <<: *B\n";
        let budget = Budget {
            max_merge_keys: 0,
            ..Default::default()
        };
        let mut enforcer = BudgetEnforcer::new(
            budget,
            EnforcingPolicy::AllContent,
            MergeKeyPolicy::AsOrdinary,
        );

        for item in Parser::new_from_str(y) {
            let (event, _span) = item.unwrap();
            enforcer.observe(&event).unwrap();
        }

        let report = enforcer.finalize();
        assert!(report.breached.is_none());
        assert_eq!(report.merge_keys, 0);
    }

    #[test]
    fn alias_anchor_ratio_trips_when_excessive() {
        let yaml = "root: &A [1]\na: *A\nb: *A\nc: *A\n";

        let budget = Budget {
            alias_anchor_min_aliases: 1,
            alias_anchor_ratio_multiplier: 2,
            ..Default::default()
        };

        let report = check_yaml_budget(yaml, budget, EnforcingPolicy::AllContent).unwrap();
        assert!(matches!(
            report.breached,
            Some(BudgetBreach::AliasAnchorRatio {
                aliases: 3,
                anchors: 1
            })
        ));
        assert_eq!(report.aliases, 3);
        assert_eq!(report.anchors, 1);
    }

    #[test]
    fn recovered_documents_do_not_inherit_an_unclosed_mapping() {
        use granit_parser::StructureStyle;

        let budget = Budget {
            max_depth: 1,
            max_merge_keys: 0,
            ..Budget::default()
        };
        let mut enforcer =
            BudgetEnforcer::new(budget, EnforcingPolicy::PerDocument, MergeKeyPolicy::Merge);
        for event in [
            Event::document_start(true, None),
            Event::mapping_start(StructureStyle::Block, 0, None),
            // Recovery abandons this mapping without emitting a matching end event.
            Event::document_start(true, None),
            Event::new_scalar("<<".into(), ScalarStyle::plain(), 0, None),
            Event::document_end(),
            Event::document_start(true, None),
            Event::sequence_start(StructureStyle::Flow, 0, None),
            Event::sequence_end(),
            Event::document_end(),
        ] {
            enforcer.observe(&event).unwrap();
        }
        assert_eq!(enforcer.finalize().max_depth, 1);
    }

    #[test]
    fn per_document_alias_anchor_ratio_is_checked_before_reset() {
        let yaml = concat!(
            "---\n",
            "root: &A [1]\n",
            "a: *A\n",
            "b: *A\n",
            "c: *A\n",
            "---\n",
            "root: &B [2]\n",
        );
        let budget = Budget {
            alias_anchor_min_aliases: 1,
            alias_anchor_ratio_multiplier: 2,
            ..Default::default()
        };

        let report = check_yaml_budget(yaml, budget, EnforcingPolicy::PerDocument).unwrap();

        assert!(matches!(
            report.breached,
            Some(BudgetBreach::AliasAnchorRatio {
                aliases: 3,
                anchors: 1
            })
        ));
    }

    #[test]
    fn alias_anchor_ratio_respects_minimum_alias_threshold() {
        let yaml = "root: &A [1]\na: *A\nb: *A\nc: *A\n";

        let budget = Budget {
            alias_anchor_min_aliases: 5,
            alias_anchor_ratio_multiplier: 1,
            ..Default::default()
        };

        let report = check_yaml_budget(yaml, budget, EnforcingPolicy::AllContent).unwrap();
        assert!(report.breached.is_none());
        assert_eq!(report.aliases, 3);
        assert_eq!(report.anchors, 1);
    }

    #[test]
    fn alias_anchor_ratio_multiplier_overflow_does_not_panic() {
        let budget = Budget {
            alias_anchor_min_aliases: 1,
            alias_anchor_ratio_multiplier: usize::MAX,
            ..Default::default()
        };
        let mut enforcer =
            BudgetEnforcer::new(budget, EnforcingPolicy::AllContent, MergeKeyPolicy::Merge);
        enforcer.report.aliases = usize::MAX;
        enforcer.defined_anchors.insert(1);
        enforcer.defined_anchors.insert(2);

        let report = enforcer.finalize();

        assert!(report.breached.is_none());
        assert_eq!(report.aliases, usize::MAX);
        assert_eq!(report.anchors, 2);
    }

    #[test]
    fn budget_default_sets_specialized_limits() {
        let budget = Budget::default();

        assert_eq!(budget.max_inclusion_depth, 24);
        assert_eq!(budget.max_property_expansion_depth, 64);
        assert_eq!(
            budget.max_total_property_interpolation_work,
            256 * 1024 * 1024
        );
    }

    #[test]
    fn scalar_budget_counts_tag_bytes() {
        let yaml = "root: !!str tagged\n";
        let budget = Budget {
            max_total_scalar_bytes: 14,
            ..Default::default()
        };

        let report = check_yaml_budget(yaml, budget, EnforcingPolicy::AllContent).unwrap();
        assert!(matches!(
            report.breached,
            Some(BudgetBreach::ScalarBytes {
                total_scalar_bytes
            }) if total_scalar_bytes > 14
        ));
    }

    #[test]
    fn scalar_budget_counts_container_tag_bytes() {
        for yaml in ["root: !!seq [a]\n", "root: !!map {a: b}\n"] {
            let budget = Budget {
                max_total_scalar_bytes: 24,
                ..Default::default()
            };

            let report = check_yaml_budget(yaml, budget, EnforcingPolicy::AllContent).unwrap();
            assert!(
                matches!(
                    report.breached,
                    Some(BudgetBreach::ScalarBytes {
                        total_scalar_bytes
                    }) if total_scalar_bytes > 24
                ),
                "yaml: {yaml:?}, report: {report:?}"
            );
        }
    }

    #[test]
    fn tag_display_len_matches_display_without_allocating() {
        for tag in [
            Tag::with_original_handle("tag:yaml.org,2002:", "str", "!!"),
            Tag::with_original_handle("!", "local", "!"),
            Tag::with_original_handle("", "tag:example.com,2000:thing", ""),
        ] {
            assert_eq!(tag_display_len(Some(&tag)), tag.to_string().len());
        }
    }

    #[test]
    #[cfg(feature = "comments")]
    fn comment_budget_counts_comment_bytes() {
        let yaml = "#abcdef\nroot: ok\n";
        let budget = Budget {
            max_total_comment_bytes: 5,
            ..Default::default()
        };

        let report = check_yaml_budget(yaml, budget, EnforcingPolicy::AllContent).unwrap();
        assert!(matches!(
            report.breached,
            Some(BudgetBreach::CommentBytes {
                total_comment_bytes
            }) if total_comment_bytes > 5
        ));
        assert_eq!(report.total_scalar_bytes, 0);
    }
}
