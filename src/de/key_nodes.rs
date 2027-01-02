use std::borrow::Cow;
use std::collections::{BinaryHeap, HashSet};
use std::mem;

use granit_parser::ScalarStyle;

use super::cfg::Cfg;
use super::deserializer::YamlDeserializer;
use super::error::Error;
#[cfg(feature = "properties")]
use super::events::PropertyInterpolation;
use super::events::{
    Ev, Events, NodeOrigin, RecordedEvents, ReplayEvents, attach_alias_locations_if_missing,
    eof_with_loc, with_deferred_recursive_aliases,
};
use super::options::{DuplicateKeyPolicy, MergeKeyPolicy};
use super::tags::SfTag;
use crate::location::Location;
use crate::parse_scalars::{
    NumericSyntax, is_null_spelling, parse_int_signed, parse_int_unsigned, scalar_is_null,
    yaml_trim,
};
use crate::tag::{local_enum_variant_name, simple_enum_variant_name};

pub(super) fn simple_tagged_enum_name(
    raw_tag: &Option<Cow<'_, str>>,
    tag: &SfTag,
) -> Option<String> {
    if !matches!(tag, SfTag::Other) {
        return None;
    }

    simple_enum_variant_name(raw_tag.as_deref()?).map(ToOwned::to_owned)
}

/// Select a matching local enum variant before applying built-in YAML tag semantics.
///
/// `raw_tag` is the parser-resolved tag identity, `tag` its YAML classification,
/// and `variants` the target enum's accepted names. Returns a matching local
/// selector, or the existing custom-tag fallback used for mismatch diagnostics.
pub(super) fn tagged_enum_variant_name(
    raw_tag: &Option<Cow<'_, str>>,
    tag: &SfTag,
    variants: &[&str],
) -> Option<String> {
    if let Some(name) = raw_tag.as_deref().and_then(local_enum_variant_name)
        && variants.contains(&name)
    {
        return Some(name.to_owned());
    }
    simple_tagged_enum_name(raw_tag, tag)
}

/// Canonical tag identity used by [`KeyFingerprint`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum CanonicalKeyTag<'a> {
    /// A tag whose meaning is represented by `SfTag`.
    Semantic(SfTag),
    /// A custom tag, stored in its parser-resolved spelling.
    Custom(Cow<'a, str>),
}

/// Canonical fingerprint of a YAML node for duplicate-key detection.
///
/// `Ord` is only used to put mapping entries into a canonical order; the order itself carries
/// no meaning.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub(super) enum KeyFingerprint<'a> {
    /// A buffered recursive reference retains its anchor identity.
    RecursiveAlias { anchor: usize },
    /// Parsed integer identity, independent of spelling. Zero is never negative.
    Integer { negative: bool, magnitude: u128 },
    /// A resolved YAML null, independent of spelling.
    Null,
    /// A null spelling compared as text under `null_as_string`. Serde may still infer null.
    NullLikeString(Cow<'a, str>),
    /// Scalar fingerprint (value plus tag identity).
    Scalar {
        value: Cow<'a, str>,
        tag: CanonicalKeyTag<'a>,
    },
    /// Sequence fingerprint (root tag plus ordered fingerprints of children).
    Sequence {
        tag: CanonicalKeyTag<'a>,
        elements: Vec<KeyFingerprint<'a>>,
    },
    /// Mapping fingerprint (root tag plus ordered `(key, value)` fingerprints).
    Mapping {
        tag: CanonicalKeyTag<'a>,
        entries: Vec<(KeyFingerprint<'a>, KeyFingerprint<'a>)>,
    },
    /// Should not be used, arises after taking the value away
    #[default]
    Default,
}

impl KeyFingerprint<'_> {
    /// Whether equal YAML keys can deserialize as different keys in the target map.
    pub(super) fn requires_last_wins_buffering(&self) -> bool {
        match self {
            Self::Integer { .. } | Self::Null | Self::NullLikeString(_) => true,
            Self::Sequence { elements, .. } => {
                elements.iter().any(Self::requires_last_wins_buffering)
            }
            Self::Mapping { entries, .. } => entries.iter().any(|(key, value)| {
                key.requires_last_wins_buffering() || value.requires_last_wins_buffering()
            }),
            Self::Scalar { .. } | Self::RecursiveAlias { .. } | Self::Default => false,
        }
    }
}

