//! OSC 11 shares the terminal with ordinary keys. Ask without blocking startup or reading past the reply.
//! Crossterm returns the leading ESC ] as Alt-], and a bracketed paste as a single event of its own.
use super::{event, key_of, Event, Key, KeyCode, KeyModifiers};
use crate::theme;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{self, Write};
use std::time::{Duration, Instant};

thread_local! {
    static PENDING: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
}

pub fn refresh() {
    if theme::auto() {
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b]11;?\x1b\\");
        let _ = out.flush();
    }
}

fn key_is(e: &Event, c: char, modifiers: KeyModifiers) -> bool {
    matches!(e, Event::Key(k) if k.code == KeyCode::Char(c) && k.modifiers == modifiers)
}

fn next(wait: Option<Duration>) -> io::Result<Option<Event>> {
    if let Some(event) = PENDING.with_borrow_mut(VecDeque::pop_front) {
        return Ok(Some(event));
    }
    if let Some(w) = wait {
        if !event::poll(w)? {
            return Ok(None);
        }
    }
    event::read().map(Some)
}

pub fn key(wait: Option<Duration>) -> io::Result<Option<Key>> {
    let Some(first) = next(wait)? else { return Ok(None) };
    if matches!(first, Event::Resize(..) | Event::FocusGained) {
        refresh();
    }
    if !key_is(&first, ']', KeyModifiers::ALT) {
        return Ok(key_of(&first));
    }
    let mut pending = VecDeque::new();
    let mut report = String::new();
    let end = Instant::now() + Duration::from_millis(220);
    while report.len() <= 256 {
        let Some(event) = next(Some(end.saturating_duration_since(Instant::now())))? else { break };
        pending.push_back(event);
        let e = pending.back().unwrap();
        if key_is(e, 'g', KeyModifiers::CONTROL) || key_is(e, '\\', KeyModifiers::ALT) {
            if let Some(value) = report.strip_prefix("11;") {
                return Ok(theme::report(value).then_some(Key::Redraw));
            }
            break;
        }
        match e {
            Event::Key(k) if k.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) => break,
            Event::Key(k) => match k.code {
                KeyCode::Char(c) => report.push(c),
                _ => break,
            },
            _ => break,
        }
        if !report.starts_with("11;") && !"11;".starts_with(&report) {
            break;
        }
    }
    // Alt-] and ordinary keys that only looked like the beginning of a report are still the person's input.
    PENDING.with_borrow_mut(|p| {
        pending.append(p);
        *p = pending;
    });
    Ok(key_of(&first))
}
