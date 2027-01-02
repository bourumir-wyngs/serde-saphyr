//! Plain-text source windows in rustc's style.
//!
//! YAML diagnostics mark one character, plus at most one related position, in a
//! window of a few lines. Drawing just that shape keeps a general-purpose
//! snippet renderer out of every application that prints an error.

use std::ops::Range;
use unicode_width::UnicodeWidthChar;

/// Columns available for the gutter and the source text.
const OUTPUT_WIDTH: usize = 140;
/// Marks source text removed from either side of a long line.
const CUT: &str = "...";

/// Diagnostic severity, used to select the localized title label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Error,
    Note,
}

/// One labelled position in the window.
pub(super) struct Mark<'a> {
    /// Byte range of a single character, or an empty range at the end of a line.
    pub(super) span: Range<usize>,
    pub(super) label: &'a str,
}

/// A mark converted to a row and display columns.
struct Placed<'a> {
    row: usize,
    byte: usize,
    start: usize,
    end: usize,
    label: &'a str,
}

fn char_width(ch: char) -> usize {
    match ch {
        '\t' => 4,
        // `push_visible` draws these as one-column replacements.
        '\0'..='\u{1F}' | '\u{7F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => 1,
        _ => ch.width().unwrap_or(1),
    }
}

fn str_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// Append `text`, replacing characters that would break alignment or reorder the output.
fn push_visible(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '\t' => out.push_str("    "),
            '\n' => out.push('\n'),
            // The Control Pictures block lists the C0 controls in the same order.
            '\0'..='\u{1F}' => out.extend(char::from_u32(0x2400 + u32::from(ch))),
            '\u{7F}' => out.push('\u{2421}'),
            '\u{200D}' => {}
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => out.push('\u{FFFD}'),
            _ => out.push(ch),
        }
    }
}

/// Render `severity: message`, aligning the continuation lines of a multiline message.
pub(super) fn render_title(severity: &str, message: &str) -> String {
    let mut text = String::new();
    push_visible(&mut text, message);
    let indent = format!("\n{:1$}", "", str_width(severity) + 2);
    format!("{severity}: {}", text.replace('\n', &indent))
}

/// Overwrite `row` starting at column `col` and fill any gap with spaces.
fn put(row: &mut Vec<char>, col: usize, text: &str) {
    for (i, ch) in text.chars().enumerate() {
        if row.len() <= col + i {
            row.resize(col + i + 1, ' ');
        }
        row[col + i] = ch;
    }
}

