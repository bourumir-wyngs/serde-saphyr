use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use annotate_snippets::{
    Annotation, AnnotationKind, Group, Level, Renderer, Snippet as AnnotateSnippet,
    renderer::DecorStyle,
};

use crate::Location;
use crate::de_error::{display_location, sanitize_message_text};
use crate::localizer::Localizer;

/// Source text and display name used to render a snippet.
#[derive(Clone, Debug)]
pub(crate) struct SnippetSource<'a> {
    /// The YAML text to render a snippet from.
    pub(crate) text: &'a str,
    /// Display path/name for the snippet header (e.g. `"<input>"`, `"config.yaml"`).
    pub(crate) path: Cow<'a, str>,
}

/// Mapping from absolute YAML line numbers (stored in [`Location`]) to the line numbering
/// used by the snippet `text`.
///
/// Most entry points render snippets against the full input (`Identity`). Reader-based
/// entry points may only have a window/fragment of the input; in that case we use `Offset`
/// to translate absolute line numbers into the fragment’s coordinates.
#[derive(Clone, Copy, Debug)]
pub(crate) enum LineMapping {
    /// The snippet text starts at line 1 (normal string-based entry points).
    Identity,
    /// The snippet text is a fragment that starts at `start_line` (1-based).
    Offset { start_line: usize },
}

const CONTEXT_LINES: usize = 2;

/// Byte offsets immediately after YAML line breaks. Use the LF of a CRLF
/// pair as its boundary so forward and backward searches agree.
pub(super) fn line_ends(bytes: &[u8]) -> impl DoubleEndedIterator<Item = usize> + '_ {
    bytes.iter().enumerate().filter_map(move |(i, &byte)| {
        let is_break = byte == b'\n' || (byte == b'\r' && bytes.get(i + 1) != Some(&b'\n'));
        is_break.then_some(i + 1)
    })
}

/// Rebuilding a full line index after every recovered error can take quadratic
/// time. Keeping the last window's line and byte offset lets us find nearby
/// snippets in constant extra space, even when a scanner error lacks a byte
/// offset or an alias points back to an earlier definition.
pub(crate) struct SnippetCursor<'a> {
    input: &'a str,
    /// One-based line at the cursor.
    line: usize,
    /// Absolute byte offset of the start of this line in `input`.
    byte_offset: usize,
    // A failed seek shouldn't scan the last line again on every later error.
    last_line: Option<usize>,
}

impl<'a> SnippetCursor<'a> {
    pub(crate) fn new(input: &'a str) -> Self {
        Self {
            input,
            line: 1,
            byte_offset: 0,
            last_line: None,
        }
    }

    /// Borrow the context around a one-based line and return its first line number.
    pub(crate) fn window(&mut self, target_line: usize) -> Option<(&'a str, usize)> {
        let start_line = target_line.saturating_sub(CONTEXT_LINES).max(1);
        if target_line == 0 || self.last_line.is_some_and(|last| start_line > last) {
            return None;
        }
        let bytes = self.input.as_bytes();
        while self.line < start_line {
            let Some(len) = line_ends(bytes.get(self.byte_offset..)?).next() else {
                self.last_line = Some(self.line);
                return None;
            };
            self.byte_offset += len;
            self.line += 1;
        }
        while self.line > start_line {
            // The first boundary in reverse is the start of the current row.
            self.byte_offset = line_ends(bytes.get(..self.byte_offset)?)
                .nth_back(1)
                .unwrap_or(0);
            self.line -= 1;
        }

        let tail = self.input.get(self.byte_offset..)?;
        let end = line_ends(tail.as_bytes())
            .nth(target_line - start_line + CONTEXT_LINES)
            .unwrap_or(tail.len());
        Some((tail.get(..end)?, start_line))
    }
}

struct SnippetWindowRows<'a> {
    relative_row: usize,
    total_lines: usize,
    window_start_row: usize,
    window_end_row: usize,
    window_start_absolute_row: usize,
    window_start: usize,
    window_text: &'a str,
    line_starts: Vec<usize>,
}

impl SnippetWindowRows<'_> {
    fn max_display_row(&self, line_offset: usize) -> usize {
        self.window_start_absolute_row
            .saturating_add(self.window_end_row)
            .saturating_sub(self.window_start_row)
            .saturating_add(line_offset)
    }
}

struct SnippetRenderWindow<'a> {
    rows: SnippetWindowRows<'a>,
    error_col: usize,
    local_start: usize,
    local_end: usize,
}

/// The definition's own stored row retains its original prefix even when other
/// rows in the alias window were horizontally cropped at storage time.
pub(crate) struct DefinitionLine<'a> {
    pub(crate) location: Location,
    pub(crate) text: &'a str,
}

struct CroppedWindow {
    text: String,
    primary: Range<usize>,
    definition: Option<Range<usize>>,
}

fn resolve_window_rows<'a>(
    text: &'a str,
    location: &Location,
    mapping: LineMapping,
) -> Result<SnippetWindowRows<'a>, usize> {
    // Map absolute YAML line to the coordinates within `text`.
    let absolute_row = location.line as usize;
    let relative_row = match mapping {
        LineMapping::Identity => absolute_row,
        LineMapping::Offset { start_line } => {
            if absolute_row < start_line {
                return Err(start_line);
            }
            absolute_row.saturating_sub(start_line).saturating_add(1)
        }
    };

    let line_starts = line_starts(text);
    if line_starts.is_empty() {
        return Err(1);
    }
    if relative_row == 0 || relative_row > line_starts.len() {
        let start_line = match mapping {
            LineMapping::Identity => 1,
            LineMapping::Offset { start_line } => start_line,
        };
        return Err(start_line);
    }

    // Render a small window around the error location:
    // - two lines before
    // - the error line
    // - two lines after
    // clipped to input boundaries.
    let total_lines = line_starts.len();
    let window_start_row = relative_row.saturating_sub(CONTEXT_LINES).max(1);
    let window_end_row = relative_row.saturating_add(CONTEXT_LINES).min(total_lines);
    let window_start_row = window_start_row.min(window_end_row);

    let window_start = line_starts[window_start_row - 1];
    let window_end = if window_end_row < total_lines {
        line_starts[window_end_row]
    } else {
        text.len()
    };
    let window_text = &text[window_start..window_end];

    // Map the window's starting line number back to absolute coordinates for display.
    let window_start_absolute_row = match mapping {
        LineMapping::Identity => window_start_row,
        LineMapping::Offset { start_line } => start_line
            .saturating_add(window_start_row)
            .saturating_sub(1),
    };

    Ok(SnippetWindowRows {
        relative_row,
        total_lines,
        window_start_row,
        window_end_row,
        window_start_absolute_row,
        window_start,
        window_text,
        line_starts,
    })
}

