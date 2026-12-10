//! Text laid out the way the Python Freehand lays it out with rich: the same cell widths and the same word
//! wrapping (`rich._wrap.divide_line` and `Text.wrap`), so a reply breaks its lines where the Python one does.
//!
//! A style is kept the way rich writes one: space-separated names from the theme ("markdown.code", "rule") or
//! plain attributes ("bold", "dim"), a later name over an earlier one. It is resolved only when a line is drawn.

use unicode_width::UnicodeWidthChar;

/// A run of text in one style.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seg {
    pub text: String,
    pub style: String,
}

/// One row of the screen, as runs of styled text.
pub type Line = Vec<Seg>;

pub fn seg(text: impl Into<String>, style: impl Into<String>) -> Seg {
    Seg { text: text.into(), style: style.into() }
}

/// The style of text drawn in *inner* inside something drawn in *outer*.
pub fn under(outer: &str, inner: &str) -> String {
    match (outer.is_empty(), inner.is_empty()) {
        (true, _) => inner.to_string(),
        (_, true) => outer.to_string(),
        _ => format!("{outer} {inner}"),
    }
}

/// The cells a character takes on the terminal, as rich counts them: control characters take none.
pub fn char_cells(c: char) -> usize {
    let cp = c as u32;
    if (1..32).contains(&cp) || (0x7f..0xa0).contains(&cp) {
        return 0;
    }
    c.width().unwrap_or(0)
}

pub fn cell_len(text: &str) -> usize {
    text.chars().map(char_cells).sum()
}

pub fn line_len(line: &[Seg]) -> usize {
    line.iter().map(|s| cell_len(&s.text)).sum()
}

pub fn plain(line: &[Seg]) -> String {
    line.iter().map(|s| s.text.as_str()).collect()
}

fn push(line: &mut Line, text: &str, style: &str) {
    if !text.is_empty() {
        line.push(seg(text, style));
    }
}

/// *text* cut into lines at each newline; a newline at the end leaves an empty last line (rich's
/// `Text.split("\n", allow_blank=True)`).
pub fn split_lines(text: &[Seg]) -> Vec<Line> {
    let mut lines: Vec<Line> = vec![vec![]];
    for s in text {
        for (i, part) in s.text.split('\n').enumerate() {
            if i > 0 {
                lines.push(vec![]);
            }
            push(lines.last_mut().unwrap(), part, &s.style);
        }
    }
    lines
}

/// Tabs turned into spaces up to the next stop every *size* cells (rich's `Text.expand_tabs`).
pub fn expand_tabs(line: &[Seg], size: usize) -> Line {
    if !line.iter().any(|s| s.text.contains('\t')) {
        return line.to_vec();
    }
    let mut out = vec![];
    let mut at = 0;
    for s in line {
        let mut text = String::new();
        for c in s.text.chars() {
            if c == '\t' {
                text.push(' ');
                at += 1;
                let spaces = (size - at % size) % size;
                text.push_str(&" ".repeat(spaces));
                at += spaces;
            } else {
                text.push(c);
                at += char_cells(c);
            }
        }
        push(&mut out, &text, &s.style);
    }
    out
}

/// The words of a line as rich's `_wrap.words` finds them (`\s*\S+\s*`): the char offsets of each word with
/// the spaces after it, the first one also with the spaces before it.
fn words(chars: &[char]) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        let mut j = i;
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        if j == chars.len() {
            break;
        }
        while j < chars.len() && !chars[j].is_whitespace() {
            j += 1;
        }
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        out.push((i, j));
        i = j;
    }
    out
}

fn cells_of(chars: &[char]) -> usize {
    chars.iter().map(|&c| char_cells(c)).sum()
}

fn trimmed(chars: &[char]) -> &[char] {
    let mut n = chars.len();
    while n > 0 && chars[n - 1].is_whitespace() {
        n -= 1;
    }
    &chars[..n]
}

/// The lengths, in chars, of the pieces *chars* is cut into so that each fits in *width* cells (rich's
/// `cells.chop_cells`).
fn chop_cells(chars: &[char], width: usize) -> Vec<usize> {
    let mut pieces = vec![0];
    let mut total = 0;
    for &c in chars {
        let w = char_cells(c);
        if total + w > width {
            pieces.push(1);
            total = w;
        } else {
            *pieces.last_mut().unwrap() += 1;
            total += w;
        }
    }
    pieces
}

/// Where rich breaks a line to fit *width* cells (`_wrap.divide_line`): the char offsets the next lines start at.
pub fn divide_line(chars: &[char], width: usize, fold: bool) -> Vec<usize> {
    let mut breaks = vec![];
    let mut offset = 0isize;
    for (start, end) in words(chars) {
        let word = &chars[start..end];
        let length = cells_of(trimmed(word)) as isize;
        if width as isize - offset >= length {
            offset += cells_of(word) as isize;
        } else if length > width as isize {
            if fold {
                let pieces = chop_cells(word, width);
                let (mut start, mut at) = (start, 0);
                for (k, &n) in pieces.iter().enumerate() {
                    if start > 0 {
                        breaks.push(start);
                    }
                    if k + 1 == pieces.len() {
                        offset = cells_of(&word[at..at + n]) as isize;
                    } else {
                        start += n;
                    }
                    at += n;
                }
            } else {
                if start > 0 {
                    breaks.push(start);
                }
                offset = cells_of(word) as isize;
            }
        } else if offset > 0 && start > 0 {
            breaks.push(start);
            offset = cells_of(word) as isize;
        }
    }
    breaks
}

