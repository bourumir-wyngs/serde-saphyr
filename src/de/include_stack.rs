use crate::budget::{BudgetBreach, BudgetEnforcer};
use crate::buffered_input::{
    ReaderInput, ReaderInputBytesRead, buffered_input_from_reader_with_limit_shared,
};
use crate::de::AliasLimits;
use crate::input_source::{IncludeResolveError, IncludeResolver, InputSource, ResolvedInclude};
use granit_parser::{
    Event, Marker, Options as ParserOptions, Parser, ParserStack as GranitParserStack, ParserTrait,
    ReplayParser, ScalarStyle, ScanError, SourceId, Span, StrInput,
};
#[cfg(test)]
use std::rc::Rc;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    io::Cursor,
    ops::RangeInclusive,
};

type InnerStack<'input> = GranitParserStack<'input, core::iter::Empty<char>, ReaderInput<'input>>;
#[derive(Debug)]
pub(crate) struct RecordedSource<'input> {
    pub(crate) parent_source_id: Option<u32>,
    pub(crate) name: String,
    pub(crate) text: Option<Cow<'input, str>>,
    pub(crate) include_location: crate::Location,
}
/// A parser stack that supports serde-saphyr includes.
///
/// This delegates all anchor handling to [`granit_parser::ParserStack`], while allowing our
/// include resolver to return either owned text or an owned reader.
pub struct ParserStack<'input> {
    inner: InnerStack<'input>,
    include_resolver: Option<Box<IncludeResolver<'input>>>,
    reader_bytes_read: ReaderInputBytesRead,
    budget: crate::Budget,
    alias_limits: AliasLimits,
    fragment_aliases: usize,
    parser_options: ParserOptions,
    active_ids: Vec<(usize, String)>,
    next_source_id: u32,
    current_source_id: u32,
    pending_include_root: bool,
    pub(crate) resolved_sources: HashMap<u32, RecordedSource<'input>>,
}
impl<'input> ParserStack<'input> {
    #[cfg(test)]
    #[must_use]
    pub fn new(reader_bytes_read: ReaderInputBytesRead, budget: &crate::Budget) -> Self {
        Self::with_parser_options(reader_bytes_read, budget, budget.parser_options())
    }

    #[cfg(test)]
    #[must_use]
    pub fn with_parser_options(
        reader_bytes_read: ReaderInputBytesRead,
        budget: &crate::Budget,
        parser_options: ParserOptions,
    ) -> Self {
        Self::with_parser_options_and_alias_limits(
            reader_bytes_read,
            budget,
            parser_options,
            AliasLimits::default(),
        )
    }

    #[must_use]
    pub(crate) fn with_parser_options_and_alias_limits(
        reader_bytes_read: ReaderInputBytesRead,
        budget: &crate::Budget,
        parser_options: ParserOptions,
        alias_limits: AliasLimits,
    ) -> Self {
        Self {
            inner: InnerStack::with_options(parser_options.clone()),
            include_resolver: None,
            reader_bytes_read,
            budget: budget.clone(),
            alias_limits,
            fragment_aliases: 0,
            parser_options,
            active_ids: Vec::new(),
            next_source_id: 1,
            current_source_id: 0,
            pending_include_root: false,
            resolved_sources: HashMap::new(),
        }
    }

    pub(crate) fn proceed_next_document(&mut self) -> Result<bool, ScanError> {
        self.pending_include_root = false;
        // Attribute errors while seeking the next document to the root source.
        if let Some(root) = self.inner.source_ids().next().flatten() {
            self.current_source_id = u32::try_from(root.0).unwrap_or(0);
        }
        let result = self.inner.proceed_next_document();
        self.sync_source_tracking(self.inner.depth());
        result
    }

