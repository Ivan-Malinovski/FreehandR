//! Preview the selected message and every file that would change. The button confirming a rewind
//! is bound to the preview, even if the conversation or the files change in another window.
use super::*;
use crate::chat::{Rewind, RewindRequest, RewindReview};
use crate::util::s;
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Default)]
pub(super) struct Review {
    preparing: Option<Receiver<Result<RewindReview, String>>>,
    error: Option<String>,
    ready: Option<RewindReview>,
    selected: Option<Rewind>,
}

impl Review {
    pub(super) fn new(request: RewindRequest, ctx: &egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            if tx.send(request.prepare()).is_ok() {
                ctx.request_repaint();
            }
        });
        Self { preparing: Some(rx), ..Default::default() }
    }

    pub(super) fn take(&mut self) -> Option<(RewindReview, Rewind)> {
        let scope = self.selected.take()?;
        Some((self.ready.take()?, scope))
    }

    fn update(&mut self) {
        let Some(rx) = &self.preparing else { return };
        match rx.try_recv() {
            Ok(Ok(plan)) => self.ready = Some(plan),
            Ok(Err(error)) => self.error = Some(error),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => self.error = Some("The preview could not be prepared.".into()),
        }
        self.preparing = None;
    }

    pub(super) fn show(&mut self, ui: &mut Ui, p: &Palette) -> bool {
        self.update();
        ui.set_width(480.);
        title(ui, "Go back to before this message?", p);
        let max = (ui.ctx().content_rect().height() - 180.).max(120.);
        ScrollArea::vertical().auto_shrink([false, true]).max_height(max).show(ui, |ui| {
            if let Some(msg) = self.error.as_deref() {
                body(ui, msg, p);
                return;
            }
            let Some(plan) = &self.ready else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    body(ui, "Checking the message and saved files…", p);
                });
                return;
            };
            let label = plan.text().lines().next().unwrap_or("").trim();
            ui.label(RichText::new(util::clip(label, 140)).font(theme::font_medium(14.)).color(p.ink));
            ui.add_space(6.);
            if !plan.can_restore(Rewind::Conversation) {
                body(ui, "A context edit removed this message. Only files can go back.", p);
            } else if plan.missing_images > 0 {
                body(ui, "Some attached images are unavailable. Only readable copies return to the draft.", p);
            }
            if let Some(message) = &plan.file_error {
                body(ui, message, p);
            } else if plan.files.is_empty() {
                body(ui, "No file changes to restore.", p);
            }
            ui.add_space(6.);
            for (kind, name, note) in [
                (Rewind::Conversation, "Conversation only", "Return this message to the draft. Keep all files."),
                (Rewind::Files, "Files only", "Undo the listed changes. Keep the conversation."),
                (
                    Rewind::Both,
                    "Conversation and files",
                    "Return this message to the draft and undo the listed changes.",
                ),
            ] {
                if plan.can_restore(kind) && choice(ui, name, note, p) {
                    self.selected = Some(kind);
                }
                ui.add_space(4.);
            }
            if !plan.files.is_empty() {
                hairline(ui, p);
                body(ui, "File changes since this message", p);
                for file in &plan.files {
                    let action = match s(file, "status") {
                        "A" => "Remove",
                        "D" => "Recreate",
                        _ => "Restore",
                    };
                    let note = if file["conflict"] == true {
                        " · conflict"
                    } else if file["kept"] == true {
                        " · keep later edits"
                    } else {
                        ""
                    };
                    let line = format!("{action}  {}{note}", s(file, "path"));
                    ui.add(egui::Label::new(RichText::new(line).font(theme::mono(12.5)).color(p.soft)).wrap());
                }
            }
        });
        ui.add_space(10.);
        let mut cancel = false;
        button_row(ui, |ui| cancel = button(ui, "Cancel", false, p));
        cancel
    }
}

impl App {
    pub(super) fn apply_rewind(&mut self, plan: RewindReview, scope: Rewind, ctx: &egui::Context) {
        let o = &mut self.open[self.current];
        match o.chat.accept_rewind(plan, scope) {
            Ok(n) => {
                o.chat.restore(&mut o.draft);
                let restored = format!("Restored {n} file{}.", if n == 1 { "" } else { "s" });
                let message = match scope {
                    Rewind::Conversation => "Message returned to the draft. Files kept.".into(),
                    Rewind::Files => format!("{restored} Conversation kept."),
                    Rewind::Both => format!("Message returned to the draft. {restored}"),
                };
                self.drawer.reset();
                self.refresh();
                self.say(message, false);
                ctx.memory_mut(|m| m.request_focus(view::composer_id()));
            }
            Err(e) => self.say(e, true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_without_a_checkpoint_can_return_to_the_draft_but_cannot_restore_files() {
        let tmp = tempfile::tempdir().unwrap();
        let session = tmp.path().join("session");
        let work = tmp.path().join("work");
        std::fs::create_dir_all(session.join(".state")).unwrap();
        std::fs::create_dir(&work).unwrap();
        let user = "Ask the original question";
        let data = json!({"items":[{"role":"user", "content":user}]});
        let bytes = util::write_json(&session.join("transcript.json"), &data).unwrap();
        util::write_json(&session.join("config.json"), &json!({"workdir":work})).unwrap();
        let sha = util::sha_hex(&bytes);
        util::write_json(&session.join(".state/meta.json"), &json!({"transcript_sha":sha})).unwrap();
        let msg = json!({"kind":"user","text":user,"images":1});
        util::append_line(&session.join("log/journal.jsonl"), &crate::pyjson::dumps(&msg)).unwrap();
        let chat = Chat::open(&session).unwrap();
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        egui_extras::install_image_loaders(&ctx);
        let mut review = Review::new(chat.rewind_request(0).unwrap(), &ctx);
        let rx = review.preparing.take().unwrap();
        let plan = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(plan.text(), user);
        assert_eq!(plan.missing_images, 1);
        assert!(plan.can_restore(Rewind::Conversation));
        assert!(!plan.can_restore(Rewind::Files) && !plan.can_restore(Rewind::Both));
        review.ready = Some(plan);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            assert!(!review.show(ui, &theme::palette(true)));
            assert!(ui.min_rect().width() <= 481., "{:?}", ui.min_rect());
        });
        output.textures_delta.clear();
        assert!(review.take().is_none());
        review.selected = Some(Rewind::Conversation);
        assert_eq!(review.take().unwrap().1, Rewind::Conversation);
        assert!(review.take().is_none());
    }
}
