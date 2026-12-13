//! What a window shows, as text an agent can read: the scene.
//!
//! Every frame, each piece of text and each widget the library draws
//! (labels, links, rows of lists, menus and their items, text painted)
//! is recorded with its role and where it is. An app records what it draws
//! by hand with [`record`] (a paragraph of a document, a button without
//! text, an image). The scene of the last frame is what an agent reads
//! ([`Scene::dump`]), finds things in ([`Scene::find`]) and clicks on (see
//! [`crate::drive`]).
//!
//! Only what can be seen is recorded: the part of it inside its clip
//! rectangle (what is scrolled away, or hidden under a panel's edge, is
//! not).

use std::fmt::Write as _;

use egui::{Context, Id, Order, Painter, Rect, Ui};

/// What a thing shown is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// Text shown in a label: there to be read.
    Label,
    /// Text painted where the app placed it (see [`crate::Text::paint_at`]).
    Text,
    /// Text that goes somewhere when clicked.
    Link,
    /// A row of a list (see [`crate::Text::list`]).
    Row,
    /// The title of a menu of a menu bar.
    Menu,
    /// An item of a menu.
    MenuItem,
    /// Something to click that is not text (named by what it does).
    Button,
    /// A line being typed (with its caret).
    Input,
    /// A block of the app's content (a paragraph of a document).
    Block,
    /// A picture (named by its file).
    Image,
}

impl Role {
    pub const ALL: [Role; 10] =
        [Role::Label, Role::Text, Role::Link, Role::Row, Role::Menu, Role::MenuItem, Role::Button, Role::Input, Role::Block, Role::Image];

    /// Its name, as dumps write it and as a target names it (`menu-item:Paste`).
    pub fn name(self) -> &'static str {
        match self {
            Role::Label => "label",
            Role::Text => "text",
            Role::Link => "link",
            Role::Row => "row",
            Role::Menu => "menu",
            Role::MenuItem => "menu-item",
            Role::Button => "button",
            Role::Input => "input",
            Role::Block => "block",
            Role::Image => "image",
        }
    }

    pub fn from_name(name: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.name() == name)
    }

    /// Whether it is there to be clicked (rather than read).
    pub fn is_interactive(self) -> bool {
        matches!(self, Role::Link | Role::Row | Role::Menu | Role::MenuItem | Role::Button | Role::Input)
    }
}

/// A thing shown: what it is, its text and where it is (the part of it
/// that shows, in points).
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub role: Role,
    pub text: String,
    pub rect: Rect,
    /// Whether it is the one selected (a row of a list, a match).
    pub selected: bool,
    /// More about it: the key of an item of a menu.
    pub detail: Option<String>,
    /// The layer it is on: a popup's items are over the rest.
    pub order: Order,
}

impl Item {
    pub fn new(role: Role, text: impl Into<String>, rect: Rect) -> Item {
        Item { role, text: text.into(), rect, selected: false, detail: None, order: Order::Background }
    }

    pub fn selected(self, selected: bool) -> Item {
        Item { selected, ..self }
    }

    pub fn detail(self, detail: Option<&str>) -> Item {
        Item { detail: detail.map(str::to_string), ..self }
    }

    /// Its line in a dump: `menu-item "Save" (Ctrl+S) at 12,40 80x20`.
    pub fn line(&self) -> String {
        let mut s = format!("{} {}", self.role.name(), quote(&self.text, 120));
        if let Some(d) = &self.detail {
            let _ = write!(s, " ({d})");
        }
        if self.selected {
            s.push_str(" [selected]");
        }
        let r = self.rect;
        let _ = write!(s, " at {},{} {}x{}", r.min.x.round(), r.min.y.round(), r.width().round(), r.height().round());
        s
    }
}

