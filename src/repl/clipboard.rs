//! Copy a reply or one fenced block from a reply in the active, rewind-aware journal.
use crate::export;
use crate::render::Renderer;
use crate::tui::{self, Choices, ScreenLog};
use crate::util;
use std::path::Path;
use std::sync::Mutex;

fn fence(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start_matches(' ');
    if line.len() - rest.len() > 3 {
        return None;
    }
    for mark in ["\x60\x60\x60", "~~~"] {
        if let Some(lang) = rest.strip_prefix(mark).filter(|s| !s.contains('\x60')) {
            return Some((mark, lang.trim()));
        }
    }
    None
}

fn code_blocks(text: &str) -> Vec<(&str, String)> {
    let lines: Vec<_> = text.split('\n').collect();
    let mut result = vec![];
    let mut i = 0;
    while i < lines.len() {
        let start = i;
        i += 1;
        if let Some((mark, lang)) = fence(lines[start]) {
            if let Some(end) = (i..lines.len()).find(|&j| fence(lines[j]) == Some((mark, ""))) {
                result.push((lang, lines[i..end].join("\n").trim_end_matches('\n').to_string()));
                i = end + 1;
            }
        }
    }
    result
}

pub(super) fn copy(dir: &Path, log: Option<&ScreenLog>, r: &Mutex<Renderer>, arg: &str) {
    let say = |text: &str, style: &str| r.lock().unwrap().info(text, style);
    let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
    let code = what == "code";
    let nth = if code { rest } else { what };
    let Some(n) = (if nth.is_empty() { Some(1) } else { nth.parse::<usize>().ok() }) else {
        return say("Use /copy, /copy N (the Nth reply from the end) or /copy code.", "err");
    };
    let replies = export::replies(dir);
    if replies.is_empty() {
        return say("No reply to copy yet.", "dim");
    }
    if !(1..=replies.len()).contains(&n) {
        if replies.len() == 1 {
            return say("There is 1 reply to copy from.", "dim");
        }
        return say(&format!("There are {} replies to copy from.", replies.len()), "dim");
    }
    let mut text = replies[replies.len() - n].clone();
    let mut which = if n == 1 { "last reply".to_string() } else { format!("reply {n} from the end") };
    if code {
        let mut blocks = code_blocks(&text);
        if blocks.is_empty() {
            return say(&format!("No code block in the model's {which}."), "dim");
        }
        let mut pick = 0;
        if blocks.len() > 1 {
            let rows = blocks
                .iter()
                .map(|(lang, block)| {
                    let lang = if lang.is_empty() { "text" } else { lang };
                    let row = tui::fit(block.trim().lines().next().unwrap_or(""), 70);
                    (row, format!("{lang} · {} lines", block.split('\n').count()))
                })
                .collect();
            let Some(log) = log else { return say("Choose a code block on the full screen.", "dim") };
            let title = format!("From the model's {which}");
            let Some(index) = Choices::new("Copy which code block?", rows).subtitle(&title).pick(log) else { return };
            pick = index;
        }
        text = blocks.swap_remove(pick).1;
        which = format!("code block from the {which}");
    }
    tui::copy(&text);
    let size = util::commas(text.chars().count() as u64);
    say(&format!("Copied the model's {which} ({size} characters)."), "ok");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_closed_blocks_with_the_same_fence_are_copyable() {
        let text = "before\n  ~~~ rust\n  fn f() {}\n\n~~~\n    ~~~\n~~~other\ntext\n~~~\n~~~\nopen";
        assert_eq!(code_blocks(text), vec![("rust", "  fn f() {}".to_owned()), ("other", "text".to_owned())]);
        let quote = "\x60\x60\x60";
        let reply = format!("{quote}sh\nabc\n~~~\n{quote}");
        assert_eq!(code_blocks(&reply), vec![("sh", "abc\n~~~".to_owned())]);
    }
}
