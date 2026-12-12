//! Conversation pane. Keep a print's source so that a new width can lay it out again. Ordinary frames only
//! visit the visible rows. The worker appends prints while the input thread scrolls and searches them.

use super::{paint, shown};
use std::sync::{Mutex, MutexGuard};

pub(crate) type Layout = Box<dyn Fn(usize, bool) -> String + Send>;

enum Source {
    Fixed(String),
    Layout(Layout),
}

struct Block {
    start: usize,
    user: bool,
    source: Source,
}

#[derive(Default)]
struct Log {
    lines: Vec<String>,
    blocks: Vec<Block>,
    width: usize,
    height: usize,
    top: usize,
    offset: usize,
    expanded: bool,
}

impl Log {
    fn count(&self) -> usize {
        self.lines.len() - usize::from(self.lines.last().is_some_and(String::is_empty))
    }

    fn append(&mut self, text: &str) {
        let mut parts = text.split('\n');
        if let (Some(first), Some(last)) = (parts.next(), self.lines.last_mut()) {
            last.push_str(first);
        }
        self.lines.extend(parts.map(str::to_string));
    }

    fn push(&mut self, user: bool, source: Source) -> usize {
        let before = self.count();
        let index = self.blocks.len();
        let start = self.lines.len() - 1;
        match &source {
            Source::Fixed(text) => self.append(text),
            Source::Layout(draw) => self.append(&draw(self.width, self.expanded)),
        }
        if self.offset > 0 {
            self.offset += self.count() - before;
        }
        self.blocks.push(Block { start, user, source });
        index
    }

    fn show(&mut self, line: usize, row: usize) {
        self.offset = self.count().saturating_add(row).saturating_sub(line + self.height);
    }

    /// Replace a suffix atomically. Use the print and the row within it as the anchor on resize. The number of
    /// lines before it can change by thousands when the terminal becomes narrower.
    fn redraw(&mut self, from: usize, start: usize) {
        let before = self.count();
        let anchor = (self.offset != 0 && !self.blocks.is_empty()).then(|| {
            let i = self.blocks.partition_point(|b| b.start <= self.top).saturating_sub(1);
            (i, self.top.saturating_sub(self.blocks[i].start))
        });
        self.lines.truncate(start);
        self.lines.push(String::new());
        for i in from..self.blocks.len() {
            self.blocks[i].start = self.lines.len() - 1;
            let text = match &self.blocks[i].source {
                Source::Fixed(text) => text.clone(),
                Source::Layout(draw) => draw(self.width, self.expanded),
            };
            self.append(&text);
        }
        if let Some((i, within)) = anchor.filter(|(i, _)| *i >= from) {
            let end = self.blocks.get(i + 1).map_or(self.count(), |b| b.start);
            let line = self.blocks[i].start;
            self.show((line + within).min(end.saturating_sub(1).max(line)), 0);
        } else if self.offset > 0 {
            self.offset = (self.offset + self.count()).saturating_sub(before);
        }
    }
}

pub struct ScreenLog(Mutex<Log>);

impl Default for ScreenLog {
    fn default() -> Self {
        Self(Mutex::new(Log { lines: vec![String::new()], width: 80, ..Log::default() }))
    }
}

