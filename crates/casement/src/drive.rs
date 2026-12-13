//! Driving a window as a person would, from words: what to click (by the
//! text it shows, see [`crate::scene`], or by its place), keys to press,
//! text to type, the wheel to turn. Each action becomes the input of a few
//! frames, one after the other (a click: the pointer moved there, the
//! button pressed, then released, then the pointer gone), the same for the
//! headless driver ([`crate::testing::Driver`]) and for an app running
//! under remote control ([`crate::control`]).

use std::time::Duration;

use egui::{Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, TouchPhase, Vec2, pos2};

use crate::scene::Scene;

/// Where to click: on the thing showing a text (see [`Scene::find`]), or at
/// a place, in points.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Text(String),
    At(Pos2),
}

impl Target {
    /// `@x,y` is a place; anything else, a text.
    pub fn parse(s: &str) -> Result<Target, String> {
        let s = s.trim();
        if s.is_empty() {
            return Err("what to act on is missing: a text it shows, or @x,y".into());
        }
        if let Some(at) = s.strip_prefix('@')
            && let Some((x, y)) = at.split_once(',')
            && let (Ok(x), Ok(y)) = (x.trim().parse(), y.trim().parse())
        {
            return Ok(Target::At(pos2(x, y)));
        }
        Ok(Target::Text(s.to_string()))
    }

    /// The place to act at: the middle of the thing found.
    pub fn place(&self, scene: &Scene) -> Result<Pos2, String> {
        match self {
            Target::At(p) => Ok(*p),
            Target::Text(t) => scene.find(t).map(|i| i.rect.center()),
        }
    }
}

/// What a person does to a window.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Clicks (`count` times, 2 a double click) with `button`, holding `modifiers`.
    Click { target: Target, button: PointerButton, count: u32, modifiers: Modifiers },
    /// Moves the pointer over something, and leaves it there.
    Hover(Target),
    /// Types text (as a keyboard does: no keys of its own, see [`Action::Key`]).
    Type(String),
    /// Presses keys one after the other, each named as `Ctrl+Shift+S`,
    /// `Escape`, `Enter`, `Left`, `F5`.
    Keys(Vec<String>),
    /// Turns the wheel this many lines where the pointer is (positive:
    /// down, the content moving up).
    Scroll(f32),
    /// Moves the pointer over something, then turns the wheel.
    ScrollOver(Target, f32),
    /// Lets the app run this long (what it does on its own shows).
    Wait(Duration),
}

/// The input of one frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub events: Vec<Event>,
    /// How long to wait before it (only a wait has one).
    pub delay: Duration,
}

impl Step {
    pub fn of(events: Vec<Event>) -> Step {
        Step { events, delay: Duration::ZERO }
    }
}

/// `events`, the keys held as `modifiers` before them (when any are).
fn holding(modifiers: Modifiers, events: Vec<Event>) -> Vec<Event> {
    match modifiers.is_none() {
        true => events,
        false => [Event::ModifiersChanged(modifiers)].into_iter().chain(events).collect(),
    }
}

/// `events`, the keys held as `modifiers` let go after them (when any were).
fn letting_go(modifiers: Modifiers, mut events: Vec<Event>) -> Vec<Event> {
    if !modifiers.is_none() {
        events.push(Event::ModifiersChanged(Modifiers::NONE));
    }
    events
}

/// Parses a key as named: modifiers (`Ctrl`, `Alt`, `Shift`, `Cmd`) and a
/// key of egui's (`S`, `Escape`, `Enter`, `Left` or `ArrowLeft`, `F5`,
/// `Space`, `Delete`…).
pub fn parse_key(name: &str) -> Result<(Key, Modifiers), String> {
    let mut modifiers = Modifiers::NONE;
    let mut parts: Vec<&str> = name.split('+').collect();
    // `Ctrl++`: the last key is the plus.
    if name.ends_with("++") {
        parts.truncate(parts.len() - 2);
        parts.push("+");
    }
    let key = parts.pop().filter(|k| !k.is_empty()).ok_or_else(|| format!("no key in {name:?}"))?;
    for m in parts {
        match m.to_lowercase().as_str() {
            "ctrl" | "control" => modifiers.ctrl = true,
            "alt" | "option" => modifiers.alt = true,
            "shift" => modifiers.shift = true,
            "cmd" | "command" | "super" | "meta" => modifiers.mac_cmd = true,
            _ => return Err(format!("{m:?} in {name:?} is no modifier (Ctrl, Alt, Shift, Cmd)")),
        }
    }
    modifiers.command = modifiers.ctrl || modifiers.mac_cmd;
    let upper = key.to_uppercase();
    let key = Key::from_name(key)
        .or_else(|| Key::from_name(&upper))
        .or_else(|| (key.chars().count() > 1).then(|| capitalized(key)).and_then(|k| Key::from_name(&k)))
        .ok_or_else(|| format!("{key:?} is no key (as egui names them: A, Escape, Enter, Tab, Left, F5, Space…)"))?;
    Ok((key, modifiers))
}

