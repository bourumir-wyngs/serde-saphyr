//! Oracles for error values and source locations.
//!
//! Two properties are checked here on behalf of every target:
//!
//! - a location reported for a known input describes that input: its offsets
//!   lie inside the text, byte and character offsets agree, and line and
//!   column match the line breaks preceding it;
//! - whatever an error is rendered with, the result cannot carry terminal
//!   control characters from the YAML, a formatter or a localizer.

use std::borrow::Cow;
use std::error::Error as StdError;

use serde_saphyr::localizer::Localizer;
use serde_saphyr::{
    DefaultMessageFormatter, Error, Location, MessageFormatter, SnippetMode, UserMessageFormatter,
};

/// The input text with the indexes needed to verify many locations cheaply.
pub struct Text<'a> {
    text: &'a str,
    /// Byte offset of every character, followed by the length of the text.
    char_starts: Vec<usize>,
    /// Character index at which every line starts. A CR LF pair, a lone CR
    /// and a lone LF each end a line; YAML 1.2 has no other line breaks.
    line_starts: Vec<usize>,
}

impl<'a> Text<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut char_starts = Vec::with_capacity(text.len() + 1);
        let mut line_starts = vec![0];
        let mut previous = '\0';
        for (index, (offset, ch)) in text.char_indices().enumerate() {
            char_starts.push(offset);
            match ch {
                // The line started by the CR of a CR LF pair begins after the LF.
                '\n' if previous == '\r' => *line_starts.last_mut().unwrap() = index + 1,
                '\n' | '\r' => line_starts.push(index + 1),
                _ => {}
            }
            previous = ch;
        }
        char_starts.push(text.len());
        Self {
            text,
            char_starts,
            line_starts,
        }
    }

    pub fn as_str(&self) -> &'a str {
        self.text
    }

    fn char_count(&self) -> usize {
        self.char_starts.len() - 1
    }

    /// Panic unless `location` is unknown, belongs to another source, or is a
    /// correct description of a position in this text.
    #[track_caller]
    pub fn check_location(&self, what: &str, location: Location) {
        // Source 1 is the root input; larger ids name included sources.
        if location == Location::UNKNOWN || location.source_id() > 1 {
            return;
        }
        let fail = |problem: &str| -> ! {
            panic!(
                "{what}: {problem}\n--- location ---\n{location:?}\n--- input ---\n{:?}",
                self.text
            )
        };
        let span = location.span();
        let (Ok(offset), Ok(len)) = (usize::try_from(span.offset()), usize::try_from(span.len()))
        else {
            fail("span does not fit the address space")
        };

        if location.line() == 0 || location.column() == 0 {
            fail("line and column are 1-based");
        }
        let chars = self.char_count();
        // An error at the end of the input may point one character past it.
        if offset > chars || len > chars + 1 - offset {
            fail("character span lies outside the input");
        }

        if let (Some(byte_offset), Some(byte_len)) = (span.byte_offset(), span.byte_len()) {
            let (Ok(start), Ok(byte_len)) =
                (usize::try_from(byte_offset), usize::try_from(byte_len))
            else {
                fail("byte span does not fit the address space")
            };
            let Some(covered) = start
                .checked_add(byte_len)
                .and_then(|end| self.text.get(start..end))
            else {
                fail("byte span is outside the input or splits a character")
            };
            if self.char_starts[offset] != start {
                fail("byte offset and character offset name different positions");
            }
            if covered.chars().count() != len {
                fail("byte length and character length cover different text");
            }
        } else if span.byte_offset().is_some() != span.byte_len().is_some() {
            fail("byte offset and byte length must be reported together");
        }

        let line = self.line_starts.partition_point(|start| *start <= offset);
        if u64::try_from(line) != Ok(location.line()) {
            fail(&format!("expected line {line}"));
        }
        // The scanner skips a byte order mark without advancing the column, so
        // every BOM before the position on its line may be missing from it.
        let line_start = self.line_starts[line - 1];
        let prefix = &self.text[self.char_starts[line_start]..self.char_starts[offset]];
        let widest = offset - line_start + 1;
        let narrowest = widest - prefix.matches('\u{feff}').count();
        let column = location.column();
        if !u64::try_from(narrowest).is_ok_and(|narrowest| narrowest <= column)
            || !u64::try_from(widest).is_ok_and(|widest| column <= widest)
        {
            fail(&format!("expected column {narrowest}..={widest}"));
        }
    }

    /// Check every location an error exposes against this text.
    #[track_caller]
    pub fn check_error_locations(&self, error: &Error) {
        if let Some(location) = error.location() {
            self.check_location("Error::location", location);
        }
        if let Some(locations) = error.locations() {
            self.check_location("Error::locations (reference)", locations.reference_location);
            self.check_location("Error::locations (defined)", locations.defined_location);
        }
    }
}

