//! A window without a window: frames of an app run on input given, for
//! tests, and for an agent to see what an app shows without a desktop.
//!
//! ```
//! use casement::testing::Driver;
//!
//! let mut text = casement::Text::system().unwrap();
//! let mut clicked = false;
//! let mut ui = |ui: &mut casement::egui::Ui| {
//!     if text.link(ui, "Open").clicked() {
//!         clicked = true;
//!     }
//!     text.end_frame(ui.ctx());
//! };
//! let mut driver = Driver::new();
//! driver.frame(vec![], &mut ui);
//! assert!(driver.snapshot().contains("link \"Open\""));
//! driver.click_text("Open", &mut ui).unwrap();
//! assert!(clicked);
//! ```
//!
//! Each frame is a tenth of a second after the one before; nothing runs
//! between frames but what they are given (to let an app show what it does
//! on its own, run frames without input).

use std::time::Duration;

use egui::epaint::ClippedShape;
use egui::{Context, Event, FullOutput, Id, Modifiers, PointerButton, Pos2, RawInput, Rect, Ui, Vec2, pos2};

use crate::capture::{HeadlessGpu, Textures};
use crate::drive::{Action, Step, Target};
use crate::scene::{Item, Scene};
use crate::theme::palette;

/// The size of a window driven, in points, unless given.
pub const SIZE: Vec2 = Vec2::new(900.0, 760.0);

/// Runs frames of a window with no window: an egui context set up as a
/// window's is (see [`crate::setup`]), fed input frame by frame.
pub struct Driver {
    pub ctx: Context,
    time: f64,
    screen: Rect,
    /// Every texture egui made, and what the last frame drew: for screenshots.
    textures: Textures,
    last: Option<(Vec<ClippedShape>, f32)>,
    gpu: Option<HeadlessGpu>,
}

impl Default for Driver {
    fn default() -> Driver {
        Driver::new()
    }
}

impl Driver {
    pub fn new() -> Driver {
        Driver::with_size(SIZE)
    }

    pub fn with_size(size: Vec2) -> Driver {
        let ctx = Context::default();
        crate::setup(&ctx);
        Driver { ctx, time: 0.0, screen: Rect::from_min_size(Pos2::ZERO, size), textures: Textures::default(), last: None, gpu: None }
    }

    /// A frame on `events`, drawn by `ui`.
    pub fn frame(&mut self, events: Vec<Event>, ui: impl FnMut(&mut Ui)) -> FullOutput {
        self.step(Step { events, delay: Duration::ZERO }, ui)
    }

    /// A frame on the input of a step (after its wait).
    pub fn step(&mut self, step: Step, mut ui: impl FnMut(&mut Ui)) -> FullOutput {
        self.time += 0.1 + step.delay.as_secs_f64();
        let input = RawInput { screen_rect: Some(self.screen), time: Some(self.time), events: step.events, ..Default::default() };
        let mut out = self.ctx.run_ui(input, |u| ui(u));
        self.textures.apply(&out.textures_delta);
        out.textures_delta.clear();
        self.last = Some((std::mem::take(&mut out.shapes), out.pixels_per_point));
        out
    }

    /// Does an action over the frames it takes (see [`Action::steps`]): their
    /// outputs, one after the other (as [`FullOutput::append`] puts them).
    pub fn act(&mut self, action: &Action, mut ui: impl FnMut(&mut Ui)) -> Result<FullOutput, String> {
        let steps = action.steps(&self.scene())?;
        let mut out: Option<FullOutput> = None;
        for step in steps {
            let frame = self.step(step, &mut ui);
            match &mut out {
                Some(all) => all.append(frame),
                None => out = Some(frame),
            }
        }
        Ok(out.unwrap_or_else(|| self.frame(vec![], ui)))
    }

