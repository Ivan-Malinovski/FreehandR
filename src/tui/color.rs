//! Keep layouts in RGB. Map only the changed screen rows to the terminal's requested color depth.
use crate::rich::ColorSystem;
use regex::Regex;
use std::sync::LazyLock;

type Rgb = [i32; 3];
type Depth = Option<ColorSystem>;

fn depth(env: impl Fn(&str) -> String) -> Depth {
    if !env("NO_COLOR").is_empty() {
        return None;
    }
    match env("PROMPT_TOOLKIT_COLOR_DEPTH").as_str() {
        "DEPTH_1_BIT" => None,
        "DEPTH_4_BIT" => Some(ColorSystem::Standard),
        "DEPTH_8_BIT" => Some(ColorSystem::EightBit),
        "DEPTH_24_BIT" => Some(ColorSystem::TrueColor),
        _ => match env("TERM").to_ascii_lowercase().as_str() {
            "dumb" | "unknown" => None,
            "linux" | "eterm-color" => Some(ColorSystem::Standard),
            _ => Some(ColorSystem::EightBit),
        },
    }
}

pub(super) fn screen(row: &str) -> std::borrow::Cow<'_, str> {
    static DEPTH: LazyLock<Depth> = LazyLock::new(|| depth(|k| std::env::var(k).unwrap_or_default()));
    adapt(row, *DEPTH)
}

/// The conversation is rendered by Rich first. Full-screen input and search highlighting use the
/// prompt_toolkit palette, while the scrollback retains the log's original colors.
pub(super) fn log(text: &str) -> std::borrow::Cow<'_, str> {
    static SYSTEM: LazyLock<Depth> = LazyLock::new(|| {
        crate::rich::color_system(|k| std::env::var(k).ok())
            .filter(|_| std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()))
    });
    convert(text, *SYSTEM, true)
}

fn distance([r, g, b]: Rgb, [x, y, z]: Rgb) -> i32 {
    (r - x).pow(2) + (g - y).pow(2) + (b - z).pow(2)
}

/// The nearest point of the 6×6×6 cube, or a closer gray. Skip the user's configurable first 16 colors.
fn indexed(rgb: Rgb) -> i32 {
    const STEPS: [i32; 6] = [0, 95, 135, 175, 215, 255];
    let nearest = |v: i32| STEPS.iter().enumerate().min_by_key(|(_, n)| (v - **n).abs()).unwrap().0;
    let cube = rgb.map(nearest);
    let gray = ((rgb.iter().sum::<i32>() - 24 + 14) / 30).clamp(0, 23);
    if distance(rgb, [8 + 10 * gray; 3]) < distance(rgb, cube.map(|i| STEPS[i])) {
        232 + gray
    } else {
        16 + (36 * cube[0] + 6 * cube[1] + cube[2]) as i32
    }
}

fn basic(rgb: Rgb, exclude: Option<i32>) -> i32 {
    const COLORS: [(i32, Rgb); 16] = [
        (30, [0, 0, 0]),
        (37, [229; 3]),
        (90, [127; 3]),
        (97, [255; 3]),
        (31, [205, 0, 0]),
        (32, [0, 205, 0]),
        (33, [205, 205, 0]),
        (34, [0, 0, 205]),
        (35, [205, 0, 205]),
        (36, [0, 205, 205]),
        (91, [255, 0, 0]),
        (92, [0, 255, 0]),
        (93, [255, 255, 0]),
        (94, [0, 0, 255]),
        (95, [255, 0, 255]),
        (96, [0, 255, 255]),
    ];
    let saturated = rgb.iter().max().unwrap() - rgb.iter().min().unwrap() > 15;
    COLORS
        .iter()
        .filter(|(code, _)| Some(*code) != exclude && !(saturated && matches!(code, 30 | 97)))
        .min_by_key(|(_, c)| distance(rgb, *c))
        .unwrap()
        .0
}

fn palette(n: u8) -> Rgb {
    const SCALE: [i32; 6] = [0, 95, 135, 175, 215, 255];
    match n {
        0..=15 => [0; 3], // Rich uses the short ANSI codes for these.
        16..=231 => {
            let i = usize::from(n - 16);
            [SCALE[i / 36], SCALE[(i / 6) % 6], SCALE[i % 6]]
        }
        _ => [8 + 10 * i32::from(n - 232); 3],
    }
}

fn adapt(text: &str, system: Depth) -> std::borrow::Cow<'_, str> {
    convert(text, system, false)
}

fn convert(text: &str, system: Depth, log: bool) -> std::borrow::Cow<'_, str> {
    if !text.contains('\x1b') || system == Some(ColorSystem::TrueColor) && (log || !text.contains(";5;")) {
        return text.into();
    }
    static SGR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[([0-9;]+)m").unwrap());
    SGR.replace_all(text, |m: &regex::Captures<'_>| {
        let mut out = vec![];
        let mut fields = m[1].split(';');
        let mut foreground = None;
        while let Some(field) = fields.next() {
            if field != "38" && field != "48" {
                if system.is_some() || !matches!(field.parse::<u8>(), Ok(30..=37 | 40..=47 | 90..=97 | 100..=107)) {
                    out.push(field.to_owned());
                }
                continue;
            }
            let rgb = match fields.next() {
                Some("2") => {
                    std::array::from_fn(|_| fields.next().and_then(|s| s.parse::<u8>().ok()).unwrap_or(0) as i32)
                }
                Some("5") => {
                    let Some(n) = fields.next().and_then(|n| n.parse::<u8>().ok()) else { continue };
                    if system.is_none() {
                        continue;
                    }
                    if log || n < 16 || system == Some(ColorSystem::EightBit) {
                        out.push(format!("{field};5;{n}"));
                        continue;
                    }
                    palette(n)
                }
                _ => continue,
            };
            let Some(system) = system else { continue };
            let code = if log || system == ColorSystem::TrueColor {
                let fg = crate::rich::rgb_codes(rgb.map(i64::from), system);
                if field == "38" {
                    fg
                } else {
                    crate::rich::background(&fg)
                }
            } else if system == ColorSystem::EightBit {
                format!("{field};5;{}", indexed(rgb))
            } else if field == "38" {
                let code = basic(rgb, None);
                foreground = Some((rgb, code));
                code.to_string()
            } else {
                let exclude = foreground.filter(|(fg, _)| *fg != rgb).map(|(_, code)| code);
                (basic(rgb, exclude) + 10).to_string()
            };
            out.push(code);
        }
        if out.is_empty() {
            String::new()
        } else {
            format!("\x1b[{}m", out.join(";"))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_survive_color_conversion_and_identical_basic_foregrounds_stay_visible() {
        let marked = "\x1b[1;38;2;164;139;255;48;2;156;156;161mselected\x1b[0m";
        assert_eq!(adapt(marked, None), "\x1b[1mselected\x1b[0m");
        assert_eq!(adapt(marked, Some(ColorSystem::EightBit)), "\x1b[1;38;5;141;48;5;247mselected\x1b[0m");
        assert_eq!(adapt(marked, Some(ColorSystem::TrueColor)), marked);
        let close = "\x1b[38;2;126;126;126;48;2;127;127;127m";
        assert_eq!(adapt(close, Some(ColorSystem::Standard)), "\x1b[90;43m");
        assert_eq!(depth(|k| if k == "TERM" { "linux".into() } else { String::new() }), Some(ColorSystem::Standard));
        assert_eq!(depth(|k| if k == "TERM" { "dumb".into() } else { String::new() }), None);
    }
}
