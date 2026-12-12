//! The log is rendered on both the input and worker threads. Read the same palette on every redraw.
use crate::meter::{self, Palette};
use crate::rich::{self, ColorSystem};
use std::sync::atomic::{AtomicBool, Ordering};

pub const NAMES: [&str; 3] = ["auto", "dark", "light"];
static LIGHT: AtomicBool = AtomicBool::new(false);
static AUTO: AtomicBool = AtomicBool::new(false);

pub fn current() -> &'static Palette {
    if LIGHT.load(Ordering::Relaxed) {
        &meter::LIGHT
    } else {
        &meter::DARK
    }
}

pub fn auto() -> bool {
    AUTO.load(Ordering::Relaxed)
}

/// Keep the last palette until the terminal actually reports another one.
pub(crate) fn follow() {
    AUTO.store(true, Ordering::Relaxed);
}

pub fn select(setting: &str) {
    AUTO.store(!matches!(setting, "dark" | "light"), Ordering::Relaxed);
    let p = meter::palette(Some(setting), std::env::var("COLORFGBG").ok().as_deref());
    LIGHT.store(!meter::is_dark(p), Ordering::Relaxed);
}

/// OSC 11 replies have one to four hex digits per channel, relative to that channel's own maximum.
fn background(value: &str) -> Option<bool> {
    let mut channels = value.strip_prefix("rgb:")?.split('/');
    let mut next = || {
        let raw = channels.next()?;
        if !(1..=4).contains(&raw.len()) || !raw.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let max = (1u32 << (raw.len() * 4)) - 1;
        Some(u32::from_str_radix(raw, 16).ok()? as f64 / max as f64)
    };
    let light = 0.2126 * next()? + 0.7152 * next()? + 0.0722 * next()? > 0.5;
    channels.next().is_none().then_some(light)
}

pub fn report(value: &str) -> bool {
    background(value).is_some_and(scheme)
}

pub(crate) fn scheme(light: bool) -> bool {
    auto() && LIGHT.swap(light, Ordering::Relaxed) != light
}

pub fn sgr(style: &str) -> Option<String> {
    sgr_for(style, ColorSystem::TrueColor)
}

pub(crate) fn sgr_for(style: &str, system: ColorSystem) -> Option<String> {
    let p = current();
    let fg = |hex| rich::fg_codes(hex, system);
    let bg = |hex| rich::background(&fg(hex));
    let on = |face, paper| format!("{};{}", fg(face), bg(paper));
    Some(match style {
        "dim" | "markdown.link_url" => fg(p.dim),
        "rule" | "markdown.hr" | "markdown.table.border" => fg(p.rule),
        "italic" | "markdown.em" => "3".into(),
        "markdown.h1" => "1;3;4".into(),
        "markdown.block_quote" => format!("3;{}", fg(p.dim)),
        "markdown.link" => format!("4;{}", fg(p.accent)),
        "bold"
        | "title"
        | "diff.file"
        | "markdown.strong"
        | "markdown.table.header"
        | "markdown.h2"
        | "markdown.h3"
        | "markdown.h4"
        | "markdown.h5"
        | "markdown.h6" => "1".into(),
        "shell" => fg(p.shell),
        "shell.bold" => format!("1;{}", fg(p.shell)),
        "accent" | "diff.hunk" => fg(p.accent),
        "accent.bold" => format!("1;{}", fg(p.accent)),
        "band" => bg(p.band),
        "selected" => format!("1;{}", on(p.accent, p.band)),
        "selected.detail" => on(p.accent, p.band),
        "search" => format!("4;{}", on(p.warn, p.band)),
        "search.current" => format!("1;4;{}", on(p.band, p.accent)),
        "diff.add" => bg(p.add_bg),
        "diff.del" => bg(p.del_bg),
        "diff.add.sign" => on(p.add, p.add_bg),
        "diff.del.sign" => on(p.del, p.del_bg),
        "err" => fg(p.err),
        "ok" => fg(p.ok),
        "warn" => fg(p.warn),
        "code" | "markdown.code" => fg(p.code),
        "syntax.str" => fg(p.string),
        "syntax.num" => fg(p.number),
        "syntax.add" => fg(p.add),
        "syntax.del" => fg(p.del),
        "markdown.s" => "9".into(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markdown_strikes_deleted_text() {
        assert_eq!(sgr_for("markdown.s", ColorSystem::TrueColor).as_deref(), Some("9"));
    }

    #[test]
    fn parse_terminal_background() {
        assert_eq!(background("rgb:0/FF/000"), Some(true));
        assert_eq!(background("rgb:ffff/0000/ffff"), Some(false));
        assert_eq!(background("rgb:80/80/80"), Some(true));
        assert_eq!(background("rgb:7f/7F/7f"), Some(false));
        for bad in ["rgb:0/0", "rgb:0/0/0/0", "rgb:+f/F/00", "rgb:/00/0000", "rgb:0/ff/FFFFF", "00/00/00"] {
            assert_eq!(background(bad), None);
        }
    }
}