impl ScreenLog {
    fn lock(&self) -> MutexGuard<'_, Log> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn write(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut log = self.lock();
        // A writer can split a line (even one UTF-8 character) across several writes.
        if let Some(Block { source: Source::Fixed(raw), .. }) = log.blocks.last_mut() {
            raw.push_str(text);
            let before = log.count();
            log.append(text);
            if log.offset > 0 {
                log.offset += log.count() - before;
            }
        } else {
            log.push(false, Source::Fixed(text.into()));
        }
    }

    pub(crate) fn print(&self, user: bool, draw: Layout) -> usize {
        self.lock().push(user, Source::Layout(draw))
    }

    pub fn lines(&self) -> Vec<String> {
        self.lock().lines.clone()
    }

    pub fn reflow(&self, width: usize) {
        let mut log = self.lock();
        if log.width != width {
            log.width = width.max(1);
            log.redraw(0, 0);
        }
    }

    pub fn scroll(&self, delta: isize) {
        let mut log = self.lock();
        log.offset = log.offset.saturating_add_signed(delta).min(log.count().saturating_sub(log.height));
    }

    pub fn page(&self, up: bool) {
        let rows = self.lock().height.saturating_sub(2).max(1) as isize;
        self.scroll(if up { rows } else { -rows });
    }

    pub fn bottom(&self) -> bool {
        std::mem::take(&mut self.lock().offset) != 0
    }

    pub fn to_message(&self, earlier: bool) -> bool {
        let mut log = self.lock();
        let mut marks = log.blocks.iter().filter(|b| b.user).map(|b| b.start);
        let line = if earlier { marks.rfind(|&n| n < log.top) } else { marks.find(|&n| n > log.top) };
        if let Some(n) = line {
            log.show(n, 0);
            true
        } else {
            !earlier && std::mem::take(&mut log.offset) != 0
        }
    }

    pub fn view(&self, height: usize) -> Vec<String> {
        let mut log = self.lock();
        log.height = height;
        let count = log.count();
        log.offset = log.offset.min(count.saturating_sub(height));
        let end = count - log.offset;
        log.top = end.saturating_sub(height);
        let mut rows: Vec<_> = log.lines[log.top..end].iter().map(|l| shown(l)).collect();
        if log.offset > 0 {
            if let Some(row) = rows.last_mut() {
                *row = paint("2", &format!("  ↓ {} newer lines · scroll down, PgDn or End", log.offset));
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paging_leaves_two_lines_of_overlap_and_new_output_keeps_the_view() {
        let log = ScreenLog::default();
        log.write("0\n1\n2\n3\n4\n5\n6\n7\n8\n9\n");
        assert_eq!(log.view(5), ["5", "6", "7", "8", "9"]);
        log.page(true);
        let rows = log.view(5);
        assert_eq!(rows[..4], ["2", "3", "4", "5"]);
        assert!(rows[4].contains("3 newer lines"));
        log.write("ten\neleven\n");
        assert_eq!(log.view(5)[..4], rows[..4]);
        log.scroll(200);
        assert_eq!(log.view(5)[0], "0");
        log.page(false);
        assert_eq!(log.view(5)[0], "3");
        assert!(log.bottom());
        assert!(!log.bottom());
        assert_eq!(log.view(2), ["ten", "eleven"]);
    }

    #[test]
    fn width_changes_keep_the_same_print_in_view_and_recompute_the_message_marks() {
        let log = ScreenLog::default();
        for i in 0..4 {
            log.print(true, Box::new(move |w, _| format!("m{i}\n{}", "more\n".repeat(100 / w))));
        }
        assert_eq!(log.view(3)[0], "more");
        assert!(log.to_message(true));
        assert_eq!(log.view(3)[0], "m2");
        log.reflow(20);
        assert_eq!(log.view(3)[0], "m2");
        assert!(log.to_message(true));
        assert_eq!(log.view(3)[0], "m1");
        assert!(log.to_message(false));
        assert_eq!(log.view(3)[0], "m2");
        log.scroll(2);
        assert_eq!(log.view(3)[0], "more");
        log.reflow(80);
        assert_eq!(log.view(3)[0], "more");
        log.bottom();
        assert!(!log.view(1)[0].contains("newer"));
        assert!(log.view(0).is_empty());
    }
}

#[cfg(test)]
mod rendering {
    use super::*;
    use crate::render::Renderer;
    use std::sync::Arc;

    #[test]
    fn reflow_rebuilds_markdown_and_user_rows_from_the_original_text() {
        let log = Arc::new(ScreenLog::default());
        let mut r = Renderer::screen(log.clone());
        r.user("one two three four five six seven", &[]);
        r.reply("Something **bold** in a reply long enough to rewrap with 你好 and a list.\n\n- yes\n- no");
        let original = log.lines();
        log.reflow(19);
        let narrow = log.lines();
        assert!(narrow.len() > original.len());
        for row in log.view(50) {
            assert!(!row.contains(['\u{2062}', '\u{2063}', '\u{2064}']));
        }
        log.reflow(80);
        assert_eq!(log.lines(), original);
        assert!(!crate::tui::scrollback(&log.lines(), 100).contains(['\u{2062}', '\u{2063}', '\u{2064}']));
    }
}