/// `s` in quotes, its line breaks and quotes escaped, cut after `max`
/// characters.
fn quote(s: &str, max: usize) -> String {
    let mut out = String::from("\"");
    for (i, c) in s.chars().enumerate() {
        if i == max {
            out.push('\u{2026}');
            break;
        }
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn id() -> Id {
    Id::unique("casement-scene")
}

/// Clears the scene at the start of each pass, so it holds what the last
/// one drew.
struct Recorder;

impl egui::Plugin for Recorder {
    fn debug_name(&self) -> &'static str {
        "casement-scene"
    }

    fn on_begin_pass(&mut self, ui: &mut Ui) {
        ui.ctx().data_mut(|d| d.insert_temp(id(), Vec::<Item>::new()));
    }
}

/// Records the scene of `ctx` from now on (see [`crate::setup`]).
pub fn install(ctx: &Context) {
    ctx.add_plugin(Recorder);
}

/// Records `text`, a thing of `role` drawn by `painter` at `rect` (what of
/// it shows).
pub fn record(painter: &Painter, role: Role, text: &str, rect: Rect) {
    record_item(painter, Item::new(role, text, rect));
}

/// Records an item drawn by `painter`: the part of it that shows, on the
/// painter's layer. Recorded right after the same text at the same place
/// (a label the app then says is an input), it takes its place.
pub fn record_item(painter: &Painter, item: Item) {
    let rect = item.rect.intersect(painter.clip_rect());
    if !rect.is_positive() {
        return;
    }
    let item = Item { rect, order: painter.layer_id().order, ..item };
    painter.ctx().data_mut(|d| {
        let items = d.get_temp_mut_or_default::<Vec<Item>>(id());
        match items.last_mut() {
            Some(last) if last.text == item.text && last.rect == item.rect && last.order == item.order => *last = item,
            _ => items.push(item),
        }
    });
}

/// The things a window showed in its last frame, in the order they were
/// drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub items: Vec<Item>,
}

impl Scene {
    /// What the last frame of `ctx` showed.
    pub fn of(ctx: &Context) -> Scene {
        Scene { items: ctx.data(|d| d.get_temp::<Vec<Item>>(id())).unwrap_or_default() }
    }

    /// One line per thing shown, from the top of the window down (a
    /// popup's after what it is over).
    pub fn dump(&self) -> String {
        let mut items: Vec<&Item> = self.items.iter().collect();
        items.sort_by(|a, b| {
            a.order.cmp(&b.order).then(a.rect.min.y.total_cmp(&b.rect.min.y)).then(a.rect.min.x.total_cmp(&b.rect.min.x))
        });
        let mut out = String::new();
        for item in items {
            out.push_str(&item.line());
            out.push('\n');
        }
        out
    }

    /// The thing that shows `target`: a text, or `role:text` (`row:notes.txt`).
    /// Its whole text first, then a part of it; of several, the one on top
    /// (a popup's), then one there to be clicked. When none does, or
    /// several do as well, the error says which do, or what shows instead.
    pub fn find(&self, target: &str) -> Result<&Item, String> {
        let (role, text) = match target.split_once(':') {
            Some((r, t)) if Role::from_name(r).is_some() => (Role::from_name(r), t),
            _ => (None, target),
        };
        let of_role = |i: &&Item| role.is_none_or(|r| i.role == r);
        let whole: Vec<&Item> = self.items.iter().filter(of_role).filter(|i| i.text == text).collect();
        let found = if whole.is_empty() { self.items.iter().filter(of_role).filter(|i| i.text.contains(text)).collect() } else { whole };
        if found.is_empty() {
            return Err(self.not_found(target, text));
        }
        // The best: on top, then there to be clicked.
        let rank = |i: &Item| (i.order, i.role.is_interactive());
        let best = found.iter().map(|i| rank(i)).max().unwrap_or((Order::Background, false));
        let best: Vec<&Item> = found.into_iter().filter(|i| rank(i) == best).collect();
        // The same thing recorded twice (a widget and its text) is one.
        if best.len() == 1 || best.iter().all(|i| i.rect.center() == best[0].rect.center()) {
            return Ok(best[0]);
        }
        let mut e = format!("{} things show {}; name one by its role (role:text) or click at its place (@x,y):", best.len(), quote(target, 80));
        for i in best.iter().take(10) {
            let c = i.rect.center();
            let _ = write!(e, "\n  {} (@{},{})", i.line(), c.x.round(), c.y.round());
        }
        Err(e)
    }

