# AGENTS.md

casement is a GUI library vibecoded by an agent, for agents. This is the
guide for an agent that writes an app with it, tests one, drives one, or
works on casement itself. The [README](README.md) says what everything is;
this says how to work.

## Writing an app

- One window: `casement::run_ui("Title", |ui, text| { ... })`. The closure
  draws a frame in `ui` (an `egui::Ui`, inside a central panel on the
  content's background) with `text` (a `casement::Text`).
- Many windows: implement `casement::App` (`title`, `frame`, and when needed
  `opened`, `closed`, `failed`) and call `casement::run(app, Options { app_id: "my-app".into(), ..Options::default() })`.
  For "open it, or go to the window showing it already", implement `take`
  (give the app back unless this window stands for it, doing what it would
  have) and `taken` (told the asking window): casement raises the window
  that took it, the one focused last first, on Wayland too.
  Keep a `Text` per window (`Text::system()?`) and call `text.end_frame(ctx)`
  once at the end of each frame.
- Use egui through `casement::egui`, never a crate of your own: the versions
  must match.
- Draw text with `Text` (`label`, `link`, `list`, `menu`, `menu_item`,
  `paint_at`, `atom`), never with egui's text (`ui.label`, `RichText`): it
  would look unlike the desktop, and it would not be in the scene.
- Whatever you draw by hand (with the painter, or egui widgets showing no
  `Text`), record in the scene, or agents will not see it:
  `casement::scene::record(ui.painter(), Role::Button, "what it does", rect)`.
  Name buttons by what they do (`fold Title`, `run tests`), and blocks of
  content by their text. Recorded right after a label of the same text and
  place, an item takes its place (a label that is an input).
- Colors come from `casement::theme::palette`; sizes in points.

## Testing an app (no desktop needed)

```rust
let mut driver = casement::testing::Driver::new();
driver.frame(vec![], |ui| app.frame(ui));            // first frame
println!("{}", driver.snapshot());                    // what shows, as text
driver.click_text("Save", |ui| app.frame(ui))?;       // by what it shows
driver.keys(&["Ctrl+S"], |ui| app.frame(ui))?;
driver.type_text("hello", |ui| app.frame(ui));
driver.screenshot()?.save("/tmp/app.png")?;           // then look at it
```

- Print `driver.snapshot()` when a test fails: it says what was there.
- Prefer clicking by text over coordinates; when a text is ambiguous, the
  error lists each thing showing it and its place, and `role:text` picks one.
- Frames are 0.1 s apart and nothing happens between them: run empty frames
  for what the app does on its own (animations, work in the background).
- Each frame's `FullOutput` is returned (an action's: its frames' appended),
  with the viewport commands an app sent (a title, a paste asked for).
- Screenshots need a GPU (a software one, such as lavapipe, will do); a test
  taking one should skip, saying so, when `screenshot()` answers `no GPU…`.

## Driving an app on the desktop

```bash
export CASEMENT_CONTROL=$XDG_RUNTIME_DIR/app.sock
my-app &                       # prints: casement: driven from …
casement-ctl help              # the commands
casement-ctl snapshot          # read before acting
casement-ctl click "Open…"
casement-ctl screenshot /tmp/app.png   # look at it when the text is not enough
casement-ctl quit
```

- Run the app in the background, wait for its socket to exist, and end it
  with `quit` (or `close` for one window) when done: it removes its socket.
- Snapshot again after each action that changes what shows; an action is
  answered once the window settled, so its effects are there.
- `window N` picks another window (a document opened in a window of its
  own); `windows` lists them, `[focused]` marking the one with the
  keyboard's focus (the one raised, after an app was taken).
- Places in snapshots and targets are in points; screenshots are in pixels
  (the answer says how many per point).
- The socket path must be shorter than 108 bytes: use `$XDG_RUNTIME_DIR`.
- Do not leave a socket running on a shared machine: whoever opens it drives
  the app.

## Working on casement

- `cargo test --workspace` runs everything; the tests use the fonts installed
  (Liberation) and, for screenshots, a GPU if there is one.
- `cargo run --example hello` with `CASEMENT_CONTROL` set is the quickest
  way to try a change by hand, and to drive it as above.
- casement must not know about any app: nothing of an app's (its types, its
  names, its constants) belongs here. Natasha, the editor it came from, is
  its first user; keep its tests passing when changing what it uses.
- Comments say what things are and why, in plain sentences, as the code
  around them does. Errors are strings an agent can act on: say what went
  wrong and what to do instead.
- Everything written here (code, docs, commits) is in English.
