//! Exercise the desktop widgets across frames, including pointer travel between layers.
use super::*;
use egui::{pos2, vec2, Context, Event, FullOutput, Pos2, RawInput};

fn context() -> Context {
    let ctx = Context::default();
    egui_extras::install_image_loaders(&ctx);
    theme::install_fonts(&ctx);
    theme::apply(&ctx, "dark");
    ctx
}

fn frame(ctx: &Context, height: f32, events: Vec<Event>, draw: impl FnMut(&mut Ui)) -> FullOutput {
    let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(900., height)));
    let mut out = ctx.run_ui(RawInput { screen_rect, events, ..Default::default() }, draw);
    out.textures_delta.clear();
    out
}

#[track_caller]
pub(super) fn text(out: &FullOutput, label: &str) -> Rect {
    out.shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {label}"))
}

fn pointer(pos: Pos2, pressed: bool) -> Vec<Event> {
    let button = egui::PointerButton::Primary;
    vec![Event::PointerMoved(pos), Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }]
}

#[test]
fn conversation_menu_stays_open_until_the_action_is_selected() {
    let ctx = context();
    let row = store::Row { dir: "session".into(), title: "A".into(), asked: 0., pinned: false };
    let state = RowState { current: false, busy: false, unread: false, draft: false };
    let mut action = None;
    let mut draw = |ui: &mut Ui| {
        ui.set_width(240.);
        action = session_row(ui, &row, state, 0., &theme::palette(true));
    };
    let more = pos2(225., 14.);
    let item = open_menu(&ctx, &mut draw, more, "Rename…");
    for pressed in [true, false] {
        frame(&ctx, 600., pointer(item, pressed), &mut draw);
    }
    assert!(matches!(action, Some(Click::Menu(dir, _, MenuItem::Rename)) if dir == row.dir));
    assert!(!egui::Popup::is_any_open(&ctx));
}

#[test]
fn project_menu_stays_open_until_the_action_is_selected() {
    let ctx = context();
    let project = store::Project { path: Some("project".into()), name: "A".into(), sessions: vec![], missing: false };
    let mut action = None;
    let mut draw = |ui: &mut Ui| {
        ui.set_width(240.);
        action = project_head(ui, &project, false, false, &theme::palette(true));
    };
    let item = open_menu(&ctx, &mut draw, pos2(228., 14.), "Show in Finder");
    for pressed in [true, false] {
        frame(&ctx, 600., pointer(item, pressed), &mut draw);
    }
    assert!(matches!(action, Some(HeadClick::Reveal)));
    assert!(!egui::Popup::is_any_open(&ctx));
}

fn open_menu(ctx: &Context, mut draw: impl FnMut(&mut Ui), more: Pos2, label: &str) -> Pos2 {
    frame(ctx, 600., vec![Event::PointerMoved(more)], &mut draw);
    for pressed in [true, false] {
        frame(ctx, 600., pointer(more, pressed), &mut draw);
    }
    let menu = frame(ctx, 600., vec![], &mut draw);
    let item = text(&menu, label).center();
    for shape in &menu.shapes {
        if let egui::Shape::Text(t) = &shape.shape {
            assert!(!t.galley.elided, "{}", t.galley.text());
        }
    }
    assert!(egui::Popup::is_any_open(ctx));
    frame(ctx, 600., vec![Event::PointerMoved(pos2(700., 500.))], &mut draw);
    let moved = frame(ctx, 600., vec![Event::PointerMoved(item)], &mut draw);
    assert!(text(&moved, label).contains(item));
    item
}

fn test_app() -> Option<(Context, App)> {
    // App startup records inbox state. Give it its own profile without changing other tests' environment.
    if std::env::var_os("FREEHAND_TEST_DIALOGS").is_none() {
        let home = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env("FREEHAND_TEST_DIALOGS", "1")
            .env("FREEHAND_HOME", home.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        return None;
    }
    let ctx = Context::default();
    let app = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()), None, None);
    Some((ctx, app))
}

#[test]
fn settings_grows_after_rename_and_when_the_window_grows() {
    let Some((ctx, mut app)) = test_app() else { return };
    let mut show = |dialog, height| {
        app.dialog = Some(dialog);
        for _ in 0..3 {
            frame(&ctx, height, vec![], |ui| app.dialogs(ui, &theme::palette(true)));
        }
        ctx.memory(|m| m.area_rect(m.top_modal_layer().unwrap().id).unwrap())
    };
    let rename = show(Dialog::Rename { dir: "session".into(), text: "A".into() }, 820.);
    assert!(rename.height() < 220.);
    for height in [820., 480., 900.] {
        let rect = show(Dialog::Settings, height);
        assert!(rect.height() > height - 120., "Settings too short at {height}: {rect:?}");
        assert!(rect.top() >= 20. && rect.bottom() <= height - 20., "{rect:?}");
    }
}

