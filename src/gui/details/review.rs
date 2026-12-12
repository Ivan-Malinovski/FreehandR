//! Destructive actions are offered for the current diff only. The preview and confirmation are separate
//! frames and a preview cannot move to another chat, file or checkpoint.
use super::*;
use crate::chat::UndoReview;

pub(super) enum Review {
    Preparing(Receiver<Result<UndoReview, String>>),
    Confirm(Box<UndoReview>),
    Feedback { path: String, text: String },
    Message(String, bool),
}

impl Review {
    pub(super) fn start(query: &Query, diff: &Value, ctx: &egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let query = query.clone();
        let id = s(diff, "commit").to_owned();
        let shown = s(diff, "to").to_owned();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let review = UndoReview::prepare(&query.dir, &query.work, &id, &shown, query.file.as_deref());
            if tx.send(review).is_ok() {
                ctx.request_repaint();
            }
        });
        Self::Preparing(rx)
    }

    fn update(self) -> Self {
        if let Self::Preparing(rx) = self {
            return match rx.try_recv() {
                Ok(Ok(plan)) => Self::Confirm(Box::new(plan)),
                Ok(Err(msg)) => Self::Message(msg, true),
                Err(TryRecvError::Disconnected) => Self::Message("Could not prepare a preview.".into(), true),
                Err(TryRecvError::Empty) => Self::Preparing(rx),
            };
        }
        self
    }
}

fn feedback(draft: &mut Draft, path: &str, text: &str) {
    if !draft.text.is_empty() {
        draft.text.push_str("\n\n");
    }
    draft.text.push_str(&format!("Review: {path}\n{}", text.trim()));
}

impl Drawer {
    pub(super) fn review(&mut self, ui: &mut Ui, open: &mut Open, p: &Palette) {
        let Some(review) = self.review.take() else { return };
        let mut review = review.update();
        let mut back = false;
        match &mut review {
            Review::Preparing(_) => {
                ui.spinner();
                body(ui, "Checking files against the displayed changes…", p);
                back = button(ui, "Cancel", false, p);
            }
            Review::Message(msg, error) => {
                let ink = if *error { p.red } else { p.ok };
                ui.add(egui::Label::new(RichText::new(&*msg).color(ink)).wrap());
                if button(ui, "Back to changes", false, p) {
                    self.reset();
                    return;
                }
            }
            Review::Feedback { path, text } => {
                title(ui, "Review feedback", p);
                body(ui, path, p);
                ui.add_space(6.);
                ui.add(
                    egui::TextEdit::multiline(text)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY)
                        .hint_text("Describe the change you want"),
                );
                body(ui, "This adds feedback to your draft. You can edit it before sending.", p);
                let mut add = false;
                ui.horizontal(|ui| {
                    back = button(ui, "Cancel", false, p);
                    ui.add_enabled_ui(!text.trim().is_empty(), |ui| add = button(ui, "Add to draft", true, p));
                });
                if add {
                    feedback(&mut open.draft, path, text);
                    ui.ctx().memory_mut(|m| m.request_focus(view::composer_id()));
                    if self.in_modal {
                        self.open = false;
                    }
                    return;
                }
            }
            Review::Confirm(plan) => {
                let heading = if plan.single { "Revert this file?" } else { "Undo this turn’s file changes?" };
                title(ui, heading, p);
                let info = if plan.single {
                    "Restore the file as it was before your last message. This will replace any later edits to it."
                } else {
                    "Restore only the listed changes. The conversation stays as it is. Later edits will be kept."
                };
                body(ui, info, p);
                ui.add_space(6.);
                ScrollArea::vertical().max_height((ui.available_height() - 92.).max(60.)).show(ui, |ui| {
                    for file in &plan.files {
                        let action = match s(file, "status") {
                            "A" => "Remove",
                            "D" => "Recreate",
                            _ => "Restore",
                        };
                        let path = s(file, "path");
                        let kept = if file["kept"] == true { " · keep later edits" } else { "" };
                        let label = format!("{action}  {path}{kept}");
                        ui.add(egui::Label::new(RichText::new(label).font(theme::mono(12.5))).wrap());
                    }
                });
                hairline(ui, p);
                let mut yes = false;
                ui.horizontal_wrapped(|ui| {
                    back = button(ui, "Keep files", false, p);
                    yes = button(ui, if plan.single { "Revert file" } else { "Undo changes" }, true, p);
                });
                if yes {
                    let Review::Confirm(plan) = review else { unreachable!() };
                    self.review = Some(match open.chat.accept_undo(*plan) {
                        Ok(n) => Review::Message(
                            format!(
                                "Restored {n} file{}. The model will be told with your next message.",
                                if n == 1 { "" } else { "s" }
                            ),
                            false,
                        ),
                        Err(message) => Review::Message(message, true),
                    });
                    return;
                }
            }
        }
        if !back {
            self.review = Some(review);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_preserves_an_existing_draft_and_attachments() {
        let mut draft = Draft::plain("first request");
        draft.files.push(crate::chat::Attachment::Local("example.txt".into()));
        feedback(&mut draft, "src/a b.rs", "  keep the name ");
        assert_eq!(draft.text, "first request\n\nReview: src/a b.rs\nkeep the name");
        assert_eq!(draft.files.len(), 1);
    }
}