fn canonical_node_key_tag<'a>(
    tag: SfTag,
    raw_tag: &Option<Cow<'a, str>>,
    implicit_tag: SfTag,
) -> CanonicalKeyTag<'a> {
    // Resolved local tags have identities distinct from global YAML type tags.
    // Preserve them at every depth: the node may become an enum selector inside
    // a newtype, option, tuple, or another enum's payload. Key comparison runs
    // before Serde reveals those nested target types.
    if let Some(raw_tag) = raw_tag
        && (tag == SfTag::Other || local_enum_variant_name(raw_tag).is_some())
    {
        return CanonicalKeyTag::Custom(raw_tag.clone());
    }

    let tag = if matches!(tag, SfTag::None | SfTag::NonSpecific) {
        implicit_tag
    } else if implicit_tag == SfTag::String && tag.can_parse_into_string() {
        SfTag::String
    } else {
        tag
    };
    CanonicalKeyTag::Semantic(tag)
}

pub(super) fn canonical_scalar_key_tag<'a>(
    tag: SfTag,
    raw_tag: &Option<Cow<'a, str>>,
) -> CanonicalKeyTag<'a> {
    canonical_node_key_tag(tag, raw_tag, SfTag::String)
}

/// Return an integer identity when `value`, `tag`, and `style` describe an integer.
/// `syntax` controls legacy octal, digit separators, and radix prefixes. Return `None` when the
/// scalar is not a valid integer under those rules.
fn integer_key_fingerprint(
    value: &str,
    tag: SfTag,
    style: ScalarStyle,
    syntax: NumericSyntax,
) -> Option<KeyFingerprint<'static>> {
    if tag != SfTag::Int && !(tag == SfTag::None && style.is_plain()) {
        return None;
    }

    let value = yaml_trim(value);
    if !NumericSyntax::may_start_integer(value) {
        return None;
    }
    let (negative, magnitude) = if value.starts_with('-') {
        let parsed = parse_int_signed::<i128>(value, "i128", Location::UNKNOWN, syntax).ok()?;
        (parsed < 0, parsed.unsigned_abs())
    } else {
        let parsed = parse_int_unsigned::<u128>(value, "u128", Location::UNKNOWN, syntax).ok()?;
        (false, parsed)
    };
    Some(KeyFingerprint::Integer {
        negative,
        magnitude,
    })
}

pub(super) fn is_empty_mapping_key_fingerprint(fingerprint: &KeyFingerprint<'_>) -> bool {
    matches!(
        fingerprint,
        KeyFingerprint::Mapping {
            tag: CanonicalKeyTag::Semantic(SfTag::Map),
            entries,
        } if entries.is_empty()
    )
}

/// Captured mapping key used for comparison and replay.
///
/// Fields:
/// - `fingerprint`: canonical representation for duplicate detection.
/// - `events`: exact event slice that replays the node on demand.
/// - `location`: start location of the node (for diagnostics).
///
/// Comments are not part of `KeyNode`; callers that buffer a node and later
/// replay it must capture any relevant comment metadata alongside the node.
pub(super) enum KeyNode<'a> {
    Fingerprinted {
        fingerprint: KeyFingerprint<'a>,
        events: RecordedEvents<'a>,
        location: Location,
    },
    Scalar {
        events: RecordedEvents<'a>,
        location: Location,
    },
}

impl<'a> KeyNode<'a> {
    /// Check a captured struct field name before duplicate or merge filtering can discard it.
    pub(super) fn validate_field_name_tag(&self) -> Result<(), Error> {
        let events = match self {
            Self::Fingerprinted { events, .. } | Self::Scalar { events, .. } => events,
        };
        if let Some(Ev::Scalar {
            raw_tag: Some(raw_tag),
            original_tag,
            location,
            ..
        }) = events.first()
            && !matches!(raw_tag.as_ref(), "!" | "tag:yaml.org,2002:str")
        {
            let alias_reference_location = match events.origin(0) {
                NodeOrigin::Alias(location) => Some(location),
                NodeOrigin::Direct | NodeOrigin::Merge(_) => None,
            };
            return Err(attach_alias_locations_if_missing(
                Error::TaggedStructFieldName {
                    tag: original_tag
                        .as_deref()
                        .unwrap_or(raw_tag.as_ref())
                        .to_owned(),
                    location: *location,
                },
                alias_reference_location,
                *location,
            ));
        }
        Ok(())
    }

    /// Scalar text for duplicate-key diagnostics, including omitted string keys.
    pub(super) fn stringy_scalar_value(&self, null_as_string: bool) -> Option<&str> {
        match self.events() {
            [
                Ev::Scalar {
                    value, tag, style, ..
                },
            ] if tag.can_parse_into_string() => Some(if null_as_string && style.is_omitted() {
                ""
            } else {
                value
            }),
            _ => None,
        }
    }