fn resolve_render_window<'a>(
    text: &'a str,
    location: &Location,
    mapping: LineMapping,
) -> Result<SnippetRenderWindow<'a>, usize> {
    let rows = resolve_window_rows(text, location, mapping)?;
    let col = location.column as usize;

    let Some(start) =
        line_col_to_byte_offset_with_starts(text, &rows.line_starts, rows.relative_row, col)
    else {
        return Err(rows.window_start_absolute_row);
    };

    // Create a minimal span for the primary annotation:
    // - usually one character
    // - for EOL (pointing at '\n') or EOF, use an empty span (caret-like).
    let end = match text.as_bytes().get(start) {
        Some(b'\n' | b'\r') => start,
        _ => next_char_boundary(text, start).unwrap_or(start),
    };

    let local_start = start
        .saturating_sub(rows.window_start)
        .min(rows.window_text.len());
    let local_end = end
        .saturating_sub(rows.window_start)
        .min(rows.window_text.len());

    Ok(SnippetRenderWindow {
        rows,
        error_col: col,
        local_start,
        local_end,
    })
}

/// Crop a small source window around `location` and return `(cropped_text, start_line)`.
///
/// - `cropped_text` contains a vertical window of a few lines around the error location.
/// - `start_line` is the 1-based line number in the *original* input where `cropped_text` starts.
///
/// The returned `cropped_text` is suitable for deferred snippet rendering via
/// `Snippet::new(&cropped_text, ..).with_offset(start_line)`.
#[cold]
#[inline(never)]
pub(crate) fn crop_source_window(
    text: &str,
    location: &Location,
    mapping: LineMapping,
    crop_radius: usize,
) -> (String, usize) {
    if text.is_empty() || location == &Location::UNKNOWN {
        return (String::new(), 1);
    }

    // A BOM at the beginning of a later window is part of the source text.
    let text = match mapping {
        LineMapping::Offset { start_line } if start_line > 1 => text,
        _ => text.strip_prefix('\u{FEFF}').unwrap_or(text),
    };

    let rows = match resolve_window_rows(text, location, mapping) {
        Ok(rows) => rows,
        Err(start_line) => return (String::new(), start_line),
    };
    let window_text = rows.window_text;

    // Storage-time horizontal cropping to avoid retaining huge single-line scalars.
    //
    // Important correctness constraint: later snippet rendering maps the *original* column
    // number from `Location` into a byte offset within the stored snippet text.
    // Therefore we must NOT remove bytes to the left of the error column on the error line.
    //
    // Policy:
    // - Error line: keep full prefix, truncate only the right side past `error_col + crop_radius`.
    // - Context lines: crop both sides using the same `[left_col, right_col]` window.
    let cropped = if crop_radius == 0 {
        window_text.to_owned()
    } else {
        // Avoid changing the rendered output for normal-sized inputs.
        // Only apply storage-time horizontal cropping when the vertical window contains
        // very large lines (e.g., base64 blobs / huge scalars), to reduce memory retention.
        let needs_storage_crop = window_text.len() > 16 * 1024
            || window_text.split(['\r', '\n']).any(|l| l.len() > 4 * 1024);

        // Stored regions use LF so their line numbers survive terminal sanitization.
        if !needs_storage_crop && !window_text.contains('\r') {
            return (
                sanitize_terminal_snippet_preserve_len(window_text.to_owned()),
                rows.window_start_absolute_row,
            );
        }

        let error_row = rows.relative_row;
        let error_col = location.column as usize;
        let left_col = error_col.saturating_sub(crop_radius).max(1);
        let right_col = error_col.saturating_add(crop_radius);

        let mut out = String::with_capacity(window_text.len().min(4096));
        visit_window_lines(window_text, rows.window_start_row, |window_line| {
            if !needs_storage_crop {
                out.push_str(window_line.line);
            } else if window_line.row == error_row {
                // Preserve the left prefix so `error_col` continues to map correctly.
                let end_col_excl = right_col.saturating_add(1);
                let end_byte = col_to_byte_offset_in_line(window_line.line, end_col_excl)
                    .unwrap_or(window_line.line.len());
                let right_clipped = end_byte < window_line.line.len();
                out.push_str(&window_line.line[..end_byte]);
                if right_clipped {
                    out.push('…');
                }
            } else {
                let (rendered, _crop) = crop_line_by_cols(window_line.line, left_col, right_col);
                out.push_str(&rendered);
            }

            if window_line.had_nl {
                out.push('\n');
            }
        });

        sanitize_terminal_snippet_preserve_len(out)
    };

    (cropped, rows.window_start_absolute_row)
}

/// Parameters controlling how to render a diagnostic snippet.
///
/// Bundles together:
/// - the snippet source (`text` + display `path`),
/// - how to interpret line numbers (`mapping`),
/// - and horizontal cropping policy (`crop_radius`).
#[derive(Clone, Debug)]
pub(crate) struct Snippet<'a> {
    secondary_origin: bool,
    pub(crate) source: SnippetSource<'a>,
    pub(crate) mapping: LineMapping,
    /// Lines preceding the root YAML source in an enclosing document, used only for display.
    pub(crate) line_offset: u64,
    /// Maximum number of *columns* to keep on each side of the error column when cropping
    /// very long lines. `0` effectively disables snippet rendering at higher layers.
    pub(crate) crop_radius: usize,
}

impl<'a> Snippet<'a> {
    #[inline]
    /// Create a snippet renderer configuration for a full-text source (line numbers start at 1).
    pub(crate) fn new(text: &'a str, path: impl Into<Cow<'a, str>>, crop_radius: usize) -> Self {
        Self {
            secondary_origin: false,
            source: SnippetSource {
                text,
                path: path.into(),
            },
            mapping: LineMapping::Identity,
            line_offset: 0,
            crop_radius,
        }
    }

