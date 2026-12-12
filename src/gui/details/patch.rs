//! The patch is read on a worker. Keep the original bytes for copying and index the logical lines
//! there so the window has to typeset only the visible ones, including when long lines are wrapped.
use super::{egui, theme, Palette, RichText, Ui};
use std::cell::RefCell;
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub(super) struct Patch {
    pub(super) text: String,
    lines: Vec<(Range<usize>, usize)>,
    widest: usize,
    layout: RefCell<Layout>,
}

impl From<String> for Patch {
    fn from(text: String) -> Self {
        let mut start = 0;
        let mut widest = 0;
        let lines = text
            .split_inclusive('\n')
            .map(|raw| {
                let line = raw.strip_suffix("\r\n").or_else(|| raw.strip_suffix('\n')).unwrap_or(raw);
                let range = start..start + line.len();
                start += raw.len();
                let width = line.width() + 4 * line.matches('\t').count();
                widest = widest.max(width);
                (range, width)
            })
            .collect();
        Self { text, lines, widest, layout: RefCell::default() }
    }
}

#[derive(Default)]
struct Layout {
    width: f32,
    height: f32,
    // Offsets of every line and a final sentinel. Refine estimates after measuring visible lines.
    offsets: Vec<f32>,
}

impl Patch {
    pub(super) fn show(&self, ui: &mut Ui, viewport: egui::Rect, wrap: bool, p: &Palette) -> Range<usize> {
        let font = theme::mono(12.);
        let (height, advance) = ui.fonts_mut(|f| (f.row_height(&font), f.glyph_width(&font, '0')));
        let width = if wrap { ui.available_width().max(advance) } else { f32::INFINITY };
        let mut layout = self.layout.borrow_mut();
        if layout.width != width || layout.height != height {
            layout.width = width;
            layout.height = height;
            let mut y = 0.;
            layout.offsets.clear();
            layout.offsets.push(y);
            for (_, columns) in &self.lines {
                y += height * (*columns as f32 * advance / width).ceil().max(1.);
                layout.offsets.push(y);
            }
        }
        ui.spacing_mut().item_spacing.y = 0.;
        if !wrap {
            ui.set_min_width(advance * self.widest as f32);
        }
        let offsets = &mut layout.offsets;
        let first = offsets.partition_point(|&y| y <= viewport.min.y).saturating_sub(1);
        ui.skip_ahead_auto_ids(first);
        let mut y = offsets[first];
        ui.add_space(y);
        let mut end = first;
        while end < self.lines.len() && y <= viewport.max.y + height {
            let line = &self.text[self.lines[end].0.clone()];
            let color = if line.starts_with("diff --git ") || line.starts_with("@@") {
                p.violet
            } else if line.starts_with('+') {
                p.ok
            } else if line.starts_with('-') {
                p.red
            } else {
                p.soft
            };
            let text = RichText::new(if line.is_empty() { " " } else { line }).font(font.clone()).color(color);
            let label = egui::Label::new(text).selectable(true);
            let response = ui.add(if wrap { label.wrap() } else { label.extend() });
            y += response.rect.height();
            end += 1;
            if y <= viewport.max.y + height {
                offsets[end] = y;
            }
        }
        let shift = y - offsets[end];
        if shift.abs() > 0.01 {
            for off in &mut offsets[end..] {
                *off += shift;
            }
            ui.ctx().request_repaint();
        }
        ui.set_min_height(offsets[self.lines.len()]);
        first..end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_follow_wrapping_and_the_original_patch_survives_scrolling() {
        let text = format!("+αβ\t中\r\n\n-{}\n+end", "long word ".repeat(30));
        let patch = Patch::from(text.clone());
        assert_eq!(patch.lines.len(), 4);
        assert_eq!(&patch.text[patch.lines[0].0.clone()], "+αβ\t中");
        assert!(patch.lines[1].0.is_empty());
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let paint = |wrap: bool, width: f32, y: f32| {
            let mut range = 0..0;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(width);
                let view = egui::Rect::from_min_size(egui::pos2(0., y), egui::vec2(width, 45.));
                range = patch.show(ui, view, wrap, &theme::palette(true));
            });
            out.textures_delta.clear();
            let offsets = &patch.layout.borrow().offsets;
            assert!(offsets.windows(2).all(|w| w[0] < w[1]));
            (range, offsets[3])
        };
        let (_, flat) = paint(false, 250., 0.);
        let (top, narrow) = paint(true, 250., 0.);
        assert_eq!(top, 0..3);
        assert!(narrow > flat * 2.);
        assert_eq!(paint(true, 250., narrow).0, 3..4);
        let (_, wide) = paint(true, 510., 0.);
        assert!(flat < wide && wide < narrow);
        assert_eq!(paint(false, 510., 0.).1, flat);
        assert_eq!(patch.text, text);
    }
}
