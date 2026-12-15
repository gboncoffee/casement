# casement

**A GUI library vibecoded by an agent, meant for agents to use.**

Every line here was written by an AI agent (Claude), and the library is built
for agents in turn: to write desktop apps with, and to *see* and *drive*
those apps without eyes or hands. Everything a window shows can be read as
text, found by what it says, clicked, typed into, and photographed, both in
tests (no desktop needed) and in an app running on the desktop (through a
socket).

The idea comes from Curtis Yarvin's essay
[Toward the self-driving computer](https://graymirror.substack.com/p/toward-the-self-driving-computer):
a computer that writes its own apps, its user supervising it. Apps written by
agents need a GUI layer agents can work with on their own; this is one.

casement was taken out of Natasha, an
editor of hypertext documents, whose windows it draws.

## What it is

- **Windows** (`run`, `run_ui`, `App`): windows of [winit](https://github.com/rust-windowing/winit)
  drawn by [wgpu](https://wgpu.rs) through [egui](https://github.com/emilk/egui),
  as many as an app opens, none above the others, the program ending with
  the last one. egui is the immediate mode layer apps are written in;
  casement re-exports it (`casement::egui`) so versions never drift.
- **Text** (`Text`, `Look`): all text is set by the desktop's own pipeline
  (fontconfig, HarfRust, FreeType: the `casement-text` crate, re-exported as
  `casement::typography`), never by egui's text engine, so it looks like the
  rest of the desktop. Labels, links, lists, menus, text painted anywhere.
- **A theme** (`theme`): Liberation fonts and the Tomorrow Night Bright palette.
- **Pictures** (`Pictures`): PNG, JPEG, GIF, WebP and BMP files as textures,
  read again when they change.

And, for agents:

- **The scene** (`scene`): every frame, each thing a window shows is recorded
  with its role, its text and its place. That is what an agent reads instead
  of looking.
- **Driving** (`drive`): click what shows a text, press keys named as people
  name them (`Ctrl+S`), type, turn the wheel, wait.
- **Headless windows** (`testing::Driver`): frames of an app run without a
  desktop, for tests, read and driven as above.
- **Screenshots**: of a headless window (on any GPU, a software one will do)
  or of a window on the desktop.
- **Remote control** (`control`, `casement-ctl`): an app running on the
  desktop, driven from a Unix socket when `CASEMENT_CONTROL` names one.
- **Errors that say what to do**: a click on a text nothing shows answers
  with what shows instead; one on a text several things show, with where each is.

## An app

```rust
use casement::theme::palette;
use casement::{Look, Text};

fn main() -> Result<(), String> {
    let fruits = ["alpha", "beta", "gamma"];
    let mut selected = None;
    casement::run_ui("Fruits", move |ui, text: &mut Text| {
        text.label(ui, &[("Choose one:", Look::new(palette::YELLOW))]);
        let rows: Vec<Vec<(String, Look)>> = fruits.iter().map(|f| vec![(f.to_string(), Look::new(palette::FOREGROUND))]).collect();
        if let Some(i) = text.list(ui, &rows, selected) {
            selected = Some(i);
        }
    })
}
```

`run_ui` is an app of one window drawn by a closure. An app of many windows
implements `App` (its title, a frame, the apps it opens in windows of their
own, whether it closed) and runs with `casement::run(app, Options { app_id, .. })`.
An app asked for is offered first to the windows open, the one focused last
first (`App::take`): one that stands for it (it shows the same document, say)
takes it and is raised over the others in its place, no window opening, and
the window that asked is told (`App::taken`). On Wayland, where winit cannot
raise a window, it is raised through xdg-activation, with a token granted to
the window that asked (the one the user acted in).
[`examples/hello.rs`](crates/casement/examples/hello.rs) has a menu, a list and a
line to type in:

```bash
cargo run --example hello
```

What a window draws by hand (not through `Text`) goes into the scene with
`casement::scene::record(ui.painter(), Role::Block, "the text", rect)`, so
agents see it too.

## Reading a window: the scene

```text
window 0 "Hello" 900x760 points [focused]
menu "File" at 16,10 26x16
label "Choose one:" at 8,29 76x16
row "alpha" at 4,45 892x16
row "beta" [selected] at 4,61 892x16
row "gamma" at 4,77 892x16
input "> hi there▏" at 8,105 89x17
label "chose beta" at 8,134 66x16
menu-item "Clear" (Escape) at 23,33 89x20
```

First the window: its number, its title, its size, and `[focused]` when it
has the keyboard's focus. Then one line per thing shown, from the top of the window down (a popup's after
what it is over): its role (`label`, `text`, `link`, `row`, `menu`,
`menu-item`, `button`, `input`, `block`, `image`), its text, whether it is
selected, the key of a menu item, and its place in points. Only what shows is
there: what is scrolled away is not.

A **target** names a thing to act on: its text (`beta`), or a part of it
(`bet`) when that is all one thing shows, or `role:text` (`row:beta`) when
several show it, or a place, `@x,y`, in points. Of several things showing
the same text, the one on top (in a popup) and then the one there to be
clicked is taken.

## Testing headless

```rust
use casement::testing::Driver;

let mut text = casement::Text::system().unwrap();
let mut opened = false;
let mut ui = |ui: &mut casement::egui::Ui| {
    if text.link(ui, "Open").clicked() {
        opened = true;
    }
    text.end_frame(ui.ctx());
};
let mut driver = Driver::new();              // 900x760 points
driver.frame(vec![], &mut ui);               // a frame, no input
assert!(driver.snapshot().contains("link \"Open\""));
driver.click_text("Open", &mut ui).unwrap(); // move, press, release, leave
assert!(opened);
driver.screenshot().unwrap().save("/tmp/shot.png").unwrap();
```

Frames are a tenth of a second apart, and nothing happens between them but
what they are given: to let an app show what it does on its own, run frames
without input. `Driver` also has `click`, `right_click`, `right_click_text`,
`type_text`, `keys`, `act` (any `drive::Action`), `find`, `scene` and
`area_rect`.

## Driving an app on the desktop

Run any casement app with `CASEMENT_CONTROL` naming a socket, and drive it
with `casement-ctl` (or anything that writes lines to a Unix socket, such as
`socat`):

```bash
CASEMENT_CONTROL=$XDG_RUNTIME_DIR/hello.sock cargo run --example hello &
export CASEMENT_CONTROL=$XDG_RUNTIME_DIR/hello.sock
cargo run -p casement-ctl -- snapshot
cargo run -p casement-ctl -- click beta
cargo run -p casement-ctl -- type hi there
cargo run -p casement-ctl -- key Ctrl+S Escape
cargo run -p casement-ctl -- screenshot /tmp/hello.png
cargo run -p casement-ctl -- quit
```

| Command | Does |
|---|---|
| `windows` | the windows open, by number |
| `window N` | act on window N from now on (0 at first) |
| `snapshot` | what the window shows (see above) |
| `screenshot PATH` | writes a PNG of the window (in pixels: the answer says how many per point) |
| `click TARGET` | also `right-click`, `middle-click`, `double-click`, `triple-click`; keys held before it: `Ctrl+click TARGET` |
| `hover TARGET` | moves the pointer there, and leaves it |
| `type TEXT` | types text, as a keyboard does |
| `key NAME...` | presses keys one after the other: `key Alt+X Escape Enter` |
| `scroll up\|down N [TARGET]` | turns the wheel N lines, over TARGET if given |
| `wait MS` | lets the app run (what it does on its own shows) |
| `close`, `quit` | closes the window, ends the app |

Each answer is lines of text and a last line, `ok` or `error` (the lines
before it then say what went wrong); `casement-ctl` prints them and exits
with 1 on an error, and with `-` reads commands from its standard input.
An action is answered once the window settled (drew a frame that asked for no
other at once).

Anyone who can open the socket drives the app: it is made only when
`CASEMENT_CONTROL` is set, readable and writable by its owner alone, and
removed when the app ends. A socket's path is at most 107 bytes long;
`$XDG_RUNTIME_DIR` is a good place for it.

## Text rendering

No text goes through egui's text engine, whose own rasterizer, hinting,
contrast curve and whole pixel glyph positions make small text look unlike
the desktop's. All text goes through `casement-text`, the same pipeline Qt and
Pango use on the desktop, so it looks like the rest of it; egui only lays out
the widgets, as large as `casement-text` measures their text:

- Sizes are in points, converted with the desktop's font resolution
  (`Xft.dpi`): 10 for a window's own text (`theme::UI_POINTS`).
- Fonts come from fontconfig: the requested family and style (Liberation Sans
  and Liberation Mono), and, for each grapheme the font lacks, the font
  fontconfig picks for that character (what `fc-match "Liberation
  Sans:charset=…"` answers), then any font of its sorted list that covers it.
- Hinting, antialiasing and synthetic oblique/bold are those fontconfig
  configures for each font (`hintstyle`, `antialias`, `matrix`, `embolden`).
- Glyphs are positioned at quarter pixels horizontally, on whole pixels
  vertically, and drawn 1:1 from a texture atlas.
- Text can be justified (`typography::Align::Justify`): its lines but the
  last stretch the spaces between their words to fill the column, not those
  of monospace text nor no-break spaces.
- A paragraph can leave room above each of its lines
  (`typography::LayoutOptions::above`), for what an app draws over its words.

Not supported yet: color emoji (color fonts are skipped in favor of outline
ones such as Noto Emoji), LCD subpixel rendering (`rgba` other than `none` is
drawn in grayscale) and bidirectional text.

## Crates

| Crate | Role |
|---|---|
| `casement-text` | The typographic stack, independent of any GUI: fontconfig (loaded at run time) matches fonts, finds a fallback font for every character the requested one lacks and dictates rendering options; HarfRust shapes; UAX #14 line breaking and grapheme clusters give lines and cursor positions; FreeType hints and rasterizes. |
| `casement` | The windows and their loop (`window.rs`), the glyph atlas (`atlas.rs`), text widgets (`text.rs`), the theme (`theme.rs`), pictures (`picture.rs`), the scene (`scene.rs`), driving (`drive.rs`), screenshots (`capture.rs`), the headless driver (`testing.rs`) and remote control (`control.rs`). |
| `casement-ctl` | Drives an app through its control socket. |

## Requirements

Linux (winit's Wayland or X11), fontconfig, the Liberation fonts
(`liberation-sans-fonts` and `liberation-mono-fonts` on Fedora), and a GPU
wgpu can draw with (Vulkan or OpenGL; for headless screenshots a software one
such as lavapipe will do). [`AGENTS.md`](AGENTS.md) is the guide for agents
working with or on casement.