    #[inline]
    /// Convert this snippet configuration into one that renders snippets for a text fragment.
    ///
    /// The `text` stored in this snippet is treated as starting at `start_line` (1-based)
    /// in the original YAML stream.
    pub(crate) fn with_offset(self, start_line: usize) -> Self {
        debug_assert!(start_line >= 1);
        Self {
            mapping: LineMapping::Offset { start_line },
            ..self
        }
    }

    #[inline]
    pub(crate) fn with_line_offset(self, line_offset: u64) -> Self {
        Self {
            line_offset,
            ..self
        }
    }

    pub(crate) fn with_secondary_origin(mut self) -> Self {
        self.secondary_origin = true;
        self
    }

    pub(crate) fn fmt_or_fallback(
        self,
        f: &mut fmt::Formatter<'_>,
        level: Level,
        l10n: &dyn Localizer,
        msg: &str,
        location: &Location,
    ) -> fmt::Result {
        self.fmt_annotated(f, level, l10n, Some(msg), (location, msg), None)
            .map(|_| ())
    }

    /// Write a separate anchor window to `f` using `l10n` and the supplied marker `label`.
    /// If the source cannot place `location`, write its localized coordinates instead.
    /// Returns the result of writing to the formatter.
    pub(crate) fn fmt_anchor_definition(
        self,
        f: &mut fmt::Formatter<'_>,
        l10n: &dyn Localizer,
        location: &Location,
        label: &str,
    ) -> fmt::Result {
        let displayed = display_location(*location, self.line_offset);
        let Ok(window) = resolve_render_window(self.source.text, location, self.mapping) else {
            return fmt_with_location(f, l10n, label, &displayed);
        };

        let line_offset = (displayed.line - location.line) as usize;
        let gutter_width = window.rows.max_display_row(line_offset).to_string().len();
        let prefix = snippet_window_frame_prefix(gutter_width);
        let intro = sanitize_message_text(Cow::Owned(l10n.value_comes_from_the_anchor(displayed)));
        match intro.strip_prefix("  |") {
            Some(rest) => writeln!(f, "{prefix}{rest}")?,
            None => writeln!(f, "{intro}")?,
        }

        let label = sanitize_message_text(Cow::Borrowed(label));
        let mut cropped = crop_window_text(&window, self.crop_radius, None);
        // The renderer treats the final newline as a terminator. Give the implicit
        // empty EOF row its own terminator so it can carry an annotation or context.
        if window.rows.window_end_row == window.rows.total_lines && cropped.text.ends_with('\n') {
            cropped.text.push('\n');
        }
        let start_line = window
            .rows
            .window_start_absolute_row
            .saturating_add(line_offset);
        let body = render_snippet_body(
            Level::NOTE,
            &cropped.text,
            start_line,
            cropped.primary,
            label.as_ref(),
            None,
        );
        f.write_str(&body)?;
        if body.lines().next_back().map(str::trim_start) != Some("|") {
            write!(f, "\n{prefix}")?;
        }
        Ok(())
    }

    /// Returns whether the definition was visible and rendered in the primary window.
    pub(crate) fn fmt_annotated(
        self,
        f: &mut fmt::Formatter<'_>,
        level: Level,
        l10n: &dyn Localizer,
        title_message: Option<&str>,
        primary: (&Location, &str),
        definition: Option<DefinitionLine<'_>>,
    ) -> Result<bool, fmt::Error> {
        let (location, label) = primary;
        let title_message = title_message.map(|msg| sanitize_message_text(Cow::Borrowed(msg)));
        let label = sanitize_message_text(Cow::Borrowed(label));
        let source_path = sanitize_message_text(self.source.path);

        let fallback = title_message.as_deref().unwrap_or(&label);
        if location == &Location::UNKNOWN {
            return f.write_str(fallback).map(|_| false);
        }

        let displayed_location = display_location(*location, self.line_offset);
        let Ok(window) = resolve_render_window(self.source.text, location, self.mapping) else {
            if self.secondary_origin {
                write!(
                    f,
                    " ::: {source_path}:{}:{}: {label}",
                    displayed_location.line, displayed_location.column
                )?;
                return Ok(false);
            }
            return fmt_with_location(f, l10n, fallback, &displayed_location).map(|_| false);
        };

        // Horizontal cropping (by character columns) for very long lines.
        // We crop lines in the vertical window to the same column window around the error,
        // so context lines remain aligned where possible.
        // Very short context lines that would otherwise crop to empty are left intact to
        // preserve useful context.
        let cropped = crop_window_text(&window, self.crop_radius, definition);
        let combined = cropped.definition.is_some();
        let context = cropped.definition.map(|span| {
            AnnotationKind::Primary
                .span(span)
                .label(sanitize_message_text(l10n.defined_window()))
        });
        let line_offset = (displayed_location.line - location.line) as usize;

        let start_line = window
            .rows
            .window_start_absolute_row
            .saturating_add(line_offset);
        // Match the renderer's gutter width; a trailing newline does not add a source line.
        let gutter_width = start_line
            .saturating_add(cropped.text.lines().count().saturating_sub(1))
            .to_string()
            .len();
        if let Some(msg) = title_message {
            let loc_prefix =
                sanitize_message_text(Cow::Owned(l10n.snippet_location_prefix(displayed_location)));
            let severity = if level == Level::NOTE {
                l10n.snippet_note_label()
            } else {
                l10n.snippet_error_label()
            };
            let title = Group::with_title(
                level
                    .clone()
                    .with_name(sanitize_message_text(severity))
                    .primary_title(format!("{loc_prefix}: {msg}")),
            );
            writeln!(f, "{}", SNIPPET_RENDERER.render(&[title]))?;
        }
        // A snippet path makes annotate-snippets derive the origin column from the
        // cropped span. Write the original location separately, leaving the rebased
        // span solely responsible for caret placement in the pathless snippet.
        let marker = if self.secondary_origin { ":::" } else { "-->" };
        writeln!(
            f,
            "{:>gutter_width$}{marker} {source_path}:{}:{}",
            "", displayed_location.line, displayed_location.column,
        )?;
        f.write_str(&render_snippet_body(
            level,
            &cropped.text,
            start_line,
            cropped.primary,
            label.as_ref(),
            context,
        ))?;
        Ok(combined)
    }
}