/// *line* cut at the char offsets *at* (rich's `Text.divide`).
fn divide(line: &[Seg], at: &[usize]) -> Vec<Line> {
    let mut out: Vec<Line> = vec![vec![]];
    let mut cuts = at.iter().copied().peekable();
    let mut pos = 0;
    for s in line {
        let mut rest = s.text.as_str();
        loop {
            let n = rest.chars().count();
            match cuts.peek() {
                Some(&c) if c < pos + n => {
                    let byte = rest.char_indices().nth(c - pos).map_or(rest.len(), |(b, _)| b);
                    push(out.last_mut().unwrap(), &rest[..byte], &s.style);
                    out.push(vec![]);
                    rest = &rest[byte..];
                    pos = c;
                    cuts.next();
                }
                _ => {
                    push(out.last_mut().unwrap(), rest, &s.style);
                    pos += n;
                    break;
                }
            }
        }
    }
    out
}

/// *line* without its last *n* chars.
fn crop_chars(mut line: Line, mut n: usize) -> Line {
    while n > 0 {
        let Some(last) = line.last_mut() else { break };
        let len = last.text.chars().count();
        if len <= n {
            n -= len;
            line.pop();
        } else {
            let keep = last.text.char_indices().nth(len - n).map_or(0, |(b, _)| b);
            last.text.truncate(keep);
            n = 0;
        }
    }
    line
}

/// Spaces at the end of *line* beyond *size* chars taken off (rich's `Text.rstrip_end`).
fn rstrip_end(line: Line, size: usize) -> Line {
    let text = plain(&line);
    let len = text.chars().count();
    if len <= size {
        return line;
    }
    let spaces = text.chars().rev().take_while(|c| c.is_whitespace()).count();
    crop_chars(line, spaces.min(len - size))
}

/// *line* cut to *width* cells; a wide character the edge would split becomes a space (rich's `Text.truncate`).
pub fn truncate(line: Line, width: usize) -> Line {
    if line_len(&line) <= width {
        return line;
    }
    let mut out = vec![];
    let mut used = 0;
    for s in line {
        let mut text = String::new();
        for c in s.text.chars() {
            let w = char_cells(c);
            if used + w > width {
                if used < width {
                    text.push(' ');
                    used = width;
                }
                break;
            }
            text.push(c);
            used += w;
        }
        push(&mut out, &text, &s.style);
        if used >= width {
            break;
        }
    }
    out
}

/// Lines of *text* at most *width* cells wide, broken where rich's `Text.wrap` breaks them (overflow "fold"): at
/// each newline, and before a word that no longer fits; a word longer than a line is cut. Spaces at the end of a
/// line stay, up to the width. Tabs stop every *tab_size* cells.
pub fn wrap_tabs(text: &[Seg], width: usize, tab_size: usize) -> Vec<Line> {
    let width = width.max(1);
    let mut out = vec![];
    for line in split_lines(text) {
        let line = expand_tabs(&line, tab_size);
        let chars: Vec<char> = plain(&line).chars().collect();
        let at = divide_line(&chars, width, true);
        for piece in divide(&line, &at) {
            out.push(truncate(rstrip_end(piece, width), width));
        }
    }
    out
}

/// [`wrap_tabs`] with rich's console default of a tab stop every 8 cells.
pub fn wrap(text: &[Seg], width: usize) -> Vec<Line> {
    wrap_tabs(text, width, 8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str, width: usize) -> Vec<String> {
        wrap(&[seg(text, "")], width).iter().map(|l| plain(l)).collect()
    }

    #[test]
    fn wraps_before_the_word_that_does_not_fit() {
        assert_eq!(lines("one two three four", 9), ["one two ", "three ", "four"]);
        assert_eq!(lines("a\n\nb", 9), ["a", "", "b"]);
        assert_eq!(lines("", 9), [""]);
    }

    #[test]
    fn a_word_longer_than_the_line_is_cut() {
        assert_eq!(lines("ab abcdefghij", 4), ["ab ", "abcd", "efgh", "ij"]);
    }

    #[test]
    fn styles_follow_their_text_across_lines() {
        let out = wrap(&[seg("one ", "a"), seg("two three", "b")], 8);
        assert_eq!(out, vec![vec![seg("one ", "a"), seg("two ", "b")], vec![seg("three", "b")]]);
    }

    #[test]
    fn wide_characters_take_two_cells() {
        assert_eq!(cell_len("日本"), 4);
        assert_eq!(lines("日本語の文", 4), ["日本", "語の", "文"]);
    }
}