    pub(super) fn fingerprint(&self) -> Cow<'_, KeyFingerprint<'a>> {
        match self {
            KeyNode::Fingerprinted { fingerprint, .. } => Cow::Borrowed(fingerprint),
            KeyNode::Scalar { events, .. } => {
                if let Some(Ev::Scalar {
                    tag,
                    raw_tag,
                    value,
                    ..
                }) = events.first()
                {
                    Cow::Owned(KeyFingerprint::Scalar {
                        tag: canonical_scalar_key_tag(*tag, raw_tag),
                        value: value.clone(),
                    })
                } else {
                    unreachable!()
                }
            }
        }
    }

    pub(super) fn events(&self) -> &[Ev<'a>] {
        match self {
            KeyNode::Fingerprinted { events, .. } | KeyNode::Scalar { events, .. } => events,
        }
    }

    pub(super) fn take_events(&mut self) -> RecordedEvents<'a> {
        match self {
            KeyNode::Fingerprinted { events, .. } | KeyNode::Scalar { events, .. } => {
                mem::take(events)
            }
        }
    }

    pub(super) fn take_fingerprint(&mut self) -> KeyFingerprint<'a> {
        match self {
            KeyNode::Fingerprinted { fingerprint, .. } => mem::take(fingerprint),
            KeyNode::Scalar { .. } => self.fingerprint().into_owned(),
        }
    }

    pub(super) fn location(&self) -> Location {
        let location = match self {
            KeyNode::Fingerprinted { location, .. } | KeyNode::Scalar { location, .. } => location,
        };
        *location
    }
}

/// `from_slice_multiple` pending key/value pair to be injected into the current mapping.
///
/// Produced by:
/// - Merge (`<<`) processing and by scanning the current mapping fields.
pub(super) struct PendingEntry<'a> {
    pub(super) key: KeyNode<'a>,
    pub(super) value: RecordedEvents<'a>,
    /// Where the key/value pair is referenced/used in YAML.
    ///
    /// For merge-derived entries, this is the `<<` entry location.
    pub(super) reference_location: Location,
    /// Comments that visually belong to this key/value field.
    ///
    /// For replayed entries these are comments captured at the use site while
    /// scanning the containing map. Definition-site comments inside an anchored
    /// mapping are not reconstructed from the recorded event buffer.
    pub(super) field_comments: Vec<Cow<'a, str>>,
    /// Same-line comments after the key/value separator.
    pub(super) value_separator_comments: Vec<Cow<'a, str>>,
    /// Comments immediately above the value node.
    pub(super) value_comments: Vec<Cow<'a, str>>,
}

/// Record one value in source order, retaining each event's origin for replay.
pub(super) fn capture_value_events<'a>(
    ev: &mut dyn Events<'a>,
) -> Result<RecordedEvents<'a>, Error> {
    enum Next {
        SequenceItem,
        MapKey,
        MapValue,
    }

    with_deferred_recursive_aliases(ev, |ev| {
        let mut events = RecordedEvents::new();
        let mut stack = smallvec::SmallVec::<[Next; 8]>::new();
        loop {
            // Filling lookahead can enter or leave an alias replay frame.
            let _ = ev.peek()?;
            let origin = ev.node_origin();
            let event = ev.next()?.ok_or_else(|| eof_with_loc(ev))?;
            let opened = match event {
                Ev::Scalar { .. } | Ev::RecursiveAlias { .. } => None,
                Ev::SeqStart { .. } => Some(Next::SequenceItem),
                Ev::MapStart { .. } => Some(Next::MapKey),
                Ev::SeqEnd { .. } if matches!(stack.pop(), Some(Next::SequenceItem)) => None,
                Ev::MapEnd { .. } if matches!(stack.pop(), Some(Next::MapKey)) => None,
                Ev::SeqEnd { location } | Ev::MapEnd { location } => {
                    return Err(Error::UnexpectedContainerEndWhileReadingKeyNode { location });
                }
                Ev::Taken { location } => {
                    return Err(Error::unexpected("consumed event").with_location(location));
                }
            };
            events.push(event, origin);
            if let Some(container) = opened {
                stack.push(container);
            } else {
                match stack.last_mut() {
                    Some(next @ Next::MapKey) => *next = Next::MapValue,
                    Some(next @ Next::MapValue) => *next = Next::MapKey,
                    Some(Next::SequenceItem) => {}
                    None => return Ok(events),
                }
            }
        }
    })
}