// Keep Display output free of ANSI escapes and use rustc-like caret markers.
const SNIPPET_RENDERER: Renderer = Renderer::plain().decor_style(DecorStyle::Ascii);

fn render_snippet_body(
    level: Level,
    text: &str,
    start_line: usize,
    span: Range<usize>,
    label: &str,
    context: Option<Annotation<'_>>,
) -> String {
    let snippet = AnnotateSnippet::source(text)
        .line_start(start_line)
        .fold(false)
        .annotation(AnnotationKind::Primary.span(span).label(label))
        .annotations(context);
    SNIPPET_RENDERER.render(&[Group::with_level(level).element(snippet)])
}

fn snippet_window_frame_prefix(gutter_width: usize) -> String {
    format!("{:>gutter_width$} |", "")
}

/// Print a message optionally suffixed with a localized location suffix.
///
/// Used as a fallback when snippet rendering is not possible.
fn fmt_with_location(
    f: &mut fmt::Formatter<'_>,
    l10n: &dyn Localizer,
    msg: &str,
    location: &Location,
) -> fmt::Result {
    let out = sanitize_message_text(l10n.attach_location(Cow::Borrowed(msg), *location));
    write!(f, "{out}")
}

/// Returns true if `text` contains no control characters that could mess with terminal/log output.
///
/// Keeps `\n` and `\t` (so the snippet stays readable).
/// Treats:
/// - ASCII C0 controls (0x00..=0x1F) and DEL (0x7F) as unsafe (except \n/\t)
/// - UTF-8 encoded C1 controls U+0080..U+009F (bytes: 0xC2 0x80..=0x9F) as unsafe.
pub(crate) fn is_terminal_snippet_clean(text: &str) -> bool {
    let b = text.as_bytes();

    // Fast scan for ASCII controls.
    for &x in b {
        if (x < 0x20 && x != b'\n' && x != b'\t') || x == 0x7F {
            return false;
        }
    }

    // Scan for UTF-8 encoded C1 control block: 0xC2 0x80..=0x9F
    let mut i = 0usize;
    while i + 1 < b.len() {
        if b[i] == 0xC2 && (0x80..=0x9F).contains(&b[i + 1]) {
            return false;
        }
        i += 1;
    }

    true
}

/// Sanitize snippet text for terminal/log display *without changing the byte length*.
///
/// This is important because snippet renderers tend to use byte offsets for spans.
/// We:
/// - Replace ASCII control bytes (except '\n' and '\t') and DEL with space (0x20).
/// - Replace UTF-8 encoded C1 controls (0xC2 0x80..=0x9F) with NBSP (0xC2 0xA0).
///
/// This breaks ANSI/OSC escapes by neutralizing their introducers (ESC or C1).
pub(crate) fn sanitize_terminal_snippet_preserve_len(s: String) -> String {
    let mut bytes = s.into_bytes();

    // ASCII C0 controls + DEL
    for x in &mut bytes {
        let b = *x;
        if (b < 0x20 && b != b'\n' && b != b'\t') || b == 0x7F {
            *x = b' ';
        }
    }

    // UTF-8 encoded C1 controls (U+0080..U+009F): 0xC2 0x80..=0x9F
    // Convert to NBSP (U+00A0): 0xC2 0xA0 (same length).
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        if bytes[i] == 0xC2 && (0x80..=0x9F).contains(&bytes[i + 1]) {
            bytes[i + 1] = 0xA0;
            i += 2;
            continue;
        }
        i += 1;
    }

    // This should never fail because we preserved UTF-8 validity.
    match String::from_utf8(bytes) {
        Ok(out) => out,
        Err(e) => String::from_utf8_lossy(&e.into_bytes()).into_owned(),
    }
}

struct WindowLine<'a> {
    row: usize,
    line_start_old: usize,
    line: &'a str,
    had_nl: bool,
}