/// Choose the display columns to keep when a line does not fit into `width`.
fn visible_columns(lines: &[&str], marks: &[Placed<'_>], width: usize) -> Range<usize> {
    const PADDING: usize = 6;
    let indent = |line: &&str| -> Option<usize> {
        let text = line.trim_start();
        (!text.is_empty()).then(|| {
            let blank = &line[..line.len() - text.len()];
            blank.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
        })
    };
    let span_left = marks.iter().map(|m| m.start).min().unwrap_or(0);
    let span_right = marks.iter().map(|m| m.end).max().unwrap_or(0) + PADDING;
    let label_right = marks.iter().map(|m| m.end + str_width(m.label) + 1).max();
    let label_right = label_right.unwrap_or(0) + PADDING;
    let blank = lines.iter().filter_map(indent).min().unwrap_or(0);
    let blank = blank.min(span_left).saturating_sub(PADDING);
    let span_left = span_left.saturating_sub(PADDING);

    let left = if blank > 20 { blank - 16 } else { 0 };
    let widest = lines.iter().map(|line| str_width(line)).max().unwrap_or(0);
    let right = widest.max(left);
    if right - left <= width {
        return left..right;
    }
    // Prefer to drop indentation only, then center on the marks and their labels.
    let left = if label_right >= blank && label_right - blank <= width {
        blank
    } else if label_right - span_left <= width {
        span_left.saturating_sub((width - (label_right - span_left)) / 2)
    } else if span_right - span_left <= width {
        span_left.saturating_sub((width - (span_right - span_left)) / 5 * 2)
    } else {
        return span_left..span_right;
    };
    left..left + width
}

/// Draw the visible part of `line` and return the display column where it starts.
fn put_source(
    row: &mut Vec<char>,
    col: usize,
    line: &str,
    visible: &Range<usize>,
    width: usize,
) -> usize {
    let mut text = String::new();
    push_visible(&mut text, line);
    let len = str_width(&text);
    let mut left = visible.start.min(len);
    let right = if len.saturating_sub(visible.start) <= width {
        len
    } else {
        len.min(visible.end)
    };
    let room = right.saturating_sub(left);

    let (mut skipped, mut taken) = (0, 0);
    let mut code: Vec<char> = text
        .chars()
        .skip_while(|&ch| {
            let skip = skipped < left;
            skipped += if skip { char_width(ch) } else { 0 };
            skip
        })
        .take_while(|&ch| {
            taken += char_width(ch);
            taken <= room
        })
        .collect();
    left = left.max(skipped);

    // Replace whole characters, which can be wider than one column.
    let covered = |chars: &mut dyn Iterator<Item = &char>| {
        let (mut count, mut columns) = (0, 0);
        for &ch in chars {
            count += 1;
            columns += char_width(ch);
            if columns >= CUT.len() {
                break;
            }
        }
        (count, columns)
    };
    let tail = covered(&mut code.iter().rev()).0;
    let mut shift = 0;
    if visible.start > 0 {
        let (count, columns) = covered(&mut code.iter());
        code.drain(..count);
        put(row, col, CUT);
        shift = columns;
    }
    put(row, col + shift, &code.iter().collect::<String>());
    if len > right {
        put(row, (col + shift + code.len()).saturating_sub(tail), CUT);
    }
    left
}

/// Render numbered source lines with a caret and a label under each mark.
/// The result has no trailing line break.
pub(super) fn render_window(text: &str, first_line: usize, marks: &[Mark<'_>]) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        lines.push("");
    }
    let mut placed: Vec<Placed<'_>> = Vec::with_capacity(marks.len());
    for mark in marks {
        let (mut row, mut line_start) = (0, 0);
        for (i, line) in text.split_inclusive('\n').enumerate() {
            row = i;
            if mark.span.start < line_start + line.len() {
                break;
            }
            if i + 1 < lines.len() {
                line_start += line.len();
            }
        }
        let column = |byte: usize| {
            let prefix = lines[row].get(..byte.saturating_sub(line_start));
            str_width(prefix.unwrap_or(lines[row]))
        };
        let start = column(mark.span.start);
        // An empty span, or a zero-width character, still gets one caret.
        let end = column(mark.span.end).max(start + 1);
        // Labels hang below each other from right to left.
        let byte = mark.span.start;
        let follows = |p: &&Placed<'_>| (p.start, p.byte) >= (start, byte);
        let at = placed.iter().take_while(follows).count();
        placed.insert(
            at,
            Placed {
                row,
                byte,
                start,
                end,
                label: mark.label,
            },
        );
    }

    let last_line = first_line.saturating_add(lines.len() - 1);
    let gutter = last_line.to_string().len();
    let code_col = gutter + 3;
    let width = OUTPUT_WIDTH.saturating_sub(code_col);
    let visible = visible_columns(&lines, &placed, width);

    let separator = format!("{:gutter$} |", "");
    let mut out = separator.clone();
    let mut push_row = |row: &[char]| {
        out.push('\n');
        out.extend(row);
    };
    for (i, line) in lines.iter().enumerate() {
        let mut source: Vec<char> = format!("{:>gutter$} |", first_line.saturating_add(i))
            .chars()
            .collect();
        let left = put_source(&mut source, code_col, line, &visible, width);
        push_row(&source);

        let here: Vec<&Placed<'_>> = placed.iter().filter(|mark| mark.row == i).collect();
        // A label moves below its caret when it would run into the next mark.
        let mut depths = [0; 2];
        if let [right, left] = here[..] {
            let same = right.byte == left.byte;
            let touching = right.start < left.end
                && !right.label.is_empty()
                && !(same && left.label.is_empty());
            let crowded = right.start < left.end + left.label.len() + 2
                && !left.label.is_empty()
                && (!right.label.is_empty() || left.end <= right.end);
            depths[0] = usize::from(touching);
            depths[1] = depths[0] + usize::from(crowded);
        }
        let deepest = depths[0].max(depths[1]);
        let height = match (here.len(), deepest) {
            (0, _) if i + 1 < lines.len() => 0,
            (_, 0) => 1,
            _ => deepest + 2,
        };
        let mut below = vec![separator.chars().collect::<Vec<char>>(); height];
        for (mark, &depth) in here.iter().zip(&depths) {
            let caret = (code_col + mark.start).saturating_sub(left);
            let hanging = depth > 0 && !mark.label.is_empty();
            for row in below.iter_mut().take(if hanging { depth + 1 } else { 0 }) {
                put(row, caret, "|");
            }
        }
        for (mark, &depth) in here.iter().zip(&depths) {
            let (row, column) = match depth {
                0 => (0, mark.end + 1),
                _ => (depth + 1, mark.start),
            };
            put(
                &mut below[row],
                code_col + column.saturating_sub(left),
                mark.label,
            );
        }
        for mark in &here {
            for column in mark.start..mark.end {
                put(&mut below[0], (code_col + column).saturating_sub(left), "^");
            }
        }
        for row in &below {
            push_row(row);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Mark, render_title, render_window};
    use std::ops::Range;

    // The expected text matches annotate-snippets 0.12 with its plain ASCII renderer.
    fn render(text: &str, first_line: usize, marks: &[(Range<usize>, &str)]) -> String {
        let marks: Vec<Mark<'_>> = marks
            .iter()
            .map(|(span, label)| Mark {
                span: span.clone(),
                label,
            })
            .collect();
        render_window(text, first_line, &marks)
    }

    #[test]
    fn numbers_context_lines_and_closes_the_window() {
        let text = "name: x\nenabled: maybe\nretries: 1\n";
        assert_eq!(
            render(text, 9, &[(17..18, "invalid boolean")]),
            "   |\n 9 | name: x\n10 | enabled: maybe\n   |          ^ invalid boolean\n\
             11 | retries: 1\n   |"
        );
    }

    #[test]
    fn marks_the_position_after_the_last_character() {
        assert_eq!(
            render("a: [1", 1, &[(5..5, "unexpected end")]),
            "  |\n1 | a: [1\n  |      ^ unexpected end"
        );
    }

    #[test]
    fn labels_on_one_row_hang_only_when_they_would_collide() {
        let text = "a: &x 1, b: *x\n";
        assert_eq!(
            render(text, 1, &[(12..13, "used here"), (3..4, "x")]),
            "  |\n1 | a: &x 1, b: *x\n  |    ^ x      ^ used here"
        );
        assert_eq!(
            render(text, 1, &[(12..13, "used here"), (3..4, "defined here")]),
            "  |\n1 | a: &x 1, b: *x\n  |    ^        ^ used here\n  |    |\n  |    defined here"
        );
        assert_eq!(
            render("k: v\n", 1, &[(3..4, "used here"), (3..4, "defined here")]),
            "  |\n1 | k: v\n  |    ^\n  |    |\n  |    used here\n  |    defined here"
        );
    }

    #[test]
    fn carets_follow_display_width() {
        assert_eq!(
            render("\t子: ž🎵!\n", 1, &[(12..13, "here")]),
            "  |\n1 |     子: ž🎵!\n  |            ^ here"
        );
    }

    #[test]
    fn bidi_controls_are_visible_and_a_zero_width_joiner_gets_one_caret() {
        let text = "a\u{202e}b\u{2069}\u{200d}!";
        let joiner = text.find('\u{200d}').unwrap();
        assert_eq!(
            render(text, 1, &[(joiner..joiner + '\u{200d}'.len_utf8(), "here")]),
            "  |\n1 | a\u{fffd}b\u{fffd}!\n  |     ^ here"
        );
    }

    #[test]
    fn clipping_inside_a_wide_character_keeps_the_caret_aligned() {
        let prefix = "界".repeat(75);
        let text = format!("{prefix}!{}", "語".repeat(75));
        let mark = prefix.len();
        // The left edge falls between the two columns of a character. The
        // leading dots and a space replace two whole characters (four columns).
        assert_eq!(
            render(&text, 1, &[(mark..mark + 1, "here")]),
            format!(
                "  |\n1 | ... {}!{}...\n  | {}^ here",
                "界".repeat(30),
                "語".repeat(33),
                " ".repeat(64)
            )
        );
    }

    #[test]
    fn long_lines_are_centered_on_the_mark() {
        let text = format!("{}!{}\n", "a".repeat(150), "b".repeat(150));
        assert_eq!(
            render(&text, 1, &[(150..151, "here")]),
            format!(
                "  |\n1 | ...{}!{}...\n  | {}^ here",
                "a".repeat(62),
                "b".repeat(67),
                " ".repeat(65)
            )
        );
    }

    #[test]
    fn titles_align_continuation_lines_and_show_control_characters() {
        assert_eq!(
            render_title("error", "first\nsecond\u{7}\tline"),
            "error: first\n       second\u{2407}    line"
        );
    }
}