#[cfg(test)]
pub(super) fn capture_node<'a>(ev: &mut dyn Events<'a>) -> Result<KeyNode<'a>, Error> {
    capture_key_node(ev, &Cfg::from_options(&super::Options::default()))
}

/// Capture a mapping key and compute its fingerprint using the configured scalar rules.
pub(super) fn capture_key_node<'a>(
    ev: &mut dyn Events<'a>,
    cfg: &Cfg,
) -> Result<KeyNode<'a>, Error> {
    with_deferred_recursive_aliases(ev, |ev| capture_node_inner(ev, cfg))
}

/// Recursively capture `ev` with the same scalar rules at every depth.
/// Return the node or a structural error.
fn capture_node_inner<'a>(ev: &mut dyn Events<'a>, cfg: &Cfg) -> Result<KeyNode<'a>, Error> {
    // Fill live lookahead before capturing origin: pumping the next event can enter
    // or leave an alias-injection frame.
    let _ = ev.peek()?;
    let origin = ev.node_origin();
    let Some(event) = ev.next()? else {
        return Err(Error::eof().with_location(ev.last_location()));
    };

    match event {
        Ev::RecursiveAlias { anchor, location } => {
            let events = RecordedEvents::from_event(event, origin);
            Ok(KeyNode::Fingerprinted {
                fingerprint: KeyFingerprint::RecursiveAlias { anchor },
                events,
                location,
            })
        }
        Ev::Scalar {
            value,
            tag,
            raw_tag,
            original_tag,
            style,
            anchor,
            location,
        } => {
            // Keep the recorded event intact so typed keys still see the original node.
            let fingerprint = if cfg.null_as_string
                && is_null_spelling(&value)
                && canonical_scalar_key_tag(tag, &raw_tag)
                    == CanonicalKeyTag::Semantic(SfTag::String)
            {
                let text = if style.is_omitted() {
                    Cow::Borrowed("")
                } else {
                    value.clone()
                };
                Some(KeyFingerprint::NullLikeString(text))
            } else if matches!(tag, SfTag::None | SfTag::Null)
                && scalar_is_null(&tag, &value, &style)
            {
                Some(KeyFingerprint::Null)
            } else {
                integer_key_fingerprint(&value, tag, style, cfg.numeric_syntax())
            };
            let scalar_ev = Ev::Scalar {
                value,
                tag,
                raw_tag,
                original_tag,
                style,
                anchor,
                location,
            };
            let events = RecordedEvents::from_event(scalar_ev, origin);
            if let Some(fingerprint) = fingerprint {
                return Ok(KeyNode::Fingerprinted {
                    fingerprint,
                    events,
                    location,
                });
            }
            Ok(KeyNode::Scalar { events, location })
        }
        Ev::SeqStart {
            anchor,
            tag,
            raw_tag,
            location,
        } => {
            let fingerprint_tag = canonical_node_key_tag(tag, &raw_tag, SfTag::Seq);
            let mut events = RecordedEvents::from_event(
                Ev::SeqStart {
                    anchor,
                    tag,
                    raw_tag,
                    location,
                },
                origin,
            );
            let mut elements = Vec::new();
            loop {
                match ev.peek()? {
                    Some(Ev::SeqEnd { location: end_loc }) => {
                        let end_loc = *end_loc;
                        let end_origin = ev.node_origin();
                        let _ = ev.next()?;
                        events.push(Ev::SeqEnd { location: end_loc }, end_origin);
                        break;
                    }
                    Some(_) => {
                        let mut child = capture_node_inner(ev, cfg)?;
                        let fp = child.take_fingerprint();
                        let child_events = child.take_events();
                        elements.push(fp);
                        events.reserve(child_events.len());
                        events.extend(child_events);
                    }
                    None => {
                        return Err(Error::eof().with_location(ev.last_location()));
                    }
                }
            }
            Ok(KeyNode::Fingerprinted {
                fingerprint: KeyFingerprint::Sequence {
                    tag: fingerprint_tag,
                    elements,
                },
                events,
                location,
            })
        }
        Ev::MapStart {
            anchor,
            tag,
            raw_tag,
            location,
        } => {
            let fingerprint_tag = canonical_node_key_tag(tag, &raw_tag, SfTag::Map);
            let mut events = RecordedEvents::from_event(
                Ev::MapStart {
                    anchor,
                    tag,
                    raw_tag,
                    location,
                },
                origin,
            );
            let mut entries = Vec::new();
            loop {
                match ev.peek()? {
                    Some(Ev::MapEnd { location: end_loc }) => {
                        let end_loc = *end_loc;
                        let end_origin = ev.node_origin();
                        let _ = ev.next()?;
                        events.push(Ev::MapEnd { location: end_loc }, end_origin);
                        // A mapping's content is an unordered set of key/value pairs (YAML
                        // 1.2.2 3.2.1.1): `{a: 1, b: 2}` and `{b: 2, a: 1}` are the same key.
                        // Sort the entries into a canonical order so the fingerprint does not
                        // depend on how the entries were written.
                        // Equal entries are identical, so stability does not matter. A heap
                        // sort keeps the worst case bounded with little code for this rare key.
                        entries = BinaryHeap::from(entries).into_sorted_vec();
                        break;
                    }
                    Some(_) => {
                        let mut key = capture_node_inner(ev, cfg)?;
                        let key_fp = key.take_fingerprint();
                        let mut value = capture_node_inner(ev, cfg)?;
                        let value_fp = value.take_fingerprint();
                        entries.push((key_fp, value_fp));
                        let key_events = key.take_events();
                        let value_events = value.take_events();
                        events.reserve(key_events.len() + value_events.len());
                        events.extend(key_events);
                        events.extend(value_events);
                    }
                    None => {
                        return Err(Error::eof().with_location(ev.last_location()));
                    }
                }
            }
            Ok(KeyNode::Fingerprinted {
                fingerprint: KeyFingerprint::Mapping {
                    tag: fingerprint_tag,
                    entries,
                },
                events,
                location,
            })
        }
        Ev::SeqEnd { location } | Ev::MapEnd { location } => {
            Err(Error::UnexpectedContainerEndWhileReadingKeyNode { location })
        }
        Ev::Taken { location } => Err(Error::unexpected("consumed event").with_location(location)),
    }
}

