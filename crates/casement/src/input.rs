//! Clicks, as people name them.

use egui::{PointerButton, Response};

/// The click on a widget, if any: the button (`"Left"`, `"Right"` or
/// `"Middle"`, to be named with the keys held as an app names keys) and how
/// many times (2 a double click, 3 a triple one).
pub fn click(response: &Response) -> Option<(&'static str, u32)> {
    for (button, name) in [(PointerButton::Primary, "Left"), (PointerButton::Secondary, "Right"), (PointerButton::Middle, "Middle")] {
        if response.clicked_by(button) {
            let count = if response.triple_clicked_by(button) {
                3
            } else if response.double_clicked_by(button) {
                2
            } else {
                1
            };
            return Some((name, count));
        }
    }
    None
}