fn visit_window_lines(
    window_text: &str,
    window_start_row: usize,
    mut visit: impl FnMut(WindowLine<'_>),
) -> usize {
    let mut old_pos = 0usize;
    let mut row = window_start_row;
    let mut ends = line_ends(window_text.as_bytes());

    while old_pos < window_text.len() {
        let (line_raw, had_nl, end) = match ends.next() {
            Some(end) => (&window_text[old_pos..end - 1], true, end),
            None => (&window_text[old_pos..], false, window_text.len()),
        };

        // Normalize CRLF: strip a trailing '\r' from the line content if present.
        let line = line_raw.strip_suffix('\r').unwrap_or(line_raw);

        visit(WindowLine {
            row,
            line_start_old: old_pos,
            line,
            had_nl,
        });

        old_pos = end;
        row = row.saturating_add(1);
        if !had_nl {
            break;
        }
    }

    row
}

/// Horizontally crop the snippet window by character columns and normalize line breaks.
///
/// - Crops lines of `window_text` to the same `[left_col, right_col]` window around the
///   reported error column so that context remains vertically aligned where possible.
///   Very short context lines that would otherwise crop to empty are left intact to preserve
///   useful context.
/// - Rebases the primary span and any visible definition to byte offsets in the cropped text.
/// - Normalizes CR and CRLF to LF to avoid column skew and terminal rendering issues.
fn crop_window_text(
    window: &SnippetRenderWindow<'_>,
    crop_radius: usize,
    definition: Option<DefinitionLine<'_>>,
) -> CroppedWindow {
    let rows = &window.rows;
    let window_text = rows.window_text;
    let error_row = rows.relative_row;
    let local_start = window.local_start;
    let local_end = window.local_end;
    if definition.is_none()
        && crop_radius == 0
        && !window_text.as_bytes().contains(&b'\r')
        && is_terminal_snippet_clean(window_text)
    {
        return CroppedWindow {
            text: window_text.to_owned(),
            primary: local_start..local_end,
            definition: None,
        };
    }

    let do_crop = crop_radius != 0;
    let left_col = window.error_col.saturating_sub(crop_radius).max(1);
    let right_col = window.error_col.saturating_add(crop_radius);
    let definition = definition.and_then(|def| {
        let row = (def.location.line as usize).checked_sub(rows.window_start_absolute_row)?;
        let column = def.location.column as usize;
        if row > rows.window_end_row - rows.window_start_row
            || (do_crop && !(left_col..=right_col).contains(&column))
        {
            return None;
        }
        Some((rows.window_start_row + row, def.text, column))
    });
    let mut definition_span = None;

    let mut out = String::with_capacity(window_text.len().min(4096));
    let mut new_local_start = local_start;
    let mut new_local_end = local_end;
    let mut rebased = false;

    // Iterate over lines while preserving '\n' endings (and normalizing away '\r').
    let row = visit_window_lines(window_text, rows.window_start_row, |window_line| {
        let definition = definition
            .as_ref()
            .filter(|(row, _, _)| *row == window_line.row);
        // Each region preserves the original prefix of its own annotated row.
        // Use that row when context was independently cropped at storage time.
        let line = match definition {
            Some((_, text, _)) if window_line.row != error_row => text,
            _ => window_line.line,
        };
        let line_start_old = window_line.line_start_old;
        let line_start_new = out.len();

        let (rendered_line, crop) = if do_crop {
            crop_line_by_cols(line, left_col, right_col)
        } else {
            (
                line.to_owned(),
                LineCrop {
                    start_byte: 0,
                    prefix_bytes: 0,
                },
            )
        };

        if let Some((_, _, column)) = definition {
            definition_span = col_to_byte_offset_in_line(line, *column).and_then(|byte| {
                let width = line[byte..].chars().next().map_or(0, char::len_utf8);
                let start =
                    line_start_new + crop.prefix_bytes + byte.checked_sub(crop.start_byte)?;
                Some(start..start + width)
            });
        }
        out.push_str(&rendered_line);
        if window_line.had_nl {
            out.push('\n');
        }

        if window_line.row == error_row {
            // Rebase annotation span from the old window_text to the new output.
            //
            // local_start/local_end are byte offsets into the original `window_text`.
            // Clamp into the (possibly CR-stripped) `line` slice so EOL/CRLF cases remain valid.
            let mut old_in_line_start = local_start.saturating_sub(line_start_old);
            let mut old_in_line_end = local_end.saturating_sub(line_start_old);

            // `line_raw` can be longer than `line` by exactly 1 byte (a trailing '\r').
            // Clamping to `line.len()` maps any reference to '\r' or '\n' (EOL) to the
            // end of the visible line, which matches user-facing columns.
            old_in_line_start = old_in_line_start.min(line.len());
            old_in_line_end = old_in_line_end.min(line.len());

            // Apply horizontal cropping rebase.
            old_in_line_start = old_in_line_start.saturating_sub(crop.start_byte);
            old_in_line_end = old_in_line_end.saturating_sub(crop.start_byte);

            new_local_start = line_start_new + crop.prefix_bytes + old_in_line_start;
            new_local_end = line_start_new + crop.prefix_bytes + old_in_line_end;

            // Clamp to the produced line (exclude the pushed '\n').
            let max = line_start_new + rendered_line.len();
            new_local_start = new_local_start.min(max);
            new_local_end = new_local_end.min(max);
            if new_local_end < new_local_start {
                new_local_end = new_local_start;
            }

            rebased = true;
        }
    });

    // A final line break implies a trailing empty line.
    // If the error location is on that empty line (common for EOF errors), rebase the
    // annotation span to the new end of output.
    if !rebased && window_text.ends_with(['\r', '\n']) && row == error_row {
        new_local_start = out.len();
        new_local_end = out.len();
    }

    // Final safety clamp.
    let max = out.len();
    new_local_start = new_local_start.min(max);
    new_local_end = new_local_end.min(max);
    if new_local_end < new_local_start {
        new_local_end = new_local_start;
    }

    // Before returning:
    let out = sanitize_terminal_snippet_preserve_len(out);

    CroppedWindow {
        text: out,
        primary: new_local_start..new_local_end,
        definition: definition_span,
    }
}

/// Cropping metadata for a single rendered line.
///
/// Used to rebase the annotation span after applying horizontal cropping.
#[derive(Clone, Copy, Debug)]
struct LineCrop {
    start_byte: usize,
    prefix_bytes: usize,
}

/// Crop one line by 1-based character columns.
///
/// Returns the cropped line plus enough metadata to rebase a byte-offset span from the original
/// line into the cropped output. If the line is not cropped, the returned `LineCrop` will have
/// `start_byte = 0` and `prefix_bytes = 0`.
fn crop_line_by_cols(line: &str, left_col_1: usize, right_col_1: usize) -> (String, LineCrop) {
    let line_len_cols = line.chars().count();
    if line_len_cols == 0 {
        return (
            String::new(),
            LineCrop {
                start_byte: 0,
                prefix_bytes: 0,
            },
        );
    }

    if left_col_1 <= 1 && right_col_1 >= line_len_cols {
        return (
            line.to_owned(),
            LineCrop {
                start_byte: 0,
                prefix_bytes: 0,
            },
        );
    }

    let start_col = left_col_1.min(line_len_cols + 1);
    let end_col_excl = right_col_1.saturating_add(1).min(line_len_cols + 1);

    let start_byte = col_to_byte_offset_in_line(line, start_col).unwrap_or(0);
    let end_byte = col_to_byte_offset_in_line(line, end_col_excl).unwrap_or(line.len());

    let left_clipped = start_col > 1 && start_byte > 0;
    let right_clipped = end_col_excl <= line_len_cols && end_byte < line.len();

    let mut out = String::new();
    if left_clipped {
        out.push('…');
    }
    out.push_str(&line[start_byte..end_byte]);
    if right_clipped {
        out.push('…');
    }

    let prefix_bytes = if left_clipped { '…'.len_utf8() } else { 0 };
    (
        out,
        LineCrop {
            start_byte,
            prefix_bytes,
        },
    )
}

/// Convert 1-based column to a byte offset within a single line (no newlines).
///
/// Allows pointing at EOL (col == len+1).
fn col_to_byte_offset_in_line(line: &str, col_1: usize) -> Option<usize> {
    if col_1 == 0 {
        return None;
    }
    let mut col = 1usize;
    for (i, _ch) in line.char_indices() {
        if col == col_1 {
            return Some(i);
        }
        col += 1;
    }
    if col == col_1 {
        return Some(line.len());
    }
    None
}

/// Compute byte offsets of all line starts in `source`.
///
/// Returns a vector of indices such that `starts[i]` is the byte offset of the first character
/// of line `i + 1`.
///
/// Notes:
/// - For non-empty input, this always contains at least `0`.
/// - If `source` ends with a line break, the vector includes a start at `source.len()`
///   to represent the trailing empty line.
/// - For empty input, returns an empty vector.
fn line_starts(source: &str) -> Vec<usize> {
    if source.is_empty() {
        return Vec::new();
    }

    let mut starts = vec![0usize];
    starts.extend(line_ends(source.as_bytes()));
    starts
}

/// Convert a 1-based (row, col) to a byte offset within `source`, given precomputed line starts.
///
/// Parameters:
/// - `source`: Full source text.
/// - `starts`: Output of [`line_starts`], i.e. byte indices of each line start.
/// - `row_1`: 1-based line number.
/// - `col_1`: 1-based character column within that line (Unicode scalar values; not bytes).
///
/// Returns:
/// - `Some(byte_offset)` into `source` if the coordinates are valid.
/// - `None` if `row_1`/`col_1` are invalid.
///
/// CRLF handling:
/// - If the line ends with `\r\n`, the `\r` is stripped for column computation so that columns
///   match what users typically see (and so that column `len+1` means "EOL before newline").
fn line_col_to_byte_offset_with_starts(
    source: &str,
    starts: &[usize],
    row_1: usize,
    col_1: usize,
) -> Option<usize> {
    if row_1 == 0 || col_1 == 0 {
        return None;
    }
    if starts.is_empty() {
        return None;
    }

    let row_idx = row_1 - 1;
    if row_idx >= starts.len() {
        return None;
    }

    let line_start = starts[row_idx];
    let mut line_end = if row_idx + 1 < starts.len() {
        starts[row_idx + 1].saturating_sub(1) // strip LF or lone CR
    } else {
        source.len()
    };

    // Handle CRLF: strip '\r' too so columns match what users see.
    if line_end > line_start && source.as_bytes().get(line_end - 1) == Some(&b'\r') {
        line_end -= 1;
    }

    let line = &source[line_start..line_end];
    col_to_byte_offset_in_line(line, col_1).map(|off| line_start + off)
}

/// Return the next UTF-8 character boundary after `start`.
///
/// Used to create a minimal (single-character) span for the primary annotation.
fn next_char_boundary(source: &str, start: usize) -> Option<usize> {
    if start >= source.len() {
        return None;
    }
    let s = &source[start..];
    let mut it = s.char_indices();
    let _ = it.next()?; // first char at 0
    match it.next() {
        Some((i, _)) => Some(start + i),
        None => Some(source.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::localizer::DefaultEnglishLocalizer;
    use std::fmt;

    #[test]
    fn snippet_cursor_tracks_context_in_both_directions() {
        let input = "\u{feff}α\r\nβ\r\n\u{feff}γ\nd\ne\nf\ng\nh";
        let mut cursor = SnippetCursor::new(input);
        assert_eq!(cursor.window(0), None);
        assert_eq!(cursor.window(1), Some(("\u{feff}α\r\nβ\r\n\u{feff}γ\n", 1)));
        assert_eq!(cursor.window(8), Some(("f\ng\nh", 6)));
        // An alias can request its definition after the use site.
        let (text, start_line) = cursor.window(5).unwrap();
        assert_eq!((text, start_line), ("\u{feff}γ\nd\ne\nf\ng\n", 3));
        let mapping = LineMapping::Offset { start_line };
        let location = Location::new(5, 1);
        assert_eq!(
            crop_source_window(text, &location, mapping, 64),
            (text.to_owned(), 3)
        );
        assert_eq!(
            cursor.window(2),
            Some(("\u{feff}α\r\nβ\r\n\u{feff}γ\nd\n", 1))
        );
        assert_eq!(cursor.window(20), None);
    }

    #[test]
    fn snippet_cursor_limits_indexing_to_nearby_lines() {
        for row in ["--- bad\n", "--- bad\r\n", "--- bad\r"] {
            let input = row.repeat(256);
            let mut cursor = SnippetCursor::new(&input);
            let mut bytes = 0;
            for line in 1..=256 {
                let (window, first) = cursor.window(line).unwrap();
                let start = line.saturating_sub(2).max(1);
                assert_eq!(first, start);
                assert_eq!(cursor.line, start);
                assert_eq!(cursor.byte_offset, (start - 1) * row.len());
                bytes += window.len();
            }
            // Each line occurs in at most five windows, including its own.
            assert!(bytes <= 5 * input.len());
        }
    }

    #[test]
    fn snippet_cursor_counts_mixed_breaks_and_remembers_eof() {
        let input = "a\r\nb\rc\nδ\r\r\ne\rf";
        let mut cursor = SnippetCursor::new(input);
        assert_eq!(cursor.window(7), Some(("\r\ne\rf", 5)));
        assert_eq!(cursor.window(40), None);
        assert_eq!(cursor.last_line, Some(7));
        assert_eq!(cursor.line, 7);
        assert_eq!(cursor.byte_offset, input.len() - 1);

        // Looking back at a definition must not invalidate the known end of input.
        assert_eq!(cursor.window(4), Some(("b\rc\nδ\r\r\ne\r", 2)));
        assert_eq!(cursor.window(41), None);
        assert_eq!(cursor.line, 2);
        assert_eq!(cursor.byte_offset, "a\r\n".len());
        assert_eq!(cursor.window(1), Some(("a\r\nb\rc\n", 1)));
    }

    #[test]
    fn string_iterator_preserves_snippets_after_lone_cr() {
        let input = "--- one\r--- two\r--- three\r--- four\r--- five\r--- 7";
        let mut docs = crate::iter_from_str::<u8>(input);
        for (i, expected) in input.split('\r').take(5).enumerate() {
            let error = docs.next().unwrap().unwrap_err();
            let line = i + 1;
            assert_eq!(error.location().unwrap().line(), line as u64);
            assert!(matches!(error, crate::Error::WithSnippet { regions, .. }
                if regions[0].text.lines().nth(line - regions[0].start_line) == Some(expected)));
        }
        assert_eq!(docs.next().unwrap().unwrap(), 7);
        assert!(docs.next().is_none());
    }

    #[test]
    fn recovering_string_iterator_preserves_lines_with_and_without_snippets() {
        let input = "--- bad\n--- \"\\q\"\n".repeat(128);
        for enabled in [true, false] {
            let opts = crate::options! { with_snippet: enabled };
            let mut docs = crate::iter_from_str_with_options::<u8>(&input, opts);
            for (index, expected) in input.lines().enumerate() {
                let line = index + 1;
                let error = docs.next().unwrap().unwrap_err();
                assert_eq!(error.location().unwrap().line(), line as u64);
                if let crate::Error::WithSnippet { regions, .. } = error {
                    assert!(enabled);
                    let region = &regions[0];
                    let row = line - region.start_line;
                    assert_eq!(region.text.lines().nth(row), Some(expected));
                } else {
                    assert!(!enabled);
                }
            }
            assert!(docs.next().is_none());
        }
    }

    struct SecondarySnippet<'a> {
        text: &'a str,
        location: Location,
        start_line: usize,
        msg: &'a str,
    }

    struct PrimarySnippet<'a> {
        text: &'a str,
        location: Location,
        msg: &'a str,
    }

    impl fmt::Display for PrimarySnippet<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            Snippet::new(self.text, "<test>", 8).fmt_or_fallback(
                f,
                Level::ERROR,
                &DefaultEnglishLocalizer,
                self.msg,
                &self.location,
            )
        }
    }

    impl fmt::Display for SecondarySnippet<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            Snippet::new(self.text, "<test>", 80)
                .with_offset(self.start_line)
                .fmt_anchor_definition(f, &DefaultEnglishLocalizer, &self.location, self.msg)
        }
    }

    #[test]
    fn crop_source_window_truncates_huge_error_line_on_the_right_only() {
        let text = format!("key: {}\n", "A".repeat(10_000));
        let loc = Location::new(1, 6);

        let (cropped, start_line) = crop_source_window(&text, &loc, LineMapping::Identity, 20);
        assert_eq!(start_line, 1);

        // Should not retain the full blob.
        assert!(cropped.len() < 512, "cropped len was {}", cropped.len());

        let line = cropped.lines().next().unwrap();
        assert!(line.starts_with("key: "));
        assert!(
            line.ends_with('…'),
            "expected ellipsis at end, got: {line:?}"
        );

        // The original column must still map: col 6 points at the first 'A'.
        let off = col_to_byte_offset_in_line(line, 6).expect("col 6 offset");
        assert_eq!(&line[off..off + 1], "A");
    }

    #[test]
    fn crop_source_window_crops_context_lines_on_both_sides() {
        let text = format!(
            "{}\nkey: {}\n{}\n",
            "X".repeat(10_000),
            "A".repeat(10_000),
            "Y".repeat(10_000)
        );
        let loc = Location::new(2, 6);

        let (cropped, _start_line) = crop_source_window(&text, &loc, LineMapping::Identity, 8);
        let mut lines = cropped.lines();

        let before = lines.next().unwrap();
        let error = lines.next().unwrap();
        let after = lines.next().unwrap();

        // With an error near the start of the line (col 6), `left_col` resolves to 1,
        // so context lines are expected to be right-truncated, not left-truncated.
        assert!(
            before.ends_with('…'),
            "before line not right-truncated: {before:?}"
        );
        assert!(
            after.ends_with('…'),
            "after line not right-truncated: {after:?}"
        );
        assert!(
            before.len() < 256,
            "before line too large: {}",
            before.len()
        );
        assert!(after.len() < 256, "after line too large: {}", after.len());

        // Error line must keep its left prefix for column mapping.
        assert!(error.starts_with("key: "));
    }

    #[test]
    fn crop_source_window_does_not_keep_full_context_lines_when_window_starts_past_eol() {
        let text = format!(
            "{}\nkey: {}\n{}\n",
            "X".repeat(8_000),
            "A".repeat(20_000),
            "Y".repeat(8_000)
        );
        let loc = Location::new(2, 15_000);

        let (cropped, _start_line) = crop_source_window(&text, &loc, LineMapping::Identity, 64);
        let mut lines = cropped.lines();

        let before = lines.next().unwrap();
        let _error = lines.next().unwrap();
        let after = lines.next().unwrap();

        assert_eq!(before, "…", "unexpected before line: {before:?}");
        assert_eq!(after, "…", "unexpected after line: {after:?}");
    }

    #[test]
    fn crop_source_window_sanitizes_normal_sized_windows() {
        let text = "field: \x1B]0;malicious title\x07\n";
        let loc = Location::new(1, 8);

        let (cropped, start_line) = crop_source_window(text, &loc, LineMapping::Identity, 80);

        assert_eq!(start_line, 1);
        assert_eq!(cropped.len(), text.len());
        assert!(!cropped.contains("\x1B]0;"));
        assert!(!cropped.contains('\x07'));
    }

    #[test]
    fn secondary_snippet_caret_aligns_with_two_digit_line_gutter() {
        let mut text = String::new();
        for line in 1..=12 {
            if line == 10 {
                text.push_str("key: value\n");
            } else {
                text.push_str("ctx\n");
            }
        }

        let rendered = SecondarySnippet {
            text: &text,
            location: Location::new(10, 6),
            start_line: 1,
            msg: "defined here",
        }
        .to_string();

        let source_line = rendered
            .lines()
            .find(|line| line.starts_with("10 | "))
            .expect("line 10 should be rendered");
        let caret_line = rendered
            .lines()
            .find(|line| line.contains('^'))
            .expect("caret line should be rendered");

        let value_index = source_line
            .find('v')
            .expect("source line should contain value");
        let caret_index = caret_line
            .find('^')
            .expect("caret line should contain caret");
        assert_eq!(
            caret_index, value_index,
            "caret should align with the referenced column:\n{rendered}"
        );
    }

    #[test]
    fn window_resolution_rejects_unmappable_rows_and_columns() {
        assert_eq!(
            resolve_window_rows(
                "line\n",
                &Location::new(4, 1),
                LineMapping::Offset { start_line: 5 }
            )
            .err(),
            Some(5)
        );
        assert_eq!(
            resolve_window_rows("", &Location::new(1, 1), LineMapping::Identity).err(),
            Some(1)
        );
        assert_eq!(
            resolve_window_rows("line", &Location::new(2, 1), LineMapping::Identity).err(),
            Some(1)
        );
        assert_eq!(
            resolve_window_rows(
                "line",
                &Location::new(7, 1),
                LineMapping::Offset { start_line: 5 }
            )
            .err(),
            Some(5)
        );
        assert_eq!(
            resolve_render_window("line", &Location::new(1, 99), LineMapping::Identity).err(),
            Some(1)
        );

        let newline =
            resolve_render_window("a\n", &Location::new(1, 2), LineMapping::Identity).unwrap();
        assert_eq!(newline.local_start, newline.local_end);
    }

    #[test]
    fn source_window_handles_disabled_cropping_and_invalid_locations() {
        assert_eq!(
            crop_source_window("", &Location::new(1, 1), LineMapping::Identity, 8),
            (String::new(), 1)
        );
        assert_eq!(
            crop_source_window("value", &Location::UNKNOWN, LineMapping::Identity, 8),
            (String::new(), 1)
        );
        assert_eq!(
            crop_source_window("value", &Location::new(9, 1), LineMapping::Identity, 8),
            (String::new(), 1)
        );
        assert_eq!(
            crop_source_window("value\n", &Location::new(1, 1), LineMapping::Identity, 0),
            ("value\n".to_owned(), 1)
        );
    }

    #[test]
    fn render_fallbacks_and_secondary_eof_carets_are_stable() {
        assert_eq!(
            PrimarySnippet {
                text: "value",
                location: Location::UNKNOWN,
                msg: "plain message",
            }
            .to_string(),
            "plain message"
        );
        let fallback = PrimarySnippet {
            text: "value",
            location: Location::new(9, 1),
            msg: "outside",
        }
        .to_string();
        assert!(fallback.contains("outside"));
        assert!(fallback.contains('9'));

        assert_eq!(
            SecondarySnippet {
                text: "value",
                location: Location::UNKNOWN,
                start_line: 1,
                msg: "defined here",
            }
            .to_string(),
            "defined here"
        );
        for (location, expected) in [
            (Location::new(9, 1), "defined here at line 9, column 1"),
            (Location::new(1, 9), "defined here at line 1, column 9"),
        ] {
            let rendered = SecondarySnippet {
                text: "value",
                location,
                start_line: 1,
                msg: "defined here",
            }
            .to_string();
            assert_eq!(rendered, expected);
        }

        let empty_label = SecondarySnippet {
            text: "value\n",
            location: Location::new(2, 1),
            start_line: 1,
            msg: "",
        }
        .to_string();
        assert!(empty_label.lines().any(|line| line.ends_with('^')));

        let labeled = SecondarySnippet {
            text: "value\n",
            location: Location::new(2, 1),
            start_line: 1,
            msg: "at eof",
        }
        .to_string();
        assert!(labeled.ends_with("2 |\n  | ^ at eof\n  |"), "{labeled}");
    }

    #[test]
    fn display_line_offsets_keep_primary_and_secondary_carets_on_the_original_text() {
        struct OffsetSnippet {
            location: Location,
            secondary: bool,
        }

        impl fmt::Display for OffsetSnippet {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                let text = "first: 1\nsecond: nope\n";
                if self.secondary {
                    Snippet::new(text, "<test>", 80)
                        .with_line_offset(9_999)
                        .fmt_anchor_definition(
                            f,
                            &DefaultEnglishLocalizer,
                            &self.location,
                            "invalid number",
                        )
                } else {
                    Snippet::new(text, "<test>", 80)
                        .with_line_offset(9_999)
                        .fmt_or_fallback(
                            f,
                            Level::ERROR,
                            &DefaultEnglishLocalizer,
                            "invalid number",
                            &self.location,
                        )
                }
            }
        }

        for secondary in [false, true] {
            let shifted = OffsetSnippet {
                location: Location::new(2, 9),
                secondary,
            }
            .to_string();
            assert!(shifted.contains("10000 | first: 1"), "{shifted}");
            assert!(shifted.contains("10001 | second: nope"), "{shifted}");
            assert!(shifted.contains("      |         ^"), "{shifted}");

            let included = OffsetSnippet {
                location: Location::new(2, 9).with_source_id(2),
                secondary,
            }
            .to_string();
            assert!(included.contains("2 | second: nope"), "{included}");
            assert!(!included.contains("10001"), "{included}");
        }
    }

    #[test]
    fn terminal_cleanliness_covers_ascii_and_c1_controls() {
        assert!(is_terminal_snippet_clean("clean\n\ttext"));
        assert!(!is_terminal_snippet_clean("escape\u{1b}"));
        assert!(!is_terminal_snippet_clean("c1\u{0085}"));
        assert!(is_terminal_snippet_clean("unicode é"));

        let sanitized = sanitize_terminal_snippet_preserve_len("a\u{0085}b".to_owned());
        assert_eq!(sanitized.len(), "a\u{0085}b".len());
        assert!(!sanitized.contains('\u{0085}'));
    }

    #[test]
    fn crop_and_coordinate_helpers_cover_empty_crlf_and_eof_edges() {
        for (text, location, radius, expected, span) in [
            ("abc", Location::new(1, 1), 0, "abc", 0..1),
            ("abc\r\n", Location::new(1, 4), 0, "abc\n", 3..3),
            ("abc\rδ", Location::new(2, 1), 0, "abc\nδ", 4..6),
            ("abc\r", Location::new(2, 1), 2, "abc\n", 4..4),
            ("abc\n", Location::new(2, 1), 2, "abc\n", 4..4),
        ] {
            let window = resolve_render_window(text, &location, LineMapping::Identity).unwrap();
            let cropped = crop_window_text(&window, radius, None);
            assert_eq!(cropped.text, expected);
            assert_eq!(cropped.primary, span);
        }

        assert_eq!(crop_line_by_cols("", 2, 3).0, "");
        assert_eq!(col_to_byte_offset_in_line("abc", 0), None);
        assert_eq!(col_to_byte_offset_in_line("abc", 9), None);
        assert!(line_starts("").is_empty());
        assert_eq!(line_col_to_byte_offset_with_starts("", &[], 1, 1), None);
        assert_eq!(line_col_to_byte_offset_with_starts("a", &[0], 0, 1), None);
        assert_eq!(line_col_to_byte_offset_with_starts("a", &[0], 2, 1), None);
        assert_eq!(
            line_col_to_byte_offset_with_starts("a\r\n", &[0, 3], 1, 2),
            Some(1)
        );
        assert_eq!(next_char_boundary("a", 1), None);
        assert_eq!(next_char_boundary("a", 0), Some(1));
    }
}