/// Return the simple YAML tag name for a node that can act as an enum variant selector.
pub(super) fn simple_tagged_node_name(event: &Ev<'_>) -> Option<(String, Location)> {
    match event {
        Ev::Scalar {
            tag,
            raw_tag,
            location,
            ..
        }
        | Ev::SeqStart {
            tag,
            raw_tag,
            location,
            ..
        }
        | Ev::MapStart {
            tag,
            raw_tag,
            location,
            ..
        } => simple_tagged_enum_name(raw_tag, tag).map(|name| (name, *location)),
        _ => None,
    }
}

/// Remove the YAML tag from the payload node after it has been promoted to a map key.
pub(super) fn strip_root_tag_for_externally_tagged_payload(events: &mut [Ev<'_>]) {
    if let Some(event) = events.first_mut() {
        let _ = event.strip_node_tag();
    }
}

/// A resolved tag name is a literal string when presented as a mapping key.
pub(super) fn tag_name_key_event(name: String, location: Location) -> Ev<'static> {
    Ev::Scalar {
        value: Cow::Owned(name),
        tag: SfTag::String,
        raw_tag: None,
        original_tag: None,
        style: ScalarStyle::single_quoted(),
        anchor: 0,
        location,
    }
}

/// Encode a YAML tag-selected enum variant as the Serde externally-tagged map form.
///
/// Arguments:
/// - `variant`: enum variant name extracted from the YAML tag, for example `Expression`.
/// - `tag_location`: source location of the tagged YAML node.
/// - `payload_events`: captured events for the YAML node after the root tag was stripped.
///
/// Returns:
/// - A synthetic one-entry mapping equivalent to `{ Variant: payload }`.
pub(super) fn externally_tagged_payload_as_map_events<'a>(
    variant: String,
    tag_location: Location,
    payload_events: impl Into<RecordedEvents<'a>>,
) -> RecordedEvents<'a> {
    let payload_events = payload_events.into();
    let origin = payload_events.origin(0);
    let end_location = payload_events.last().map_or(tag_location, Ev::location);

    let mut events = RecordedEvents::new();
    events.reserve(payload_events.len() + 3);
    events.push(
        Ev::MapStart {
            anchor: 0,
            tag: SfTag::None,
            raw_tag: None,
            location: tag_location,
        },
        origin,
    );
    events.push(tag_name_key_event(variant, tag_location), origin);
    events.extend(payload_events);
    events.push(
        Ev::MapEnd {
            location: end_location,
        },
        origin,
    );
    events
}