    /// A click of `button` at a place: moving there, pressing it and
    /// releasing it, a frame each, then the pointer gone (their outputs).
    pub fn click(&mut self, at: Pos2, button: PointerButton, ui: impl FnMut(&mut Ui)) -> FullOutput {
        let click = Action::Click { target: Target::At(at), button, count: 1, modifiers: Modifiers::NONE };
        self.act(&click, ui).unwrap_or_else(|e| unreachable!("a click at a place: {e}"))
    }

    pub fn right_click(&mut self, at: Pos2, ui: impl FnMut(&mut Ui)) -> FullOutput {
        self.click(at, PointerButton::Secondary, ui)
    }

    /// A click on what shows `target` (a text, `role:text`, see [`Scene::find`]).
    pub fn click_text(&mut self, target: &str, ui: impl FnMut(&mut Ui)) -> Result<FullOutput, String> {
        let click = Action::Click { target: Target::Text(target.into()), button: PointerButton::Primary, count: 1, modifiers: Modifiers::NONE };
        self.act(&click, ui)
    }

    pub fn right_click_text(&mut self, target: &str, ui: impl FnMut(&mut Ui)) -> Result<FullOutput, String> {
        let click = Action::Click { target: Target::Text(target.into()), button: PointerButton::Secondary, count: 1, modifiers: Modifiers::NONE };
        self.act(&click, ui)
    }

    /// Text typed.
    pub fn type_text(&mut self, text: &str, ui: impl FnMut(&mut Ui)) -> FullOutput {
        self.frame(vec![Event::Text(text.into())], ui)
    }

    /// Keys pressed one after the other, named as `Ctrl+S` (see
    /// [`crate::drive::parse_key`]).
    pub fn keys(&mut self, names: &[&str], ui: impl FnMut(&mut Ui)) -> Result<FullOutput, String> {
        self.act(&Action::Keys(names.iter().map(|n| n.to_string()).collect()), ui)
    }

    /// What the last frame showed.
    pub fn scene(&self) -> Scene {
        Scene::of(&self.ctx)
    }

    /// What the last frame showed that shows `target` (see [`Scene::find`]).
    pub fn find(&self, target: &str) -> Result<Item, String> {
        self.scene().find(target).cloned()
    }

    /// What the last frame showed, as text: one line per thing.
    pub fn snapshot(&self) -> String {
        let size = self.screen.size();
        format!("window {}x{} points\n{}", size.x, size.y, self.scene().dump())
    }

    /// Where an area (a popup, a menu, a window of egui) was last shown.
    pub fn area_rect(&self, id: Id) -> Option<Rect> {
        self.ctx.memory(|m| m.area_rect(id))
    }

    /// A picture of what the last frame drew, as a window would show it
    /// (drawn by a GPU found without any window: a software one will do).
    pub fn screenshot(&mut self) -> Result<image::RgbaImage, String> {
        let (shapes, ppp) = self.last.clone().ok_or("no frame was drawn yet")?;
        if self.gpu.is_none() {
            self.gpu = Some(HeadlessGpu::new()?);
        }
        let primitives = self.ctx.tessellate(shapes, ppp);
        let size = self.screen.size() * ppp;
        let gpu = self.gpu.as_ref().ok_or("no GPU")?;
        gpu.render(&self.textures, [size.x.round() as u32, size.y.round() as u32], ppp, &primitives, palette::CHROME)
    }

    /// The middle of what shows `target`.
    pub fn place(&self, target: &str) -> Result<Pos2, String> {
        self.find(target).map(|i| i.rect.center())
    }
}