#[test]
fn controls_with_the_same_choices_receive_independent_clicks() {
    let ctx = context();
    let mut values = [String::from("off"), String::from("off")];
    let mut draw = |ui: &mut Ui| {
        for value in &mut values {
            segmented(ui, value, &[("off", "Off"), ("on", "On")], &theme::palette(true));
        }
    };
    let out = frame(&ctx, 600., vec![], &mut draw);
    let first = text(&out, "On").center();
    for pressed in [true, false] {
        frame(&ctx, 600., pointer(first, pressed), &mut draw);
    }
    assert_eq!(values, ["on", "off"]);
}

#[test]
fn long_project_lists_leave_the_folder_action_visible() {
    let Some((ctx, mut app)) = test_app() else { return };
    for i in 0..30 {
        let dir = auth::home().join(format!("project-{i}"));
        std::fs::create_dir(&dir).unwrap();
        app.settings.projects.added.push(dir.to_string_lossy().into_owned());
    }
    let mut draw = |ui: &mut Ui| app.work_in(ui, &mut vec![], &theme::pal(ui));
    let out = frame(&ctx, 480., vec![], &mut draw);
    let pos = text(&out, "Work in ").center();
    for pressed in [true, false] {
        frame(&ctx, 480., pointer(pos, pressed), &mut draw);
    }
    let out = frame(&ctx, 480., vec![], &mut draw);
    let choose = text(&out, "Choose a folder…");
    assert!(choose.bottom() <= 480., "{choose:?}");
}

#[test]
fn a_long_first_message_does_not_push_the_composer_controls_off_screen() {
    let Some((ctx, mut app)) = test_app() else { return };
    app.open[0].draft.text = "Many lines of text.\n".repeat(50);
    app.open[0].draft.files.push(crate::chat::Attachment::Local("notes.txt".into()));
    app.open[0].chat.cfg.insert("auth".into(), json!("none"));
    app.models.insert(app.chat().provider(), ModelList::default());
    let mut draw = |ui: &mut Ui| eframe::App::ui(&mut app, ui, &mut eframe::Frame::_new_kittest());
    for height in [480., 600., 665., 820.] {
        frame(&ctx, height, vec![], &mut draw);
        let out = frame(&ctx, height, vec![], &mut draw);
        let hint = text(&out, "Enter sends · Shift+Enter new line");
        assert!(hint.bottom() <= height, "{hint:?}");
    }
}

fn escape() -> Event {
    Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
}

#[test]
fn escape_and_outside_click_dismiss_a_sidebar_menu() {
    let project = store::Project { path: Some("project".into()), name: "A".into(), sessions: vec![], missing: false };
    for outside in [false, true] {
        let ctx = context();
        let draw = |ui: &mut Ui| {
            ui.set_width(240.);
            assert!(project_head(ui, &project, false, false, &theme::palette(true)).is_none());
        };
        open_menu(&ctx, draw, pos2(228., 14.), "Show in Finder");
        if outside {
            for pressed in [true, false] {
                frame(&ctx, 600., pointer(pos2(600., 300.), pressed), draw);
            }
        } else {
            frame(&ctx, 600., vec![escape()], draw);
        }
        assert!(!egui::Popup::is_any_open(&ctx));
    }
}

#[test]
fn escape_goes_to_the_overlay_instead_of_stopping_the_chat() {
    let ctx = context();
    let popup = Id::unique("test-popup");
    egui::Popup::open_id(&ctx, popup);
    frame(&ctx, 600., vec![escape()], |ui| assert!(!view::stop_shortcut(ui.ctx())));
    egui::Popup::close_id(&ctx, popup);
    frame(&ctx, 600., vec![], |ui| {
        egui::Modal::new(Id::unique("test-dialog")).show(ui.ctx(), |_| {});
    });
    frame(&ctx, 600., vec![escape()], |ui| assert!(!view::stop_shortcut(ui.ctx())));
    frame(&ctx, 600., vec![], |_| {});
    frame(&ctx, 600., vec![escape()], |ui| assert!(view::stop_shortcut(ui.ctx())));
}

#[test]
fn settings_details_align_with_controls_even_for_long_accounts() {
    let ctx = context();
    let p = theme::palette(true);
    for detail in ["An account".into(), "Long account name ".repeat(10)] {
        let out = frame(&ctx, 600., vec![], |ui| {
            ui.set_width(558.);
            detail_row(ui, "ChatGPT plan", &detail, &p, |ui| {
                button(ui, "Sign out", false, &p);
            });
        });
        let label = text(&out, "ChatGPT plan").union(text(&out, &detail));
        let control = text(&out, "Sign out");
        assert!((label.center().y - control.center().y).abs() < 3., "{label:?}, {control:?}");
        assert!(label.right() < control.left() && control.right() < 558., "{label:?}, {control:?}");
    }
}