/// Panic if `rendered` could alter a terminal or forge log lines.
///
/// Line feeds and tabs are layout; every other C0, DEL or C1 control
/// character must have been neutralized by the renderer.
#[track_caller]
pub fn assert_terminal_safe(what: &str, rendered: &str) {
    if let Some(ch) = rendered
        .chars()
        .find(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
    {
        panic!("{what} contains the control character {ch:?}:\n{rendered:?}");
    }
}

/// Exercise the accessors every error must support without panicking, and
/// check that its default rendering is terminal-safe.
#[track_caller]
pub fn check_error(error: &Error) {
    assert_terminal_safe("Display", &error.to_string());
    assert_terminal_safe(
        "Display without snippet",
        &error.without_snippet().to_string(),
    );
    let original = error.original_error();
    assert!(
        !matches!(
            original,
            Error::WithSnippet { .. } | Error::AliasError { .. }
        ),
        "original_error() returned a wrapper: {original:?}"
    );
    let _ = error.budget_breach();
    let _ = format!("{error:?}");

    let mut source = error.source();
    let mut depth = 0;
    while let Some(cause) = source {
        let _ = cause.to_string();
        depth += 1;
        assert!(depth <= 64, "error source chain does not terminate");
        source = cause.source();
    }
}

/// A formatter whose message tries to inject terminal escapes and extra lines.
struct HostileFormatter;

const HOSTILE: &str = "\u{1b}[2Jforged\r\nline\u{7}\u{9b}31m\u{2028}\u{0}";

impl MessageFormatter for HostileFormatter {
    fn localizer(&self) -> &dyn Localizer {
        &HostileLocalizer
    }

    fn format_message<'a>(&self, _error: &'a Error) -> Cow<'a, str> {
        Cow::Borrowed(HOSTILE)
    }
}

/// A localizer whose labels try the same injection as [`HostileFormatter`].
struct HostileLocalizer;

impl Localizer for HostileLocalizer {
    fn attach_location<'a>(&self, base: Cow<'a, str>, location: Location) -> Cow<'a, str> {
        Cow::Owned(format!("{base}{HOSTILE}{}", location.line()))
    }

    fn snippet_error_label(&self) -> Cow<'static, str> {
        Cow::Borrowed(HOSTILE)
    }

    fn snippet_note_label(&self) -> Cow<'static, str> {
        Cow::Borrowed(HOSTILE)
    }

    fn unnamed_str_source(&self) -> Cow<'_, str> {
        Cow::Borrowed(HOSTILE)
    }

    fn unnamed_reader_source(&self) -> Cow<'_, str> {
        Cow::Borrowed(HOSTILE)
    }

    fn defined(&self) -> Cow<'static, str> {
        Cow::Borrowed(HOSTILE)
    }

    fn defined_here(&self) -> Cow<'static, str> {
        Cow::Borrowed(HOSTILE)
    }

    fn value_used_here(&self) -> Cow<'static, str> {
        Cow::Borrowed(HOSTILE)
    }

    fn defined_window(&self) -> Cow<'static, str> {
        Cow::Borrowed(HOSTILE)
    }

    fn error_here(&self) -> Cow<'static, str> {
        Cow::Borrowed(HOSTILE)
    }

    fn alias_defined_at(&self, _defined: Location) -> String {
        HOSTILE.to_owned()
    }

    fn alias_used_at(&self, _used: Location) -> String {
        HOSTILE.to_owned()
    }

    fn value_comes_from_the_anchor(&self, _defined: Location) -> String {
        HOSTILE.to_owned()
    }

    fn snippet_location_prefix(&self, _location: Location) -> String {
        HOSTILE.to_owned()
    }
}

