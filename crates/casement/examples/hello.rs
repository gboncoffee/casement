//! A window with a menu, a list to click and a line to type in: the
//! smallest app of casement. Run it with `CASEMENT_CONTROL` set, and drive
//! it from a shell:
//!
//! ```text
//! CASEMENT_CONTROL=/tmp/hello.sock cargo run --example hello &
//! cargo run -p casement-ctl -- --socket /tmp/hello.sock snapshot
//! cargo run -p casement-ctl -- --socket /tmp/hello.sock click beta
//! cargo run -p casement-ctl -- --socket /tmp/hello.sock screenshot /tmp/hello.png
//! cargo run -p casement-ctl -- --socket /tmp/hello.sock quit
//! ```

use casement::egui::{self, Panel};
use casement::theme::palette;
use casement::{Look, Text};

fn main() -> Result<(), String> {
    let fruits = ["alpha", "beta", "gamma"];
    let mut selected = None;
    let mut typed = String::new();
    let mut said = String::from("nothing chosen yet");
    casement::run_ui("Hello", move |ui, text: &mut Text| {
        Panel::top("menu").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                text.menu(ui, "File", |ui, text| {
                    if text.menu_item(ui, "Clear", Some("Escape")) {
                        (selected, typed) = (None, String::new());
                        said = "cleared".into();
                    }
                });
            });
        });
        text.label(ui, &[("Choose one:", Look::new(palette::YELLOW))]);
        let rows: Vec<Vec<(String, Look)>> = fruits.iter().map(|f| vec![(f.to_string(), Look::new(palette::FOREGROUND))]).collect();
        if let Some(i) = text.list(ui, &rows, selected) {
            selected = Some(i);
            said = format!("chose {}", fruits[i]);
        }
        ui.add_space(12.0);
        // What is typed (as a person types it) shows here, an input of the scene.
        for event in ui.input(|i| i.events.clone()) {
            match event {
                egui::Event::Text(t) => typed.push_str(&t),
                egui::Event::Key { key: egui::Key::Backspace, pressed: true, .. } => {
                    typed.pop();
                }
                egui::Event::Key { key: egui::Key::Escape, pressed: true, .. } => {
                    (selected, typed) = (None, String::new());
                    said = "cleared".into();
                }
                _ => {}
            }
        }
        let line = format!("> {typed}\u{258F}");
        let (shown, _) = text.laid_out_label(ui, &[(&line, Look::new(palette::FOREGROUND).mono())]);
        casement::scene::record(ui.painter(), casement::Role::Input, &line, shown.rect);
        ui.add_space(12.0);
        text.label(ui, &[(&said, Look::new(palette::COMMENT))]);
    })
}