    pub fn set_resolver(
        &mut self,
        resolver: impl FnMut(
            crate::input_source::IncludeRequest<'_>,
        ) -> Result<ResolvedInclude, IncludeResolveError>
        + 'input,
    ) {
        self.include_resolver = Some(Box::new(resolver));
    }
    pub fn has_resolver(&self) -> bool {
        self.include_resolver.is_some()
    }
    pub(crate) fn has_active_include(&self) -> bool {
        self.inner.depth() > 1
    }
    pub fn push_stream_parser(
        &mut self,
        parser: Parser<'input, ReaderInput<'input>>,
        name: String,
    ) {
        self.push_stream_parser_with_snippet(parser, name, None, crate::Location::UNKNOWN);
    }
    fn register_source(
        &mut self,
        name: &str,
        text: Option<Cow<'input, str>>,
        include_location: crate::Location,
    ) -> SourceId {
        let source_id = self.next_source_id;
        self.next_source_id += 1;
        let parent_source_id = self
            .inner
            .current_source_id()
            .and_then(|id| u32::try_from(id.0).ok());
        self.current_source_id = source_id;
        let recorded = RecordedSource {
            parent_source_id,
            name: name.to_owned(),
            text,
            include_location,
        };
        self.resolved_sources.insert(source_id, recorded);
        SourceId(u64::from(source_id))
    }
    pub(crate) fn push_str_parser_with_snippet(
        &mut self,
        parser: Parser<'input, StrInput<'input>>,
        name: String,
        text: Option<Cow<'input, str>>,
        include_location: crate::Location,
    ) {
        let source_id = self.register_source(&name, text, include_location);
        self.inner
            .push_str_parser_with_source_id(parser, name, source_id);
    }
    fn push_stream_parser_with_snippet(
        &mut self,
        parser: Parser<'input, ReaderInput<'input>>,
        name: String,
        text: Option<Cow<'input, str>>,
        include_location: crate::Location,
    ) {
        let source_id = self.register_source(&name, text, include_location);
        self.inner
            .push_custom_parser_with_source_id(parser, name, source_id);
    }
    fn push_replay_parser_with_snippet(
        &mut self,
        parser: ReplayParser<'input>,
        name: String,
        text: Option<Cow<'input, str>>,
        include_location: crate::Location,
    ) {
        let source_id = self.register_source(&name, text, include_location);
        self.inner
            .push_replay_parser_with_source_id(parser, name, source_id);
    }
    pub fn current_source_id(&self) -> u32 {
        self.current_source_id
    }
    pub(crate) fn recorded_source_chain(&self, source_id: u32) -> Vec<&RecordedSource<'input>> {
        let mut chain = Vec::new();
        let mut current = self.resolved_sources.get(&source_id);
        while let Some(source) = current {
            chain.push(source);
            current = source
                .parent_source_id
                .and_then(|parent_source_id| self.resolved_sources.get(&parent_source_id));
        }
        chain
    }
    fn sync_source_tracking(&mut self, current_len: usize) {
        self.active_ids.retain(|(depth, _)| *depth <= current_len);
    }
    pub(crate) fn prune_resolved_sources(&mut self) {
        let active_source_ids: HashSet<SourceId> = self.inner.source_ids().flatten().collect();
        self.resolved_sources
            .retain(|id, _| active_source_ids.contains(&SourceId(u64::from(*id))));
    }
    #[cfg(test)]
    pub fn resolve(
        &mut self,
        include_str: &str,
        location: crate::Location,
    ) -> Result<(), crate::de_error::Error> {
        let mut total_replayed_events = 0;
        let mut per_anchor_expansions = Vec::new();
        self.resolve_with_state(
            include_str,
            location,
            &mut total_replayed_events,
            &mut per_anchor_expansions,
            None,
        )
    }

    pub(crate) fn resolve_with_state(
        &mut self,
        include_str: &str,
        location: crate::Location,
        total_replayed_events: &mut usize,
        per_anchor_expansions: &mut Vec<usize>,
        budget_enforcer: Option<&mut BudgetEnforcer>,
    ) -> Result<(), crate::de_error::Error> {
        let Some(resolver) = &mut self.include_resolver else {
            return Err(
                crate::de_error::Error::msg("No include resolver set for parser stack.")
                    .with_location(location),
            );
        };

        let include_depth = u32::try_from(self.inner.depth()).unwrap_or(u32::MAX);
        if include_depth > self.budget.max_inclusion_depth {
            return Err(crate::de_error::Error::Budget {
                breach: crate::budget::BudgetBreach::InclusionDepth {
                    depth: include_depth,
                },
                location,
            });
        }
        let from_name = self
            .inner
            .current_source_id()
            .and_then(|id| u32::try_from(id.0).ok())
            .and_then(|source_id| self.resolved_sources.get(&source_id))
            .map_or("", |source| source.name.as_str());
        let from_id = self.active_ids.last().map(|(_, id)| id.as_str());

        let request = crate::input_source::IncludeRequest {
            spec: include_str,
            from_name,
            from_id,
            stack: self.inner.stack().into_iter().collect(),
            size_remaining: self
                .budget
                .max_reader_input_bytes
                .map(|limit| limit.saturating_sub(self.reader_bytes_read.get())),
            location,
        };
        let resolved = match resolver(request) {
            Ok(r) => r,
            Err(e) => {
                let stack = self.inner.stack().into_iter().collect();
                return Err(crate::de_error::Error::ResolverError {
                    target: include_str.to_string(),
                    error: e,
                    stack,
                    location,
                });
            }
        };
        if self.active_ids.iter().any(|(_, id)| id == &resolved.id) {
            let stack = self.inner.stack().into_iter().collect();
            return Err(crate::de_error::Error::CyclicInclude {
                id: resolved.id,
                stack,
                location,
            });
        }
        // Track the include as active at the depth of the pushed parser.
        let active_depth = self.inner.depth() + 1;
        self.active_ids.push((active_depth, resolved.id));
        let name = resolved.name;
        match resolved.source {
            InputSource::Text(s) => {
                let cursor = Cursor::new(s.as_bytes().to_vec());
                let input = buffered_input_from_reader_with_limit_shared(
                    cursor,
                    self.budget.max_reader_input_bytes,
                    self.reader_bytes_read.clone(),
                );
                let parser = Parser::with_options(input, self.parser_options.clone());
                self.push_stream_parser_with_snippet(parser, name, Some(Cow::Owned(s)), location);
                self.pending_include_root = true;
            }
            InputSource::Reader(r) => {
                let input = buffered_input_from_reader_with_limit_shared(
                    r,
                    self.budget.max_reader_input_bytes,
                    self.reader_bytes_read.clone(),
                );
                let parser = Parser::with_options(input, self.parser_options.clone());
                self.push_stream_parser_with_snippet(parser, name, None, location);
                self.pending_include_root = true;
            }
            InputSource::AnchoredText { mut text, anchor } => {
                let text_len = text.len();
                if let Some(limit) = self.budget.max_reader_input_bytes {
                    let current = self.reader_bytes_read.get();
                    if current + text_len > limit {
                        return Err(crate::de_error::Error::ResolverError {
                            target: include_str.to_string(),
                            error: crate::IncludeResolveError::Message(format!(
                                "input byte limit {limit} exceeded by {text_len} included bytes"
                            )),
                            stack: self.inner.stack().into_iter().collect(),
                            location,
                        });
                    }
                    self.reader_bytes_read.set(current + text_len);
                }

                if text.trim().is_empty() {
                    text = "~".to_string();
                }
                let events = collect_anchor_events_with_parser_options_and_state(
                    &text,
                    &anchor,
                    self.inner.current_anchor_offset(),
                    &self.budget,
                    &self.alias_limits,
                    &self.parser_options,
                    AnchorExpansionState {
                        fragment_aliases: &mut self.fragment_aliases,
                        total_replayed_events,
                        per_anchor_expansions,
                        budget_enforcer,
                    },
                )
                .map_err(|error| match error {
                    CollectAnchorEventsError::Budget(breach) => {
                        crate::de_error::budget_error(breach).with_location(location)
                    }
                    CollectAnchorEventsError::Message(message) => {
                        crate::de_error::Error::ResolverError {
                            target: include_str.to_string(),
                            error: crate::IncludeResolveError::Message(message),
                            stack: self.inner.stack().into_iter().collect(),
                            location,
                        }
                    }
                    CollectAnchorEventsError::Deserialize(error) => error.with_location(location),
                })?;
                self.push_replay_parser_with_snippet(
                    ReplayParser::new(events.events, events.anchor_offset),
                    name,
                    Some(Cow::Owned(text)),
                    location,
                );
            }
        }
        Ok(())
    }
}
#[derive(Debug)]
struct CollectedAnchorEvents {
    events: Vec<(Event<'static>, Span)>,
    anchor_offset: usize,
}

#[derive(Debug)]
enum CollectAnchorEventsError {
    Message(String),
    Budget(BudgetBreach),
    Deserialize(crate::de_error::Error),
}

fn anchored_event_initial_depth(event: &Event<'_>) -> usize {
    match event {
        Event::SequenceStart { .. } | Event::MappingStart { .. } => 1,
        _ => 0,
    }
}

#[derive(Clone, Debug)]
struct AnchoredNode {
    anchor_id: Option<usize>,
    events: RangeInclusive<usize>,
}

#[derive(Debug)]
struct AnchorExpansionFrame {
    anchor_id: Option<usize>,
    events: RangeInclusive<usize>,
    is_alias_replay: bool,
}

struct AnchorExpansionState<'a> {
    fragment_aliases: &'a mut usize,
    total_replayed_events: &'a mut usize,
    per_anchor_expansions: &'a mut Vec<usize>,
    budget_enforcer: Option<&'a mut BudgetEnforcer>,
}