/// `p` moved by `(dx, dy)`.
pub fn offset(p: Pos2, dx: f32, dy: f32) -> Pos2 {
    pos2(p.x + dx, p.y + dy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{Look, Text};

    /// A list of rows and a menu bar, the row clicked and the item chosen.
    struct Demo {
        text: Text,
        rows: Vec<String>,
        selected: Option<usize>,
        chosen: Vec<&'static str>,
    }

    impl Demo {
        fn new() -> Demo {
            Demo { text: Text::system().expect("fontconfig and the Liberation fonts"), rows: vec!["alpha".into(), "beta".into()], selected: None, chosen: vec![] }
        }

        fn ui(&mut self, ui: &mut Ui) {
            let text = &mut self.text;
            let chosen = &mut self.chosen;
            egui::Panel::top("menu").show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    text.menu(ui, "File", |ui, text| {
                        if text.menu_item(ui, "Save", Some("Ctrl+S")) {
                            chosen.push("Save");
                        }
                    });
                });
            });
            egui::CentralPanel::default().show(ui, |ui| {
                text.label(ui, &[("Things", Look::new(palette::YELLOW))]);
                let rows: Vec<Vec<(String, Look)>> = self.rows.iter().map(|r| vec![(r.clone(), Look::new(palette::FOREGROUND))]).collect();
                if let Some(i) = text.list(ui, &rows, self.selected) {
                    self.selected = Some(i);
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::S) && i.modifiers.command) {
                self.chosen.push("Ctrl+S");
            }
            self.text.end_frame(ui.ctx());
        }
    }

    #[test]
    fn agents_read_what_shows_and_click_it_by_its_text() {
        let mut demo = Demo::new();
        let mut driver = Driver::new();
        driver.frame(vec![], |ui| demo.ui(ui));
        let snapshot = driver.snapshot();
        assert!(snapshot.starts_with("window 900x760 points\n"), "{snapshot}");
        for line in ["menu \"File\"", "label \"Things\"", "row \"alpha\"", "row \"beta\""] {
            assert!(snapshot.contains(line), "no {line} in\n{snapshot}");
        }
        driver.click_text("beta", |ui| demo.ui(ui)).unwrap();
        assert_eq!(demo.selected, Some(1));
        assert!(driver.snapshot().contains("row \"beta\" [selected]"), "{}", driver.snapshot());
        // A menu opens; its item, with its key, is chosen.
        driver.click_text("File", |ui| demo.ui(ui)).unwrap();
        assert_eq!(driver.find("Save").map(|i| i.detail), Ok(Some("Ctrl+S".into())));
        driver.click_text("menu-item:Save", |ui| demo.ui(ui)).unwrap();
        assert_eq!(demo.chosen, ["Save"]);
        // What does not show says what does.
        let e = driver.click_text("gamma", |ui| demo.ui(ui)).map(drop).unwrap_err();
        assert!(e.contains("nothing shows \"gamma\"") && e.contains("row \"alpha\""), "{e}");
        driver.keys(&["Ctrl+S"], |ui| demo.ui(ui)).unwrap();
        assert_eq!(demo.chosen, ["Save", "Ctrl+S"]);
    }

    #[test]
    fn screenshots_show_what_was_drawn() {
        let mut demo = Demo::new();
        let mut driver = Driver::with_size(Vec2::new(300.0, 200.0));
        driver.frame(vec![], |ui| demo.ui(ui));
        let shot = match driver.screenshot() {
            Ok(shot) => shot,
            Err(e) if e.starts_with("no GPU") => {
                eprintln!("skipped: {e}");
                return;
            }
            Err(e) => panic!("{e}"),
        };
        assert_eq!(shot.dimensions(), (300, 200));
        // The text of the label, in yellow, somewhere where it shows.
        let r = driver.find("Things").unwrap().rect;
        let yellow = palette::YELLOW.to_array();
        let near = |p: &image::Rgba<u8>| p.0.iter().zip(yellow).take(3).all(|(a, b)| a.abs_diff(b) < 40);
        let inside = (r.min.y as u32..r.max.y as u32).any(|y| (r.min.x as u32..r.max.x as u32).any(|x| near(shot.get_pixel(x, y))));
        assert!(inside, "no yellow in {r:?}");
        // The rest is the window's.
        let chrome = palette::CHROME.to_array();
        assert_eq!(shot.get_pixel(299, 10).0[..3], chrome[..3]);
    }
}
