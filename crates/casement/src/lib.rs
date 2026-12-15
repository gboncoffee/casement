//! # casement
//!
//! A GUI library vibecoded by an agent, meant for agents to use: to write
//! apps with windows, and to see and drive them without eyes or hands.
//!
//! - **Windows** ([`run`], [`run_ui`], [`App`]): windows of winit drawn by
//!   wgpu through egui, as many as an app opens, none above the others; one
//!   open raised in place of opening another that it stands for.
//!   egui is the immediate mode layer apps are written in; it is
//!   [re-exported](egui) so versions never drift.
//! - **Text** ([`Text`], [`Look`]): all text set by the desktop's own
//!   pipeline (fontconfig, HarfRust, FreeType: [`typography`]), so it looks
//!   like the rest of the desktop, in labels, links, lists and menus.
//! - **A theme** ([`theme`]): Liberation fonts and the Tomorrow Night
//!   Bright palette, installed by [`setup`].
//! - **Pictures** ([`Pictures`]): images read from files, read again when
//!   they change.
//!
//! And, for agents:
//!
//! - **The scene** ([`scene`]): everything a window shows, as text, with
//!   where it is: what an agent reads instead of looking.
//! - **Driving** ([`drive`]): clicks on what shows a text, keys named as
//!   people name them (`Ctrl+S`), typing, the wheel.
//! - **Headless windows** ([`testing::Driver`]): frames of an app run
//!   without a desktop, for tests, read and driven as above, and
//!   screenshots of them.
//! - **Remote control** ([`control`]): an app running on the desktop,
//!   driven from a socket (with `casement-ctl`) when `CASEMENT_CONTROL`
//!   names one: snapshots, screenshots, clicks and keys.

mod atlas;
mod capture;
pub mod control;
pub mod drive;
mod input;
pub mod picture;
pub mod scene;
pub mod testing;
mod text;
pub mod theme;
mod raise;
mod window;

pub use casement_text as typography;
pub use egui;
pub use image;

pub use atlas::Atlas;
pub use input::click;
pub use picture::{Pictures, fit, read_picture};
pub use scene::{Item, Role, Scene};
pub use text::{Look, Text};
pub use window::{App, Options, run, run_ui};

/// Sets up an egui context as casement's windows are: the theme installed
/// (see [`theme::install`]) and the scene recorded (see [`scene`]). Windows
/// and the headless driver do it themselves.
pub fn setup(ctx: &egui::Context) {
    theme::install(ctx);
    scene::install(ctx);
}