/// Capture `!Variant payload` as a synthetic `{ Variant: payload }` event buffer.
pub(super) fn capture_simple_tagged_node_as_map_events<'a>(
    ev: &mut dyn Events<'a>,
) -> Result<Option<RecordedEvents<'a>>, Error> {
    let Some((variant, tag_location)) = ev.peek()?.and_then(|event| simple_tagged_node_name(event))
    else {
        return Ok(None);
    };

    let mut payload_events = capture_value_events(ev)?;
    strip_root_tag_for_externally_tagged_payload(&mut payload_events);

    Ok(Some(externally_tagged_payload_as_map_events(
        variant,
        tag_location,
        payload_events,
    )))
}

/// True if `node` is a YAML merge key.
///
/// This accepts both the implicitly resolved untagged plain `<<` spelling and
/// the explicit YAML 1.1 `tag:yaml.org,2002:merge` scalar (`!!merge`).
///
/// Used by:
/// - Mapping deserialization to trigger merge value expansion.
#[inline]
pub(super) fn is_merge_key(node: &KeyNode) -> bool {
    let events = node.events();
    if events.len() != 1 {
        return false;
    }
    events.first().is_some_and(is_merge_key_event)
}

#[inline]
pub(super) fn is_merge_key_event(event: &Ev<'_>) -> bool {
    if let Ev::Scalar {
        value, tag, style, ..
    } = event
    {
        value.as_ref() == "<<" && (*tag == SfTag::Merge || *tag == SfTag::None && style.is_plain())
    } else {
        false
    }
}