/// Adds one expanded event's retained comment bytes to the include-fragment budget.
#[cfg(feature = "comments")]
fn observe_expanded_comment_budget(
    event: &Event<'_>,
    total_expanded_comment_bytes: &mut usize,
    budget: &crate::Budget,
) -> Result<(), CollectAnchorEventsError> {
    if let Event::Comment { value: text, .. } = event {
        *total_expanded_comment_bytes = total_expanded_comment_bytes.saturating_add(text.len());

        if *total_expanded_comment_bytes > budget.max_total_comment_bytes {
            return Err(CollectAnchorEventsError::Budget(
                BudgetBreach::CommentBytes {
                    total_comment_bytes: *total_expanded_comment_bytes,
                },
            ));
        }
    }

    Ok(())
}

/// Adds one expanded event's retained scalar bytes to the include-fragment budget.
fn observe_expanded_scalar_budget(
    event: &Event<'_>,
    total_expanded_scalar_bytes: &mut usize,
    budget: &crate::Budget,
) -> Result<(), CollectAnchorEventsError> {
    if let Event::Scalar { value, .. } = event {
        *total_expanded_scalar_bytes = total_expanded_scalar_bytes.saturating_add(value.len());

        if *total_expanded_scalar_bytes > budget.max_total_scalar_bytes {
            return Err(CollectAnchorEventsError::Budget(
                BudgetBreach::ScalarBytes {
                    total_scalar_bytes: *total_expanded_scalar_bytes,
                },
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
fn collect_anchor_events(
    text: &str,
    target_anchor: &str,
    anchor_offset: usize,
    budget: &crate::Budget,
) -> Result<CollectedAnchorEvents, CollectAnchorEventsError> {
    collect_anchor_events_with_parser_options(
        text,
        target_anchor,
        anchor_offset,
        budget,
        &AliasLimits::default(),
        &budget.parser_options(),
    )
}

#[cfg(test)]
fn collect_anchor_events_with_parser_options(
    text: &str,
    target_anchor: &str,
    anchor_offset: usize,
    budget: &crate::Budget,
    alias_limits: &AliasLimits,
    parser_options: &ParserOptions,
) -> Result<CollectedAnchorEvents, CollectAnchorEventsError> {
    let mut fragment_aliases = 0;
    let mut total_replayed_events = 0;
    let mut per_anchor_expansions = Vec::new();
    collect_anchor_events_with_parser_options_and_state(
        text,
        target_anchor,
        anchor_offset,
        budget,
        alias_limits,
        parser_options,
        AnchorExpansionState {
            fragment_aliases: &mut fragment_aliases,
            total_replayed_events: &mut total_replayed_events,
            per_anchor_expansions: &mut per_anchor_expansions,
            budget_enforcer: None,
        },
    )
}

fn collect_anchor_events_with_parser_options_and_state(
    text: &str,
    target_anchor: &str,
    anchor_offset: usize,
    budget: &crate::Budget,
    alias_limits: &AliasLimits,
    parser_options: &ParserOptions,
    mut expansion_state: AnchorExpansionState<'_>,
) -> Result<CollectedAnchorEvents, CollectAnchorEventsError> {
    let mut document_count = 0usize;
    let mut anchor_defs: Vec<(String, AnchoredNode)> = Vec::new();
    let mut parser_options = parser_options.clone();
    parser_options.emit_anchor_events = true;
    let mut parser = Parser::with_options(StrInput::new(text), parser_options);
    parser.set_anchor_offset(anchor_offset.max(1));
    let mut events: Vec<(Event<'static>, Span)> = Vec::new();
    let mut current_depth: usize = 0;
    let mut total_scalar_bytes: usize = 0;
    #[cfg(feature = "comments")]
    let mut total_comment_bytes: usize = 0;
    while let Some(event) = parser.next_event() {
        let (event, span) = event.map_err(|err| {
            CollectAnchorEventsError::Message(format!(
                "failed to parse include fragment '{target_anchor}': {err}"
            ))
        })?;
        if let Event::Anchor {
            anchor_id, name, ..
        } = event
        {
            // Granit emits anchor metadata immediately after the anchored node,
            // before its children. Keep it out of replay and event/node budgets.
            let node_start = events.len().checked_sub(1).ok_or_else(|| {
                CollectAnchorEventsError::Message(format!(
                    "include fragment '{target_anchor}' has anchor metadata without a node"
                ))
            })?;
            debug_assert_eq!(events[node_start].0.anchor_id(), Some(anchor_id));
            #[cfg(feature = "comments")]
            let start = events[..node_start]
                .iter()
                .rposition(|(event, comment_span)| {
                    !matches!(event, Event::Comment { .. })
                        || comment_span.start.index() < span.start.index()
                })
                .map_or(0, |index| index + 1);
            #[cfg(not(feature = "comments"))]
            let start = node_start;
            // Include comments between the anchor property and its node. The
            // range's end is extended below once collection ends are available.
            anchor_defs.push((
                name.into_owned(),
                AnchoredNode {
                    anchor_id: Some(anchor_id),
                    events: start..=node_start,
                },
            ));
            if anchor_defs.len() > budget.max_anchors {
                return Err(CollectAnchorEventsError::Budget(BudgetBreach::Anchors {
                    anchors: anchor_defs.len(),
                }));
            }
            continue;
        }
        if matches!(event, Event::DocumentStart { .. }) {
            document_count += 1;
            if document_count > 1 {
                return Err(CollectAnchorEventsError::Message(format!(
                    "include fragment '{target_anchor}' must come from a single YAML document"
                )));
            }
        }
        match &event {
            Event::SequenceStart { .. } | Event::MappingStart { .. } => {
                current_depth += 1;
                if current_depth > budget.max_depth {
                    return Err(CollectAnchorEventsError::Budget(BudgetBreach::Depth {
                        depth: current_depth,
                    }));
                }
            }
            Event::SequenceEnd { .. } | Event::MappingEnd { .. } => {
                current_depth = current_depth.saturating_sub(1);
            }
            _ => {}
        }
        if let Event::Scalar { ref value, .. } = event {
            total_scalar_bytes = total_scalar_bytes.saturating_add(value.len());
            if total_scalar_bytes > budget.max_total_scalar_bytes {
                return Err(CollectAnchorEventsError::Budget(
                    BudgetBreach::ScalarBytes { total_scalar_bytes },
                ));
            }
        }
        #[cfg(feature = "comments")]
        if let Event::Comment {
            value: ref text, ..
        } = event
        {
            total_comment_bytes = total_comment_bytes.saturating_add(text.len());
            if total_comment_bytes > budget.max_total_comment_bytes {
                return Err(CollectAnchorEventsError::Budget(
                    BudgetBreach::CommentBytes {
                        total_comment_bytes,
                    },
                ));
            }
        }
        events.push((event.into_owned(), span));
        if events.len() > budget.max_events {
            return Err(CollectAnchorEventsError::Budget(BudgetBreach::Events {
                events: events.len(),
            }));
        }
    }

    let mut anchor_nodes_by_name: HashMap<String, AnchoredNode> =
        HashMap::with_capacity(anchor_defs.len());
    let mut anchor_nodes_by_id: HashMap<usize, AnchoredNode> =
        HashMap::with_capacity(anchor_defs.len());
    for (name, mut node) in anchor_defs {
        let node_start = *node.events.end();
        let mut end = node_start;
        let mut depth = anchored_event_initial_depth(&events[node_start].0);
        if depth == 0 {
            end = node_start;
        } else {
            for (idx, (event, _)) in events.iter().enumerate().skip(node_start + 1) {
                match event {
                    Event::SequenceStart { .. } | Event::MappingStart { .. } => depth += 1,
                    Event::SequenceEnd { .. } | Event::MappingEnd { .. } => {
                        if depth == 0 {
                            return Err(CollectAnchorEventsError::Message(format!(
                                "include fragment '{target_anchor}' became unbalanced while replaying events"
                            )));
                        }
                        depth -= 1;
                        if depth == 0 {
                            end = idx;
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        node.events = *node.events.start()..=end;
        if let Some(anchor_id) = node.anchor_id {
            anchor_nodes_by_id.insert(anchor_id, node.clone());
        }
        anchor_nodes_by_name.insert(name, node);
    }

    let target_node = anchor_nodes_by_name
        .get(target_anchor)
        .cloned()
        .ok_or_else(|| {
            CollectAnchorEventsError::Message(format!(
                "include fragment '{target_anchor}' was not found"
            ))
        })?;

    let mut expanded_events = Vec::new();
    // Keep one iterator per active expansion instead of copying every referenced event index
    // into a pending-work vector. Together with active-path cycle detection and the alias replay
    // limits checked before pushing a frame, pending storage is bounded by replay depth.
    let mut frames = vec![AnchorExpansionFrame {
        anchor_id: target_node.anchor_id,
        events: target_node.events,
        is_alias_replay: false,
    }];
    let mut active_anchor_ids = HashSet::new();
    if let Some(anchor_id) = target_node.anchor_id {
        active_anchor_ids.insert(anchor_id);
    }
    let mut expanded_scalar_bytes = 0usize;
    #[cfg(feature = "comments")]
    let mut expanded_comment_bytes = 0usize;

    while !frames.is_empty() {
        let next_event = frames.last_mut().and_then(|frame| {
            frame
                .events
                .next()
                .map(|event_index| (event_index, frame.is_alias_replay))
        });
        let Some((event_index, is_alias_replay)) = next_event else {
            let completed = frames.pop().expect("non-empty expansion frame stack");
            if let Some(anchor_id) = completed.anchor_id {
                active_anchor_ids.remove(&anchor_id);
            }
            continue;
        };

        let (event, span) = &events[event_index];
        if let Event::Alias { anchor_id: id, .. } = &event
            && let Some(alias_node) = anchor_nodes_by_id.get(id)
        {
            if active_anchor_ids.contains(id) {
                let anchor_name = anchor_nodes_by_name
                    .iter()
                    .find_map(|(name, node)| (node.anchor_id == Some(*id)).then_some(name.as_str()))
                    .map_or_else(|| format!("id {id}"), |name| format!("'{name}'"));
                return Err(CollectAnchorEventsError::Message(format!(
                    "include fragment '{target_anchor}' contains a cyclic alias to anchor {anchor_name}"
                )));
            }

            *expansion_state.fragment_aliases = expansion_state.fragment_aliases.saturating_add(1);
            if let Some(enforcer) = expansion_state.budget_enforcer.as_deref_mut()
                && let Err(breach) = enforcer.observe_alias_reference()
            {
                return Err(CollectAnchorEventsError::Budget(breach));
            }
            if *expansion_state.fragment_aliases > budget.max_aliases {
                return Err(CollectAnchorEventsError::Budget(BudgetBreach::Aliases {
                    aliases: *expansion_state.fragment_aliases,
                }));
            }

            if *id >= expansion_state.per_anchor_expansions.len() {
                expansion_state.per_anchor_expansions.resize(*id + 1, 0);
            }
            let expansions = &mut expansion_state.per_anchor_expansions[*id];
            *expansions = expansions.saturating_add(1);
            if *expansions > alias_limits.max_alias_expansions_per_anchor {
                return Err(CollectAnchorEventsError::Deserialize(
                    crate::de_error::Error::AliasExpansionLimitExceeded {
                        anchor_id: *id,
                        expansions: *expansions,
                        max_expansions_per_anchor: alias_limits.max_alias_expansions_per_anchor,
                        location: crate::Location::UNKNOWN,
                    },
                ));
            }

            // The root frame is not an alias replay, so the current frame count is the
            // prospective alias replay depth. Check it before allocating another frame.
            let next_depth = frames.len();
            if next_depth > alias_limits.max_replay_stack_depth {
                return Err(CollectAnchorEventsError::Deserialize(
                    crate::de_error::Error::AliasReplayStackDepthExceeded {
                        depth: next_depth,
                        max_depth: alias_limits.max_replay_stack_depth,
                        location: crate::Location::UNKNOWN,
                    },
                ));
            }

            active_anchor_ids.insert(*id);
            frames.push(AnchorExpansionFrame {
                anchor_id: Some(*id),
                events: alias_node.events.clone(),
                is_alias_replay: true,
            });
            continue;
        }

        if is_alias_replay {
            *expansion_state.total_replayed_events = expansion_state
                .total_replayed_events
                .checked_add(1)
                .ok_or(CollectAnchorEventsError::Deserialize(
                    crate::de_error::Error::AliasReplayCounterOverflow {
                        location: crate::Location::UNKNOWN,
                    },
                ))?;
            if *expansion_state.total_replayed_events > alias_limits.max_total_replayed_events {
                return Err(CollectAnchorEventsError::Deserialize(
                    crate::de_error::Error::AliasReplayLimitExceeded {
                        total_replayed_events: *expansion_state.total_replayed_events,
                        max_total_replayed_events: alias_limits.max_total_replayed_events,
                        location: crate::Location::UNKNOWN,
                    },
                ));
            }
        }

        observe_expanded_scalar_budget(event, &mut expanded_scalar_bytes, budget)?;
        #[cfg(feature = "comments")]
        observe_expanded_comment_budget(event, &mut expanded_comment_bytes, budget)?;
        let attempted_events = expanded_events.len().saturating_add(1);
        if attempted_events > budget.max_events {
            return Err(CollectAnchorEventsError::Budget(BudgetBreach::Events {
                events: attempted_events,
            }));
        }
        expanded_events.push((event.clone(), *span));
    }

    Ok(CollectedAnchorEvents {
        events: expanded_events,
        anchor_offset: parser.anchor_offset(),
    })
}
impl<'input> Iterator for ParserStack<'input> {
    type Item = Result<(Event<'input>, Span), ScanError>;
    fn next(&mut self) -> Option<Self::Item> {
        // Granit hides included stream boundaries. If it returns to the parent
        // before yielding a node, supply the missing value and leave the parent
        // event buffered. Leading comments alone do not fill the include slot.
        if self.pending_include_root {
            self.pending_include_root = false;
            let depth = self.inner.depth();
            if let Some(Ok((event, _))) = self.inner.peek() {
                let is_node = event.is_node();
                if self.inner.depth() < depth {
                    self.sync_source_tracking(self.inner.depth());
                    return Some(Ok((
                        Event::new_scalar("~".into(), ScalarStyle::plain(), 0, None),
                        Span::empty(Marker::new(0, 1, 0)),
                    )));
                }
                self.pending_include_root = !is_node;
            }
        }
        let next = self.inner.next_sourced();
        self.current_source_id = next
            .as_ref()
            .and_then(|item| item.source_id)
            .and_then(|id| u32::try_from(id.0).ok())
            .unwrap_or(0);
        // The result retains its source even when Granit has already popped it.
        self.sync_source_tracking(self.inner.depth());
        let item = next?.value;
        if matches!(&item, Ok((Event::DocumentStart { .. }, _))) && self.inner.depth() == 1 {
            self.fragment_aliases = 0;
            self.prune_resolved_sources();
        }
        Some(item)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[track_caller]
    fn expect_budget_breach(error: CollectAnchorEventsError) -> BudgetBreach {
        match error {
            CollectAnchorEventsError::Budget(breach) => breach,
            CollectAnchorEventsError::Message(message) => {
                panic!("expected budget breach, got message error: {message}")
            }
            CollectAnchorEventsError::Deserialize(error) => {
                panic!("expected budget breach, got deserialization error: {error:?}")
            }
        }
    }

    #[track_caller]
    fn expect_fragment_message(error: CollectAnchorEventsError) -> String {
        match error {
            CollectAnchorEventsError::Message(message) => message,
            CollectAnchorEventsError::Budget(breach) => {
                panic!("expected message error, got budget breach: {breach:?}")
            }
            CollectAnchorEventsError::Deserialize(error) => {
                panic!("expected message error, got deserialization error: {error:?}")
            }
        }
    }

    #[track_caller]
    fn expect_deserialize_error(error: CollectAnchorEventsError) -> crate::de_error::Error {
        match error {
            CollectAnchorEventsError::Deserialize(error) => error,
            CollectAnchorEventsError::Message(message) => {
                panic!("expected deserialization error, got message error: {message}")
            }
            CollectAnchorEventsError::Budget(breach) => {
                panic!("expected deserialization error, got budget breach: {breach:?}")
            }
        }
    }

    fn push_test_str_parser<'input>(
        stack: &mut ParserStack<'input>,
        parser: Parser<'input, StrInput<'input>>,
        name: &str,
    ) {
        stack.push_str_parser_with_snippet(
            parser,
            name.to_string(),
            None,
            crate::Location::UNKNOWN,
        );
    }

    #[test]
    fn collect_anchor_events_expands_aliases_defined_outside_target_anchor() {
        let collected = collect_anchor_events(
            "base: &base\n  name: Alice\n\nselected: &selected\n  user: *base\n",
            "selected",
            0,
            &crate::Budget::default(),
        )
        .expect("anchor collection should succeed");

        let has_user_key = collected.events.iter().any(
            |(event, _)| matches!(event, Event::Scalar { value, .. } if value.as_ref() == "user"),
        );
        let has_name_key = collected.events.iter().any(
            |(event, _)| matches!(event, Event::Scalar { value, .. } if value.as_ref() == "name"),
        );

        assert!(has_user_key, "target mapping key should be preserved");
        assert!(
            has_name_key,
            "alias value should be expanded from prerequisite anchor"
        );
        assert!(
            !collected
                .events
                .iter()
                .any(|(event, _)| matches!(event, Event::Alias { .. })),
            "expanded event stream should not retain unresolved aliases"
        );
    }

    #[test]
    fn collect_anchor_events_rejects_direct_alias_cycle() {
        let budget = crate::Budget {
            max_aliases: 3,
            ..crate::Budget::default()
        };
        let error = collect_anchor_events(
            "selected: &selected\n  - *selected\n  - sibling\n",
            "selected",
            0,
            &budget,
        )
        .expect_err("a self-referential fragment anchor must be rejected");
        let error = expect_fragment_message(error);

        assert!(
            error.contains("cyclic alias") && error.contains("selected"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn collect_anchor_events_rejects_indirect_alias_cycle() {
        let error = collect_anchor_events(
            "outer: &outer\n  child: &child\n    - *outer\nselected: &selected\n  - *child\n",
            "selected",
            0,
            &crate::Budget::default(),
        )
        .expect_err("a descendant-to-ancestor alias cycle must be rejected");
        let error = expect_fragment_message(error);

        assert!(
            error.contains("cyclic alias") && error.contains("outer"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn collect_anchor_events_allows_repeated_acyclic_aliases() {
        let collected = collect_anchor_events(
            "base: &base value\nselected: &selected [*base, *base]\n",
            "selected",
            0,
            &crate::Budget::default(),
        )
        .expect("repeated aliases are valid when the referenced anchor is not active");

        let values = collected
            .events
            .iter()
            .filter(|(event, _)| {
                matches!(event, Event::Scalar { value, .. } if value.as_ref() == "value")
            })
            .count();
        assert_eq!(values, 2);
    }

    #[test]
    fn collect_anchor_events_enforces_total_alias_replay_limit() {
        let budget = crate::Budget::default();
        let alias_limits = AliasLimits {
            max_total_replayed_events: 0,
            ..AliasLimits::default()
        };
        let error = collect_anchor_events_with_parser_options(
            "base: &base value\nselected: &selected [*base]\n",
            "selected",
            0,
            &budget,
            &alias_limits,
            &budget.parser_options(),
        )
        .expect_err("the first alias-replayed event should exceed a zero limit");

        assert!(matches!(
            expect_deserialize_error(error),
            crate::de_error::Error::AliasReplayLimitExceeded {
                total_replayed_events: 1,
                max_total_replayed_events: 0,
                ..
            }
        ));
    }

    #[test]
    fn collect_anchor_events_enforces_alias_expansions_per_anchor() {
        let budget = crate::Budget::default();
        let alias_limits = AliasLimits {
            max_alias_expansions_per_anchor: 1,
            ..AliasLimits::default()
        };
        let error = collect_anchor_events_with_parser_options(
            "base: &base value\nselected: &selected [*base, *base]\n",
            "selected",
            0,
            &budget,
            &alias_limits,
            &budget.parser_options(),
        )
        .expect_err("the second expansion of one anchor should exceed the limit");

        assert!(matches!(
            expect_deserialize_error(error),
            crate::de_error::Error::AliasExpansionLimitExceeded {
                expansions: 2,
                max_expansions_per_anchor: 1,
                ..
            }
        ));
    }

    #[test]
    fn collect_anchor_events_enforces_alias_budget_before_scheduling() {
        let budget = crate::Budget {
            max_aliases: 1,
            ..crate::Budget::default()
        };
        let error = collect_anchor_events(
            "base: &base value\nselected: &selected [*base, *base]\n",
            "selected",
            0,
            &budget,
        )
        .expect_err("the second alias expansion should exceed the budget");

        assert!(matches!(
            expect_budget_breach(error),
            BudgetBreach::Aliases { aliases: 2 }
        ));
    }

    #[test]
    fn collect_anchor_events_enforces_alias_replay_stack_depth() {
        let budget = crate::Budget::default();
        let alias_limits = AliasLimits {
            max_replay_stack_depth: 1,
            ..AliasLimits::default()
        };
        let error = collect_anchor_events_with_parser_options(
            "leaf: &leaf value\nmiddle: &middle [*leaf]\nselected: &selected [*middle]\n",
            "selected",
            0,
            &budget,
            &alias_limits,
            &budget.parser_options(),
        )
        .expect_err("the second nested alias frame should exceed the depth limit");

        assert!(matches!(
            expect_deserialize_error(error),
            crate::de_error::Error::AliasReplayStackDepthExceeded {
                depth: 2,
                max_depth: 1,
                ..
            }
        ));
    }

    #[test]
    fn collect_anchor_events_skips_comment_between_anchor_and_node() {
        let collected = collect_anchor_events(
            "selected: &selected # note\n  user: Alice\n",
            "selected",
            0,
            &crate::Budget::default(),
        )
        .expect("anchor collection should select the mapping after the comment");

        let first_node = collected.events.iter().find(|(event, _)| event.is_node());
        assert!(
            matches!(first_node, Some((Event::MappingStart { .. }, _))),
            "target anchor's first node should be the mapping, got: {first_node:?}"
        );
        assert!(
            collected.events.iter().any(
                |(event, _)| matches!(event, Event::Scalar { value, .. } if value.as_ref() == "user"),
            ),
            "target mapping key should be preserved"
        );
        #[cfg(feature = "comments")]
        assert!(
            !matches!(collected.events.as_slice(), [(Event::Comment { .. }, _)]),
            "comment must not be the only collected anchor event"
        );
    }

    #[cfg(feature = "comments")]
    #[test]
    fn collect_anchor_events_keeps_only_comments_after_the_anchor_property() {
        let collected = collect_anchor_events(
            "previous: ignored # outside inline\n# outside leading\nselected: &selected # selected comment\n  value\n",
            "selected",
            0,
            &crate::Budget::default(),
        )
        .expect("anchor collection should preserve comments between the property and node");

        let comments: Vec<_> = collected
            .events
            .iter()
            .filter_map(|(event, _)| match event {
                Event::Comment { value, .. } => Some(value.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(comments, [" selected comment"]);
        assert!(
            !collected
                .events
                .iter()
                .any(|(event, _)| matches!(event, Event::Anchor { .. }))
        );
    }

    #[cfg(feature = "comments")]
    #[test]
    fn emit_comments_false_suppresses_anchor_collection_comments() {
        let budget = crate::Budget::default();
        let options = crate::options! { emit_comments: false };
        let parser_options = options.parser_options();
        let collected = collect_anchor_events_with_parser_options(
            "# outside\nselected: &selected 1 # inline\n",
            "selected",
            0,
            &budget,
            &AliasLimits::default(),
            &parser_options,
        )
        .expect("anchor collection should succeed without comment events");

        assert!(
            !collected
                .events
                .iter()
                .any(|(event, _)| matches!(event, Event::Comment { .. }))
        );
    }

    #[cfg(feature = "comments")]
    #[test]
    fn emit_comments_false_suppresses_comments_from_pushed_parsers() {
        let reader_bytes_read = Rc::new(Cell::new(0));
        let budget = crate::Budget::default();
        let options = crate::options! { emit_comments: false };
        let parser_options = options.parser_options();
        let mut stack =
            ParserStack::with_parser_options(reader_bytes_read, &budget, parser_options);
        push_test_str_parser(
            &mut stack,
            Parser::new_from_str("# leading\n1 # trailing\n"),
            "comments.yaml",
        );

        let events = stack.collect::<Result<Vec<_>, _>>().unwrap();
        assert!(
            !events
                .iter()
                .any(|(event, _)| matches!(event, Event::Comment { .. }))
        );
    }

    #[test]
    fn collect_anchor_events_resolves_alias_to_preceding_shadowed_anchor() {
        let collected = collect_anchor_events(
            "x: &x 1\nselected: &selected\n  value: *x\nx: &x 2\n",
            "selected",
            0,
            &crate::Budget::default(),
        )
        .expect("anchor collection should resolve alias by parser anchor id");

        assert!(
            collected.events.iter().any(
                |(event, _)| matches!(event, Event::Scalar { value, .. } if value.as_ref() == "1"),
            ),
            "alias should expand to the preceding &x definition"
        );
        assert!(
            !collected.events.iter().any(
                |(event, _)| matches!(event, Event::Scalar { value, .. } if value.as_ref() == "2"),
            ),
            "later &x redefinition must not affect an earlier alias"
        );
        assert!(
            !collected
                .events
                .iter()
                .any(|(event, _)| matches!(event, Event::Alias { .. })),
            "expanded event stream should not retain unresolved aliases"
        );
    }

    #[test]
    fn collect_anchor_events_uses_materialized_text_without_reader_budget_counter() {
        let collected = collect_anchor_events(
            "base: &base\n  name: Alice\n",
            "base",
            0,
            &crate::Budget::default(),
        )
        .expect("materialized fragment should parse without shared reader counting");

        assert!(
            !collected.events.is_empty(),
            "materialized fragment should still parse"
        );
    }

    #[test]
    fn collect_anchor_events_enforces_max_events_while_collecting_raw_events() {
        let budget = crate::Budget {
            max_events: 6,
            ..crate::Budget::default()
        };

        let Err(error) = collect_anchor_events(
            "first: 1\nsecond: 2\nselected: &selected 3\n",
            "selected",
            0,
            &budget,
        ) else {
            panic!("raw event collection should stop once the budget is exceeded");
        };

        assert!(matches!(
            expect_budget_breach(error),
            BudgetBreach::Events { events } if events > 6
        ));
    }

    #[test]
    fn collect_anchor_events_enforces_max_depth() {
        let budget = crate::Budget {
            max_depth: 2,
            ..crate::Budget::default()
        };
        // 3 levels of nesting: mapping > sequence > mapping
        let yaml = "root: &root\n  items:\n    - nested:\n        deep: value\n";
        let error = collect_anchor_events(yaml, "root", 0, &budget)
            .expect_err("should reject deeply nested fragment");
        assert!(matches!(
            expect_budget_breach(error),
            BudgetBreach::Depth { depth } if depth > 2
        ));
    }

    #[test]
    fn collect_anchor_events_enforces_max_anchors() {
        let budget = crate::Budget {
            max_anchors: 1,
            ..crate::Budget::default()
        };
        let yaml = "a: &a 1\nb: &b 2\nc: &c 3\n";
        let error = collect_anchor_events(yaml, "a", 0, &budget)
            .expect_err("should reject too many anchors");
        assert!(matches!(
            expect_budget_breach(error),
            BudgetBreach::Anchors { anchors } if anchors > 1
        ));
    }

    #[test]
    fn collect_anchor_events_enforces_max_total_scalar_bytes() {
        let budget = crate::Budget {
            max_total_scalar_bytes: 5,
            ..crate::Budget::default()
        };
        let yaml = "a: &a hello_world\nb: &b tiny\n";
        let error = collect_anchor_events(yaml, "a", 0, &budget)
            .expect_err("should reject when scalar bytes exceed budget");
        assert!(matches!(
            expect_budget_breach(error),
            BudgetBreach::ScalarBytes { total_scalar_bytes } if total_scalar_bytes > 5
        ));
    }

    #[cfg(feature = "comments")]
    #[test]
    fn collect_anchor_events_enforces_max_total_comment_bytes() {
        let budget = crate::Budget {
            max_total_comment_bytes: 5,
            ..crate::Budget::default()
        };
        let yaml = "#abcdef\na: &a ok\n";
        let error = collect_anchor_events(yaml, "a", 0, &budget)
            .expect_err("should reject when comment bytes exceed budget");
        assert!(matches!(
            expect_budget_breach(error),
            BudgetBreach::CommentBytes { total_comment_bytes } if total_comment_bytes > 5
        ));
    }

    #[cfg(feature = "comments")]
    #[test]
    fn collect_anchor_events_enforces_expanded_comment_bytes() {
        let budget = crate::Budget {
            max_total_comment_bytes: 8,
            ..crate::Budget::default()
        };

        let yaml = "\
base: &base
  #abcdef
  k: v
selected: &selected
  a: *base
  b: *base
";

        let error = collect_anchor_events(yaml, "selected", 0, &budget)
            .expect_err("alias-expanded comments should exceed expanded comment budget");

        assert!(matches!(
            expect_budget_breach(error),
            BudgetBreach::CommentBytes { total_comment_bytes } if total_comment_bytes > 8
        ));
    }

    #[test]
    fn collect_anchor_events_enforces_expanded_scalar_bytes() {
        let budget = crate::Budget {
            max_total_scalar_bytes: 25,
            ..crate::Budget::default()
        };

        let yaml = "\
base: &base abcdefghij
selected: &selected
  - *base
  - *base
  - *base
";

        let error = collect_anchor_events(yaml, "selected", 0, &budget)
            .expect_err("alias-expanded scalars should exceed expanded scalar budget");

        assert!(matches!(
            expect_budget_breach(error),
            BudgetBreach::ScalarBytes { total_scalar_bytes } if total_scalar_bytes > 25
        ));
    }

    #[test]
    fn anchored_text_expanded_scalar_budget_surfaces_as_budget_error() {
        let reader_bytes_read = Rc::new(Cell::new(0));
        let budget = crate::Budget {
            max_total_scalar_bytes: 25,
            ..crate::Budget::default()
        };
        let mut stack = ParserStack::new(reader_bytes_read, &budget);
        let anchored_text = "\
base: &base abcdefghij
selected: &selected
  - *base
  - *base
  - *base
"
        .to_string();
        stack.set_resolver(move |req| {
            assert_eq!(req.spec, "f.yml#selected");
            Ok(ResolvedInclude {
                id: req.spec.to_string(),
                name: req.spec.to_string(),
                source: InputSource::AnchoredText {
                    text: anchored_text.clone(),
                    anchor: "selected".to_string(),
                },
            })
        });
        push_test_str_parser(&mut stack, Parser::new_from_str("root: 1\n"), "root.yaml");

        let error = stack
            .resolve("f.yml#selected", crate::Location::UNKNOWN)
            .expect_err("expanded scalar bytes should surface as a budget error");

        assert!(
            matches!(
                error,
                crate::de_error::Error::Budget {
                    breach: BudgetBreach::ScalarBytes { total_scalar_bytes },
                    ..
                } if total_scalar_bytes > 25
            ),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn collect_anchor_events_rejects_multi_document_sources() {
        let error = collect_anchor_events(
            "first: &first 1\n---\nselected: &selected\n  user: *first\n",
            "selected",
            0,
            &crate::Budget::default(),
        )
        .expect_err("fragment collection should reject multi-document sources");
        let error = expect_fragment_message(error);

        assert!(
            error.contains("must come from a single YAML document"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn source_identity_survives_child_error_recovery_and_stream_end() {
        let reader_bytes_read = Rc::new(Cell::new(0));
        let mut stack = ParserStack::new(reader_bytes_read, &crate::Budget::default());
        push_test_str_parser(
            &mut stack,
            Parser::new_from_str("first\n---\nsecond\n"),
            "same.yaml",
        );
        push_test_str_parser(&mut stack, Parser::new_from_str("broken: [\n"), "same.yaml");

        let error = stack.by_ref().find_map(Result::err);
        assert!(error.is_some());
        assert_eq!(stack.inner.depth(), 1);
        assert_eq!(stack.current_source_id(), 2);
        assert_eq!(stack.recorded_source_chain(2).len(), 2);

        // Iteration stops until the caller skips the failed root document.
        assert!(stack.next().is_none());
        assert!(stack.proceed_next_document().unwrap());
        assert_eq!(stack.current_source_id(), 1);

        let mut scalars = Vec::new();
        let mut saw_end = false;
        while let Some(item) = stack.next() {
            let (event, _) = item.expect("the root parser remains valid");
            assert_eq!(stack.current_source_id(), 1);
            if let Event::Scalar { value, .. } = event {
                scalars.push(value);
            } else if matches!(event, Event::StreamEnd { .. }) {
                assert_eq!(stack.inner.depth(), 0);
                saw_end = true;
            }
        }
        assert_eq!(scalars, ["second"]);
        assert!(saw_end);
        assert_eq!(stack.current_source_id(), 0);
    }

    #[test]
    fn source_ids_start_from_one_and_zero_stays_unknown() {
        let reader_bytes_read = Rc::new(Cell::new(0));
        let mut stack = ParserStack::new(reader_bytes_read, &crate::Budget::default());
        assert_eq!(stack.current_source_id(), 0);
        push_test_str_parser(&mut stack, Parser::new_from_str("root: 1"), "root.yaml");
        assert_eq!(stack.current_source_id(), 1);
        push_test_str_parser(&mut stack, Parser::new_from_str("child: 2"), "child.yaml");
        assert_eq!(stack.current_source_id(), 2);
    }
    #[test]
    fn resolved_sources_retained_after_included_parser_pops() {
        let reader_bytes_read = Rc::new(Cell::new(0));
        let mut stack = ParserStack::new(reader_bytes_read, &crate::Budget::default());
        stack.set_resolver(|req| {
            assert_eq!(req.spec, "child.yaml");
            Ok(ResolvedInclude {
                id: "child.yaml".to_string(),
                name: "child.yaml".to_string(),
                source: InputSource::Text("child: 1\n".to_string()),
            })
        });
        push_test_str_parser(&mut stack, Parser::new_from_str("root: 1\n"), "root.yaml");
        assert_eq!(stack.resolved_sources.len(), 1);
        stack
            .resolve("child.yaml", crate::Location::UNKNOWN)
            .expect("child include resolves");
        assert_eq!(stack.current_source_id(), 2);
        assert_eq!(stack.resolved_sources.len(), 2);
        while stack.current_source_id() == 2 {
            let item = stack.next().expect("child parser still yields events");
            assert!(item.is_ok(), "child parser should parse successfully");
        }
        assert_eq!(stack.current_source_id(), 1);
        assert_eq!(stack.resolved_sources.len(), 2);
        assert!(stack.resolved_sources.contains_key(&1));
        assert!(stack.resolved_sources.contains_key(&2));
    }
    #[test]
    fn resolved_sources_pruned_on_next_document_start() {
        let reader_bytes_read = Rc::new(Cell::new(0));
        let mut stack = ParserStack::new(reader_bytes_read, &crate::Budget::default());
        // A stream with two documents
        push_test_str_parser(
            &mut stack,
            Parser::new_from_str("first: 1\n---\nsecond: 2\n"),
            "multi.yaml",
        );

        // Push a dummy child source ID to simulate an include during the first document
        stack.resolved_sources.insert(
            999,
            RecordedSource {
                parent_source_id: Some(1),
                name: "dummy.yaml".to_string(),
                text: None,
                include_location: crate::Location::UNKNOWN,
            },
        );
        // Read until the first document finishes and the second document starts
        let mut doc_starts = 0;
        for item in stack.by_ref() {
            if let Ok((Event::DocumentStart { .. }, _)) = item {
                doc_starts += 1;
                if doc_starts == 2 {
                    break;
                }
            }
        }
        assert_eq!(doc_starts, 2);
        // The root source (id 1) should be retained, but the dummy child (id 999) pruned
        assert!(stack.resolved_sources.contains_key(&1));
        assert!(!stack.resolved_sources.contains_key(&999));
        assert_eq!(stack.resolved_sources.len(), 1);
    }

    #[test]
    fn max_inclusion_depth_zero_disables_includes() {
        let reader_bytes_read = Rc::new(Cell::new(0));
        let budget = crate::Budget {
            max_inclusion_depth: 0,
            ..crate::Budget::default()
        };
        let mut stack = ParserStack::new(reader_bytes_read, &budget);
        stack.set_resolver(|_| {
            Ok(ResolvedInclude {
                id: "child.yaml".to_string(),
                name: "child.yaml".to_string(),
                source: InputSource::Text("child: 1\n".to_string()),
            })
        });
        push_test_str_parser(&mut stack, Parser::new_from_str("root: 1\n"), "root.yaml");

        let err = stack
            .resolve("child.yaml", crate::Location::UNKNOWN)
            .expect_err("include depth 0 should reject includes");

        assert!(matches!(
            err,
            crate::de_error::Error::Budget {
                breach: crate::budget::BudgetBreach::InclusionDepth { depth: 1 },
                ..
            }
        ));
    }

    #[test]
    fn max_inclusion_depth_allows_nested_includes_up_to_limit() {
        let reader_bytes_read = Rc::new(Cell::new(0));
        let budget = crate::Budget {
            max_inclusion_depth: 2,
            ..crate::Budget::default()
        };
        let mut stack = ParserStack::new(reader_bytes_read, &budget);
        stack.set_resolver(|req| match req.spec {
            "child.yaml" => Ok(ResolvedInclude {
                id: "child.yaml".to_string(),
                name: "child.yaml".to_string(),
                source: InputSource::Text("child: 1\n".to_string()),
            }),
            "grandchild.yaml" => Ok(ResolvedInclude {
                id: "grandchild.yaml".to_string(),
                name: "grandchild.yaml".to_string(),
                source: InputSource::Text("grandchild: 1\n".to_string()),
            }),
            other => panic!("unexpected include request: {other}"),
        });
        push_test_str_parser(&mut stack, Parser::new_from_str("root: 1\n"), "root.yaml");

        stack
            .resolve("child.yaml", crate::Location::UNKNOWN)
            .expect("first include within limit");
        stack
            .resolve("grandchild.yaml", crate::Location::UNKNOWN)
            .expect("second include within limit");

        assert_eq!(stack.current_source_id(), 3);
    }

    #[test]
    fn max_inclusion_depth_rejects_nested_include_beyond_limit() {
        let reader_bytes_read = Rc::new(Cell::new(0));
        let budget = crate::Budget {
            max_inclusion_depth: 1,
            ..crate::Budget::default()
        };
        let mut stack = ParserStack::new(reader_bytes_read, &budget);
        stack.set_resolver(|req| match req.spec {
            "child.yaml" => Ok(ResolvedInclude {
                id: "child.yaml".to_string(),
                name: "child.yaml".to_string(),
                source: InputSource::Text("child: 1\n".to_string()),
            }),
            "grandchild.yaml" => Ok(ResolvedInclude {
                id: "grandchild.yaml".to_string(),
                name: "grandchild.yaml".to_string(),
                source: InputSource::Text("grandchild: 1\n".to_string()),
            }),
            other => panic!("unexpected include request: {other}"),
        });
        push_test_str_parser(&mut stack, Parser::new_from_str("root: 1\n"), "root.yaml");

        stack
            .resolve("child.yaml", crate::Location::UNKNOWN)
            .expect("first include within limit");

        let err = stack
            .resolve("grandchild.yaml", crate::Location::UNKNOWN)
            .expect_err("second include should exceed limit");

        assert!(matches!(
            err,
            crate::de_error::Error::Budget {
                breach: crate::budget::BudgetBreach::InclusionDepth { depth: 2 },
                ..
            }
        ));
    }
}