/// A benign localizer: it keeps the English defaults for everything except
/// the location suffix, so both built-in formatters run with a custom one.
struct TersePositions;

impl Localizer for TersePositions {
    fn attach_location<'a>(&self, base: Cow<'a, str>, location: Location) -> Cow<'a, str> {
        if location == Location::UNKNOWN {
            base
        } else {
            Cow::Owned(format!(
                "{base} [{}:{}]",
                location.line(),
                location.column()
            ))
        }
    }
}

const LINE_OFFSETS: [u64; 4] = [0, 1, 9_999, u64::MAX];
const SOURCE_NAMES: [Option<&str>; 4] = [
    None,
    Some(""),
    Some("config.yaml"),
    Some("evil\u{1b}]0;title\u{7}\r\n.yaml"),
];

/// Render `error` in one of the supported ways, chosen by `selector`, and
/// check that the result is terminal-safe. `source` is the text the error was
/// produced from, when the target still has it.
///
/// One input renders a few variants rather than all of them; the selector
/// lets the fuzzer reach every combination while keeping executions fast.
#[track_caller]
pub fn render(error: &Error, source: Option<&str>, selector: u8) {
    let developer = DefaultMessageFormatter;
    let user = UserMessageFormatter;
    let developer_terse = developer.with_localizer(&TersePositions);
    let user_terse = user.with_localizer(&TersePositions);
    let formatters: [(&str, &dyn MessageFormatter); 5] = [
        ("developer", &developer),
        ("user", &user),
        ("developer with localizer", &developer_terse),
        ("user with localizer", &user_terse),
        ("hostile", &HostileFormatter),
    ];
    let (name, formatter) = formatters[usize::from(selector) % formatters.len()];
    let snippets = if selector & 0x08 == 0 {
        SnippetMode::Auto
    } else {
        SnippetMode::Off
    };
    let options = serde_saphyr::render_options! {
        formatter: formatter,
        snippets: snippets,
        line_offset: LINE_OFFSETS[usize::from(selector >> 4) % LINE_OFFSETS.len()],
        source_name: SOURCE_NAMES[usize::from(selector >> 6) % SOURCE_NAMES.len()],
    };

    let rendered = error.render_with_options(options);
    assert_terminal_safe(name, &rendered);
    let mut appended = String::from("prefix: ");
    error
        .render_to(&mut appended, options)
        .expect("writing to a String cannot fail");
    assert_eq!(
        appended.strip_prefix("prefix: "),
        Some(rendered.as_str()),
        "render_to and render_with_options disagree ({name})"
    );
    assert_terminal_safe(
        "render_with_formatter",
        &error.render_with_formatter(formatter),
    );
    assert_eq!(
        error.render(),
        error.to_string(),
        "render() must match Display"
    );

    if let Some(source) = source {
        render_miette(error, source, options, name);
    }
}

/// Convert the error to a `miette` report and render it without colors.
#[track_caller]
fn render_miette(
    error: &Error,
    source: &str,
    options: serde_saphyr::RenderOptions<'_>,
    name: &str,
) {
    let file = "evil\u{1b}[31m\n.yaml";
    let report = serde_saphyr::miette::to_miette_report_with_options(error, source, file, options);
    assert_terminal_safe("miette headline", &report.to_string());

    let mut rendered = String::new();
    miette::GraphicalReportHandler::new_themed(miette::GraphicalTheme::unicode_nocolor())
        .render_report(&mut rendered, report.as_ref())
        .expect("writing to a String cannot fail");
    assert_terminal_safe(&format!("miette report ({name})"), &rendered);

    let mut narrated = String::new();
    miette::NarratableReportHandler::new()
        .render_report(&mut narrated, report.as_ref())
        .expect("writing to a String cannot fail");
    assert_terminal_safe(&format!("narrated miette report ({name})"), &narrated);
}