pub(super) fn validate_no_merge_keys_in_node_events(events: &[Ev<'_>]) -> Result<(), Error> {
    fn eof_location(events: &[Ev<'_>]) -> Location {
        events.last().map_or(Location::UNKNOWN, Ev::location)
    }

    fn visit_node(events: &[Ev<'_>], mut index: usize) -> Result<usize, Error> {
        match events.get(index) {
            Some(Ev::Scalar { .. } | Ev::RecursiveAlias { .. }) => Ok(index + 1),
            Some(Ev::SeqStart { .. }) => {
                index += 1;
                loop {
                    match events.get(index) {
                        Some(Ev::SeqEnd { .. }) => return Ok(index + 1),
                        Some(Ev::MapEnd { location }) => {
                            return Err(Error::UnexpectedContainerEndWhileSkippingNode {
                                location: *location,
                            });
                        }
                        Some(_) => index = visit_node(events, index)?,
                        None => return Err(Error::eof().with_location(eof_location(events))),
                    }
                }
            }
            Some(Ev::MapStart { .. }) => {
                index += 1;
                loop {
                    match events.get(index) {
                        Some(Ev::MapEnd { .. }) => return Ok(index + 1),
                        Some(Ev::SeqEnd { location }) => {
                            return Err(Error::UnexpectedContainerEndWhileSkippingNode {
                                location: *location,
                            });
                        }
                        Some(event) => {
                            if is_merge_key_event(event) {
                                return Err(Error::MergeKeyNotAllowed {
                                    location: event.location(),
                                });
                            }
                            index = visit_node(events, index)?;
                            index = visit_node(events, index)?;
                        }
                        None => return Err(Error::eof().with_location(eof_location(events))),
                    }
                }
            }
            Some(Ev::SeqEnd { location } | Ev::MapEnd { location }) => {
                Err(Error::UnexpectedContainerEndWhileSkippingNode {
                    location: *location,
                })
            }
            Some(Ev::Taken { location }) => {
                Err(Error::unexpected("consumed event").with_location(*location))
            }
            None => Err(Error::eof().with_location(eof_location(events))),
        }
    }

    let next = visit_node(events, 0)?;
    if next == events.len() {
        Ok(())
    } else {
        Err(Error::unexpected("single YAML node").with_location(events[next].location()))
    }
}

pub(super) fn apply_duplicate_key_policy_to_entries<'a>(
    mut entries: Vec<PendingEntry<'a>>,
    cfg: &Cfg,
) -> Result<Vec<PendingEntry<'a>>, Error> {
    if matches!(cfg.dup_policy, DuplicateKeyPolicy::PassThrough) {
        return Ok(entries);
    }

    let last_wins = matches!(cfg.dup_policy, DuplicateKeyPolicy::LastWins);
    if last_wins {
        entries.reverse();
    }

    let mut seen = HashSet::with_capacity(entries.len());
    let mut kept = Vec::with_capacity(entries.len());

    for entry in entries {
        if seen.insert(entry.key.fingerprint().into_owned()) {
            kept.push(entry);
            continue;
        }

        if matches!(cfg.dup_policy, DuplicateKeyPolicy::Error) {
            let key = entry
                .key
                .stringy_scalar_value(cfg.null_as_string)
                .map(ToOwned::to_owned);
            return Err(Error::DuplicateMappingKey {
                key,
                location: entry.key.location(),
            });
        }

        if matches!(cfg.merge_keys, MergeKeyPolicy::Error) {
            validate_no_merge_keys_in_node_events(&entry.value)?;
        }
    }

    if last_wins {
        kept.reverse();
    }

    Ok(kept)
}

/// Expand a merge value node into a queue of `PendingEntry`s in correct order.
///
/// Arguments:
/// - `events`: recorded events that make up the merge value (mapping or sequence of mappings).
/// - `location`: start location of the merge value (for diagnostics).
///
/// Returns:
/// - `Ok(Vec<PendingEntry>)` entries to be enqueued into the current map in merge order.
/// - `Err(Error)` if the merge value is not a mapping/sequence-of-mappings.
///
/// Called by:
/// - Mapping deserialization when encountering `<<: value`.
///
/// The rejection flag in `cfg` describes the destination mapping. Callers disable it
/// for ordinary maps; nested merges inherit it without applying it to nested values.
pub(super) fn pending_entries_from_events<'a>(
    events: impl Into<RecordedEvents<'a>>,
    location: Location,
    reference_location: Location,
    cfg: Cfg,
    #[cfg(feature = "properties")] property_interpolation: PropertyInterpolation,
) -> Result<Vec<PendingEntry<'a>>, Error> {
    let mut replay = ReplayEvents::with_reference(
        events,
        reference_location,
        #[cfg(feature = "properties")]
        property_interpolation.clone(),
    );
    if let Some(event) = replay.peek()? {
        super::live_events::validate_node_tag_kind(event)?;
    }
    if YamlDeserializer::new(&mut replay, cfg).peek_null_value()? {
        return Ok(Vec::new());
    }
    match replay.peek()? {
        Some(Ev::Scalar { location, .. }) => Err(Error::MergeValueNotMapOrSeqOfMaps {
            location: *location,
        }),
        Some(Ev::MapStart { .. }) => collect_entries_from_map(&mut replay, reference_location, cfg),
        Some(Ev::SeqStart { .. }) => {
            let mut batches = Vec::new();
            let _ = replay.next()?; // consume SeqStart
            loop {
                match replay.peek()? {
                    Some(Ev::SeqEnd { .. }) => {
                        let _ = replay.next()?;
                        break;
                    }
                    Some(event) => {
                        let location = event.location();
                        // Preserve per-element use-site location. If the element comes from alias
                        // replay (`*m1`), its events are definition-site, but `referenced` should
                        // point at the alias token.
                        let element_ref_loc = replay.reference_location();
                        let element = capture_value_events(&mut replay)?;
                        batches.push(pending_entries_from_events(
                            element,
                            location,
                            element_ref_loc,
                            cfg,
                            #[cfg(feature = "properties")]
                            property_interpolation.clone(),
                        )?); // recursive
                    }
                    None => {
                        return Err(Error::eof().with_location(replay.last_location()));
                    }
                }
            }

            let mut merged = Vec::new();
            for mut nested in batches {
                merged.append(&mut nested);
            }
            Ok(merged)
        }
        Some(other) => Err(Error::MergeValueNotMapOrSeqOfMaps {
            location: other.location(),
        }),
        None => Err(Error::eof().with_location(location)),
    }
}