/// The wheel turned `lines` lines down (up, if negative).
fn wheel(lines: f32) -> Event {
    Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: Vec2::new(0.0, -lines),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c.flat_map(char::to_lowercase)).collect()).unwrap_or_default()
}

impl Action {
    /// The input of the frames that do it, on the window whose last frame
    /// showed `scene` (where what is clicked is found).
    pub fn steps(&self, scene: &Scene) -> Result<Vec<Step>, String> {
        Ok(match self {
            Action::Click { target, button, count, modifiers } => {
                let at = target.place(scene)?;
                let mut steps = vec![Step::of(holding(*modifiers, vec![Event::PointerMoved(at)]))];
                for _ in 0..(*count).max(1) {
                    for pressed in [true, false] {
                        steps.push(Step::of(vec![Event::PointerButton { pos: at, button: *button, pressed, modifiers: *modifiers }]));
                    }
                }
                // Left where it was, the pointer does not hover what shows next.
                steps.push(Step::of(letting_go(*modifiers, vec![Event::PointerGone])));
                steps
            }
            Action::Hover(target) => vec![Step::of(vec![Event::PointerMoved(target.place(scene)?)])],
            Action::Type(text) => vec![Step::of(vec![Event::Text(text.clone())])],
            Action::Keys(names) => {
                let mut steps = vec![];
                for name in names {
                    let (key, modifiers) = parse_key(name)?;
                    let key = |pressed| Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers };
                    steps.push(Step::of(holding(modifiers, vec![key(true)])));
                    steps.push(Step::of(letting_go(modifiers, vec![key(false)])));
                }
                steps
            }
            Action::Scroll(lines) => vec![Step::of(vec![wheel(*lines)])],
            Action::ScrollOver(target, lines) => {
                vec![Step::of(vec![Event::PointerMoved(target.place(scene)?)]), Step::of(vec![wheel(*lines)])]
            }
            Action::Wait(d) => vec![Step { delay: *d, ..Step::default() }],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Item, Role};
    use egui::{Rect, vec2};

    #[test]
    fn keys_are_named_as_people_name_them() {
        let ctrl_shift = Modifiers { ctrl: true, shift: true, command: true, ..Modifiers::NONE };
        assert_eq!(parse_key("Ctrl+Shift+S"), Ok((Key::S, ctrl_shift)));
        assert_eq!(parse_key("ctrl+shift+s"), Ok((Key::S, ctrl_shift)));
        assert_eq!(parse_key("Escape"), Ok((Key::Escape, Modifiers::NONE)));
        assert_eq!(parse_key("escape"), Ok((Key::Escape, Modifiers::NONE)));
        assert_eq!(parse_key("Left"), Ok((Key::ArrowLeft, Modifiers::NONE)));
        assert_eq!(parse_key("Alt+X").map(|(k, m)| (k, m.alt)), Ok((Key::X, true)));
        assert_eq!(parse_key("Ctrl++").map(|(k, _)| k), Ok(Key::Plus));
        assert!(parse_key("Hyper+S").unwrap_err().contains("no modifier"));
        assert!(parse_key("Ctrl+Nope").unwrap_err().contains("no key"));
    }

    #[test]
    fn targets_are_texts_or_places() {
        assert_eq!(Target::parse("@10,20.5"), Ok(Target::At(pos2(10.0, 20.5))));
        assert_eq!(Target::parse(" Copy Link "), Ok(Target::Text("Copy Link".into())));
        assert_eq!(Target::parse("@home"), Ok(Target::Text("@home".into())));
        assert!(Target::parse("").is_err());
    }

    #[test]
    fn clicks_move_press_release_and_leave() {
        let scene = Scene { items: vec![Item::new(Role::Link, "go", Rect::from_min_size(pos2(10.0, 10.0), vec2(20.0, 10.0)))] };
        let click = Action::Click { target: Target::Text("go".into()), button: PointerButton::Primary, count: 2, modifiers: Modifiers::NONE };
        let steps = click.steps(&scene).unwrap();
        assert_eq!(steps.len(), 6);
        assert_eq!(steps[0].events, [Event::PointerMoved(pos2(20.0, 15.0))]);
        assert!(matches!(steps[3].events[0], Event::PointerButton { pressed: true, .. }));
        assert_eq!(steps[5].events, [Event::PointerGone]);
        let missing = Action::Hover(Target::Text("nowhere".into()));
        assert!(missing.steps(&scene).unwrap_err().starts_with("nothing shows"));
    }
}