    fn not_found(&self, target: &str, text: &str) -> String {
        let lower = text.to_lowercase();
        let mut near: Vec<&Item> = self.items.iter().filter(|i| i.text.to_lowercase().contains(&lower)).collect();
        let mut e = format!("nothing shows {}", quote(target, 80));
        if near.is_empty() {
            // What could be clicked instead.
            near = self.items.iter().filter(|i| i.role.is_interactive()).collect();
            if near.is_empty() {
                e.push_str(" (nothing to click shows)");
                return e;
            }
            e.push_str("; what can be clicked:");
        } else {
            e.push_str("; did you mean:");
        }
        for i in near.iter().take(10) {
            let _ = write!(e, "\n  {}", i.line());
        }
        if near.len() > 10 {
            let _ = write!(e, "\n  … and {} more (see the snapshot)", near.len() - 10);
        }
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    fn item(role: Role, text: &str, x: f32, y: f32) -> Item {
        Item::new(role, text, Rect::from_min_size(pos2(x, y), vec2(40.0, 10.0)))
    }

    #[test]
    fn things_are_found_by_their_text() {
        let scene = Scene {
            items: vec![
                item(Role::Label, "Paste", 0.0, 0.0),
                Item { order: Order::Foreground, ..item(Role::MenuItem, "Paste", 0.0, 20.0) },
                item(Role::Row, "notes.txt", 0.0, 40.0),
                item(Role::Text, "notes.txt", 0.0, 60.0),
                item(Role::Link, "one", 0.0, 80.0),
                item(Role::Link, "one", 0.0, 100.0),
            ],
        };
        // On top first, then there to be clicked.
        assert_eq!(scene.find("Paste").unwrap().role, Role::MenuItem);
        assert_eq!(scene.find("notes.txt").unwrap().role, Role::Row);
        assert_eq!(scene.find("text:notes.txt").unwrap().role, Role::Text);
        // A part of its text.
        assert_eq!(scene.find("notes").unwrap().role, Role::Row);
        // Several as good: which they are.
        let e = scene.find("one").unwrap_err();
        assert!(e.starts_with("2 things show \"one\"") && e.contains("@20,85") && e.contains("@20,105"), "{e}");
        // None: what is near, or what can be clicked.
        let e = scene.find("paste!").unwrap_err();
        assert!(e.contains("did you mean") || e.contains("what can be clicked"), "{e}");
        let e = scene.find("Pastry").unwrap_err();
        assert!(e.contains("what can be clicked") && e.contains("menu-item \"Paste\""), "{e}");
        let e = scene.find("past").unwrap_err();
        assert!(e.contains("did you mean") && e.contains("label \"Paste\""), "{e}");
    }

    #[test]
    fn dumps_go_down_the_window_popups_last() {
        let scene = Scene {
            items: vec![
                Item { order: Order::Foreground, ..item(Role::MenuItem, "Save", 10.0, 0.0).detail(Some("Ctrl+S")) },
                item(Role::Block, "a \"quoted\"\nline", 0.0, 50.0),
                item(Role::Row, "b", 0.0, 10.0).selected(true),
            ],
        };
        assert_eq!(
            scene.dump(),
            "row \"b\" [selected] at 0,10 40x10\nblock \"a \\\"quoted\\\"\\nline\" at 0,50 40x10\nmenu-item \"Save\" (Ctrl+S) at 10,0 40x10\n"
        );
    }
}