/// Expand a merge value node directly from a live `Events` source.
///
/// This is used for `<<: value` handling in streaming map deserialization. Unlike
/// `pending_entries_from_events` (which works over a pre-recorded buffer), this
/// function can preserve per-element use-site locations for sequence merges like:
///
/// ```yaml
/// <<: [*m1, *m2]
/// ```
///
/// because `Events::reference_location()` can still observe the alias token
/// locations while the replay injection frame is active.
pub(super) fn pending_entries_from_live_events<'a>(
    ev: &mut dyn Events<'a>,
    merge_reference_location: Location,
    cfg: Cfg,
) -> Result<Vec<PendingEntry<'a>>, Error> {
    #[cfg(feature = "properties")]
    let property_interpolation = ev.property_interpolation().clone();
    if let Some(event) = ev.peek()? {
        super::live_events::validate_node_tag_kind(event)?;
    }
    if YamlDeserializer::new(&mut *ev, cfg).peek_null_value()? {
        let _ = ev.next()?;
        return Ok(Vec::new());
    }
    match ev.peek()? {
        Some(event @ Ev::RecursiveAlias { .. }) => {
            // A supported recursive merge is the same empty placeholder as on the live
            // typed path. Validate it even when the enclosing collector defers aliases.
            event.clone().resolve_recursive_alias()?;
            let _ = ev.next()?;
            Ok(Vec::new())
        }
        Some(Ev::Scalar { location, .. }) => Err(Error::MergeValueNotMapOrSeqOfMaps {
            location: *location,
        }),
        Some(Ev::MapStart { location, .. }) => {
            let location = *location;
            pending_entries_from_events(
                capture_value_events(ev)?,
                location,
                merge_reference_location,
                cfg,
                #[cfg(feature = "properties")]
                property_interpolation,
            )
        }
        Some(Ev::SeqStart { .. }) => {
            let _ = ev.next()?; // consume SeqStart
            let mut batches = Vec::new();
            loop {
                match ev.peek()? {
                    Some(Ev::SeqEnd { .. }) => {
                        let _ = ev.next()?;
                        break;
                    }
                    Some(event) => {
                        let location = event.location();
                        let element_ref_loc = ev.reference_location();
                        let element = capture_value_events(ev)?;
                        batches.push(pending_entries_from_events(
                            element,
                            location,
                            element_ref_loc,
                            cfg,
                            #[cfg(feature = "properties")]
                            property_interpolation.clone(),
                        )?);
                    }
                    None => return Err(Error::eof().with_location(ev.last_location())),
                }
            }
            let mut merged = Vec::new();
            for mut nested in batches {
                merged.append(&mut nested);
            }
            Ok(merged)
        }
        Some(other) => Err(Error::MergeValueNotMapOrSeqOfMaps {
            location: other.location(),
        }),
        None => Err(Error::eof().with_location(ev.last_location())),
    }
}

/// Collect `(key,value)` entries from a mapping at the current position.
///
/// Arguments:
/// - `ev`: event source currently positioned at `MapStart`.
///
/// Returns:
/// - All entries from that mapping, with any nested merges expanded in-order.
///
/// Called by:
/// - Merge expansion (`pending_entries_from_events`) and map scanning.
pub(super) fn collect_entries_from_map<'a>(
    ev: &mut dyn Events<'a>,
    reference_location: Location,
    cfg: Cfg,
) -> Result<Vec<PendingEntry<'a>>, Error> {
    if let Some(event) = ev.peek()? {
        super::live_events::validate_node_tag_kind(event)?;
    }
    let Some(Ev::MapStart { .. }) = ev.next()? else {
        return Err(Error::MergeValueNotMapOrSeqOfMaps {
            location: ev.last_location(),
        });
    };

    let mut fields = Vec::new();
    let mut merges = Vec::new();

    loop {
        match ev.peek()? {
            Some(Ev::MapEnd { .. }) => {
                let _ = ev.next()?;
                break;
            }
            Some(_) => {
                let key_comments = ev.take_leading_comments_for_next_node()?;
                let key = capture_key_node(ev, &cfg)?;
                if is_merge_key(&key) {
                    match cfg.merge_keys {
                        MergeKeyPolicy::Merge => {
                            // Preserve where the merge value is referenced (use-site). For alias
                            // merges inside merged mappings, node locations point at the anchored
                            // mapping, but we want `referenced` to point at the alias token.
                            let _ = ev.peek()?;
                            let merge_ref_loc = ev.reference_location();
                            merges.push(pending_entries_from_live_events(ev, merge_ref_loc, cfg)?);
                            continue;
                        }
                        MergeKeyPolicy::AsOrdinary => {}
                        MergeKeyPolicy::Error => {
                            return Err(Error::MergeKeyNotAllowed {
                                location: key.location(),
                            });
                        }
                    }
                }
                if cfg.reject_tagged_field_names {
                    key.validate_field_name_tag()?;
                }
                let field_comments = key_comments;
                let value_separator_comments = ev.take_separator_comments_before_mapping_value()?;
                let value_comments = ev.take_leading_comments_for_next_node()?;
                let value = capture_value_events(ev)?;
                fields.push(PendingEntry {
                    key,
                    value,
                    reference_location,
                    field_comments,
                    value_separator_comments,
                    value_comments,
                });
            }
            None => {
                return Err(Error::eof().with_location(ev.last_location()));
            }
        }
    }

    let mut entries = apply_duplicate_key_policy_to_entries(fields, &cfg)?;
    for mut nested in merges {
        entries.append(&mut nested);
    }
    Ok(entries)
}
