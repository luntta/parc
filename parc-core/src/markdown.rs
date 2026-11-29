//! Where the code is in a Markdown body, so that parsers of parc's own syntax
//! (`[[links]]`, `![[attach:…]]`) can skip it. Follows CommonMark for fenced
//! code blocks and code spans; it is not a Markdown parser.

use std::ops::Range;

/// Byte ranges of the fenced code blocks and code spans in `body`, in order.
pub fn code_ranges(body: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut pos = 0;
    for fence in fenced_ranges(body) {
        code_spans(body, pos..fence.start, &mut ranges);
        pos = fence.end;
        ranges.push(fence);
    }
    code_spans(body, pos..body.len(), &mut ranges);
    ranges
}

/// Follows fenced code blocks line by line, for parsers that work by line.
/// A line that starts (after at most three spaces) with three or more
/// backticks or tildes opens a block; a line of the same character, at least
/// as long and with nothing after it, closes it. Other fence lines inside are
/// code. A block left open runs to the end of the text. The desktop's
/// `quote.mjs` keeps the same rule.
#[derive(Debug, Default)]
pub struct FenceTracker {
    /// The open block's fence character and length.
    open: Option<(u8, usize)>,
}

impl FenceTracker {
    /// Whether `line` (without its line ending) is code: inside a block, or
    /// one of its fences.
    pub fn is_code(&mut self, line: &str) -> bool {
        let line = line.strip_suffix('\r').unwrap_or(line);
        match (self.open, fence_marker(line)) {
            (Some((open_ch, open_len)), Some((ch, len, rest)))
                if ch == open_ch && len >= open_len && rest.trim().is_empty() =>
            {
                self.open = None;
                true
            }
            (Some(_), _) => true,
            // A backtick fence's info string can't contain a backtick.
            (None, Some((ch, len, rest))) if !(ch == b'`' && rest.contains('`')) => {
                self.open = Some((ch, len));
                true
            }
            (None, _) => false,
        }
    }

    /// Whether a block is open (the last line seen was inside one).
    pub fn in_block(&self) -> bool {
        self.open.is_some()
    }
}

/// Byte ranges of the fenced code blocks in `body`, by [`FenceTracker`]'s rule.
pub fn fenced_ranges(body: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut fences = FenceTracker::default();
    let mut start = None;
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let was_open = fences.in_block();
        if fences.is_code(line.trim_end_matches('\n')) {
            if !was_open {
                start = Some(offset);
            }
            if !fences.in_block() {
                ranges.extend(start.take().map(|s| s..offset + line.len()));
            }
        }
        offset += line.len();
    }
    ranges.extend(start.map(|s| s..body.len()));
    ranges
}

/// `(character, run length, rest of the line)` when `line` starts with a fence.
fn fence_marker(line: &str) -> Option<(u8, usize, &str)> {
    let rest = line.trim_start_matches(' ');
    if line.len() - rest.len() > 3 {
        return None;
    }
    let ch = *rest.as_bytes().first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let len = rest.bytes().take_while(|&b| b == ch).count();
    (len >= 3).then(|| (ch, len, &rest[len..]))
}

/// Adds the code spans within `within`: a run of backticks up to the next run
/// of the same length in the same paragraph. A run with no partner, or one
/// after a backslash, is plain text.
fn code_spans(body: &str, within: Range<usize>, out: &mut Vec<Range<usize>>) {
    let bytes = body.as_bytes();
    let run_end = |mut i: usize| {
        while i < within.end && bytes[i] == b'`' {
            i += 1;
        }
        i
    };
    let mut i = within.start;
    while i < within.end {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        if i > within.start && bytes[i - 1] == b'\\' {
            i += 1;
            continue;
        }
        let start = i;
        i = run_end(i);
        let len = i - start;
        let mut j = i;
        while j < within.end {
            if bytes[j] == b'\n' && blank_line_follows(bytes, j + 1, within.end) {
                break;
            }
            if bytes[j] != b'`' {
                j += 1;
                continue;
            }
            let close = run_end(j);
            if close - j == len {
                out.push(start..close);
                i = close;
                break;
            }
            j = close;
        }
    }
}

/// Whether the line starting at `from` is blank, which ends a paragraph.
fn blank_line_follows(bytes: &[u8], from: usize, end: usize) -> bool {
    bytes[from..end]
        .iter()
        .take_while(|&&b| b != b'\n')
        .all(|b| matches!(b, b' ' | b'\t' | b'\r'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(body: &str) -> Vec<&str> {
        code_ranges(body).into_iter().map(|r| &body[r]).collect()
    }

    #[test]
    fn spans_pair_runs_of_the_same_length() {
        assert_eq!(code("a `b` c"), vec!["`b`"]);
        assert_eq!(code("a ``b ` c`` d"), vec!["``b ` c``"]);
        assert_eq!(code("a `` b ` c"), Vec::<&str>::new());
    }

    #[test]
    fn a_stray_backtick_is_text() {
        // The lone backtick pairs with nothing, so the link after it is not code.
        assert_eq!(code("it's 5` long\n\nsee [[01ABCD]] and `x`"), vec!["`x`"]);
        assert_eq!(code(r"escaped \` tick [[01ABCD]] `real`"), vec!["`real`"]);
    }

    #[test]
    fn spans_stop_at_a_blank_line() {
        assert!(code("one `open\n\nlater` text").is_empty());
        assert_eq!(code("one `two\nlines` text"), vec!["`two\nlines`"]);
    }

    #[test]
    fn fences_of_either_kind_close_on_a_matching_line() {
        let body = "a\n~~~\n[[x]]\n```\nstill code\n~~~\nb `c`\n";
        assert_eq!(
            code(body),
            vec!["~~~\n[[x]]\n```\nstill code\n~~~\n", "`c`"]
        );
        let body = "````md\n```\ninner\n```\n````\nafter";
        assert_eq!(code(body), vec!["````md\n```\ninner\n```\n````\n"]);
    }

    #[test]
    fn an_unclosed_fence_runs_to_the_end() {
        assert_eq!(code("a\n```\n[[x]]"), vec!["```\n[[x]]"]);
    }

    #[test]
    fn crlf_and_indented_fences() {
        assert_eq!(
            code("a\r\n   ```\r\nx\r\n```\r\nb"),
            vec!["   ```\r\nx\r\n```\r\n"]
        );
        // Four spaces is an indented line, not a fence.
        assert!(code("    ```\nx").is_empty());
    }
}
