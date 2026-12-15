//! Remote control: an app running on the desktop, driven by an agent.
//!
//! When `CASEMENT_CONTROL` names a path, [`crate::run`] listens there on a
//! Unix socket for commands, one per line, and answers each with lines of
//! text and a last line, `ok` or `error` (the lines before it then say what
//! went wrong). Anyone who can open the socket drives the app: it is made
//! only when asked for, readable and writable by its owner alone.
//!
//! ```text
//! $ CASEMENT_CONTROL=/tmp/app.sock my-app &
//! $ casement-ctl --socket /tmp/app.sock snapshot
//! window 0 "My App" 900x760 points [focused]
//! menu "File" at 8,2 28x20
//! row "notes.txt" [selected] at 40,60 300x16
//! ok
//! $ casement-ctl --socket /tmp/app.sock click notes.txt
//! ok
//! ```
//!
//! Each action runs over a few frames of the window, as a person's would
//! (see [`crate::drive`]); its answer comes once the window settled (drew a
//! frame that asked for no other at once).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use egui::{Modifiers, PointerButton};

use crate::drive::{Action, Target};

/// The variable naming the socket to listen on.
pub const ENV: &str = "CASEMENT_CONTROL";

/// What can be asked of a running app.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Help,
    /// Its windows, by their numbers.
    Windows,
    /// Acts on window `n` from now on (on this connection).
    Window(usize),
    /// What the window shows, as text (see [`crate::Scene::dump`]).
    Snapshot,
    /// Writes a PNG of what the window shows.
    Screenshot(PathBuf),
    Act(Action),
    /// Closes the window.
    Close,
    /// Ends the app.
    Quit,
}

/// The commands, as `help` answers.
pub const HELP: &str = "\
commands (one per line; TARGET is a text shown, role:text, or @x,y in points):
  windows                     the windows open, by number
  window N                    act on window N from now on (0 at first)
  snapshot                    what the window shows: one line per thing, with its place
  screenshot PATH             write a PNG of the window (in pixels: see its pixels per point)
  click TARGET                also right-click, middle-click, double-click, triple-click;
                              keys held before it: Ctrl+click TARGET, Shift+right-click TARGET
  hover TARGET                move the pointer there, and leave it
  type TEXT                   type text (no keys: see key)
  key NAME...                 press keys one after the other: key Ctrl+S, key Alt+X Escape Enter
  scroll up|down N [TARGET]   turn the wheel N lines, over TARGET if given
  wait MS                     let the app run (what it does on its own shows)
  close                       close the window
  quit                        end the app
answers: lines of text, then a line `ok`, or `error` after what went wrong";

/// Parses a line of a command.
pub fn parse(line: &str) -> Result<Command, String> {
    let line = line.trim();
    let (verb, rest) = line.split_once(char::is_whitespace).map_or((line, ""), |(v, r)| (v, r.trim()));
    let none = |c: Command| if rest.is_empty() { Ok(c) } else { Err(format!("{verb} takes nothing after it")) };
    // Keys held for a click: `Ctrl+Shift+click`.
    let (held, verb) = match verb.rsplit_once('+') {
        Some((held, v)) if v.ends_with("click") => (Some(held), v),
        _ => (None, verb),
    };
    let modifiers = match held {
        Some(held) => crate::drive::parse_key(&format!("{held}+A"))?.1,
        None => Modifiers::NONE,
    };
    let click = |button, count| Ok(Command::Act(Action::Click { target: Target::parse(rest)?, button, count, modifiers }));
    match verb {
        "help" => none(Command::Help),
        "windows" => none(Command::Windows),
        "window" => rest.parse().map(Command::Window).map_err(|_| format!("window takes the number of a window, not {rest:?}")),
        "snapshot" => none(Command::Snapshot),
        "screenshot" if rest.is_empty() => Err("screenshot takes the path of the PNG to write".into()),
        "screenshot" => Ok(Command::Screenshot(PathBuf::from(rest))),
        "click" => click(PointerButton::Primary, 1),
        "right-click" => click(PointerButton::Secondary, 1),
        "middle-click" => click(PointerButton::Middle, 1),
        "double-click" => click(PointerButton::Primary, 2),
        "triple-click" => click(PointerButton::Primary, 3),
        "hover" => Ok(Command::Act(Action::Hover(Target::parse(rest)?))),
        "type" if rest.is_empty() => Err("type takes the text to type".into()),
        // The text as written after one space (spaces of its own kept).
        "type" => Ok(Command::Act(Action::Type(line["type".len() + 1..].to_string()))),
        "key" | "keys" if rest.is_empty() => Err("key takes the names of keys: key Ctrl+S".into()),
        "key" | "keys" => {
            let names: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
            for n in &names {
                crate::drive::parse_key(n)?;
            }
            Ok(Command::Act(Action::Keys(names)))
        }
        "scroll" => {
            let mut words = rest.splitn(3, char::is_whitespace);
            let sign = match words.next() {
                Some("down") => 1.0,
                Some("up") => -1.0,
                _ => return Err("scroll takes up or down, then how many lines: scroll down 3".into()),
            };
            let lines: f32 = words.next().and_then(|n| n.parse().ok()).ok_or("scroll takes how many lines: scroll down 3")?;
            Ok(Command::Act(match words.next().map(str::trim).filter(|t| !t.is_empty()) {
                Some(t) => Action::ScrollOver(Target::parse(t)?, sign * lines),
                None => Action::Scroll(sign * lines),
            }))
        }
        "wait" => rest.parse().map(|ms| Command::Act(Action::Wait(Duration::from_millis(ms)))).map_err(|_| format!("wait takes milliseconds, not {rest:?}")),
        "close" => none(Command::Close),
        "quit" => none(Command::Quit),
        "" => Err("an empty line is no command (try help)".into()),
        _ => Err(format!("{verb:?} is no command (try help)")),
    }
}

/// What the loop answers: the lines of the answer, or what went wrong.
pub(crate) type Reply = Result<String, String>;

/// A command of a connection, for the window it acts on.
pub(crate) struct Request {
    pub window: usize,
    pub command: Command,
    pub reply: mpsc::Sender<Reply>,
}

/// Listens on `path` (a socket left there by an app gone is replaced) and
/// hands each command read to `send`, which passes it to the loop; the
/// connection waits for its answer.
pub(crate) fn listen(path: &Path, send: impl Fn(Request) -> bool + Send + Clone + 'static) -> Result<(), String> {
    // The longest path of a socket, with its ending zero (`sun_path`, on Linux).
    if path.as_os_str().len() >= 108 {
        return Err(format!(
            "{ENV}={} is too long for a socket (at most 107 bytes): use a shorter path, such as $XDG_RUNTIME_DIR/app.sock",
            path.display()
        ));
    }
    if let Ok(m) = std::fs::symlink_metadata(path) {
        if !m.file_type().is_socket() {
            return Err(format!("{} is there and is no socket: {ENV} must name a socket to make", path.display()));
        }
        std::fs::remove_file(path).map_err(|e| format!("cannot replace the socket {}: {e}", path.display()))?;
    }
    let listener = UnixListener::bind(path).map_err(|e| format!("cannot listen on {}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let send = send.clone();
            std::thread::spawn(move || serve(stream, send));
        }
    });
    Ok(())
}

/// Answers the commands of a connection, one after the other.
fn serve(stream: UnixStream, send: impl Fn(Request) -> bool) {
    let Ok(read) = stream.try_clone() else { return };
    let mut out = stream;
    let mut window = 0;
    for line in BufReader::new(read).lines() {
        let Ok(line) = line else { return };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match parse(&line) {
            Err(e) => Err(e),
            Ok(Command::Help) => Ok(HELP.to_string()),
            Ok(command) => {
                let target = if let Command::Window(n) = command { n } else { window };
                let (reply, answer) = mpsc::channel();
                if !send(Request { window: target, command: command.clone(), reply }) {
                    let _ = writeln!(out, "the app ended\nerror");
                    return;
                }
                let answer = answer.recv().unwrap_or_else(|_| Err("the app ended".into()));
                if let (Command::Window(n), Ok(_)) = (&command, &answer) {
                    window = *n;
                }
                answer
            }
        };
        let (text, last) = match reply {
            Ok(t) => (t, "ok"),
            Err(e) => (e, "error"),
        };
        let text = text.trim_end();
        let written = if text.is_empty() { writeln!(out, "{last}") } else { writeln!(out, "{text}\n{last}") };
        if written.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn commands_read_as_written() {
        assert_eq!(parse("snapshot"), Ok(Command::Snapshot));
        assert_eq!(parse("  windows "), Ok(Command::Windows));
        assert_eq!(parse("window 2"), Ok(Command::Window(2)));
        assert_eq!(parse("screenshot /tmp/a b.png"), Ok(Command::Screenshot("/tmp/a b.png".into())));
        let click = |target, button, count, modifiers| Ok(Command::Act(Action::Click { target, button, count, modifiers }));
        assert_eq!(parse("click Copy Link"), click(Target::Text("Copy Link".into()), PointerButton::Primary, 1, Modifiers::NONE));
        assert_eq!(parse("right-click @10,20"), click(Target::At(pos2(10.0, 20.0)), PointerButton::Secondary, 1, Modifiers::NONE));
        assert_eq!(parse("double-click row:a.txt"), click(Target::Text("row:a.txt".into()), PointerButton::Primary, 2, Modifiers::NONE));
        let ctrl = crate::drive::parse_key("Ctrl+A").unwrap().1;
        assert_eq!(parse("Ctrl+click x"), click(Target::Text("x".into()), PointerButton::Primary, 1, ctrl));
        assert_eq!(parse("type  two  spaces"), Ok(Command::Act(Action::Type(" two  spaces".into()))));
        assert_eq!(parse("key Ctrl+S Escape"), Ok(Command::Act(Action::Keys(vec!["Ctrl+S".into(), "Escape".into()]))));
        assert_eq!(parse("scroll down 3"), Ok(Command::Act(Action::Scroll(3.0))));
        assert_eq!(parse("scroll up 2 notes"), Ok(Command::Act(Action::ScrollOver(Target::Text("notes".into()), -2.0))));
        assert_eq!(parse("wait 250"), Ok(Command::Act(Action::Wait(Duration::from_millis(250)))));
        for bad in ["", "frobnicate", "snapshot now", "window one", "key", "key Ctrl+Nope", "scroll sideways 2", "click", "type"] {
            assert!(parse(bad).is_err(), "{bad:?} parsed");
        }
    }

    #[test]
    fn connections_get_answers_line_by_line() {
        let dir = std::env::temp_dir().join(format!("casement-control-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.sock");
        // A loop that answers each command with its window and what it is.
        let send = |r: Request| {
            let answer = match r.command {
                Command::Window(9) => Err("no window 9".to_string()),
                c => Ok(format!("{} {c:?}", r.window)),
            };
            r.reply.send(answer).is_ok()
        };
        listen(&path, send).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let stream = UnixStream::connect(&path).unwrap();
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        let mut ask = |command: &str| {
            writeln!(&stream, "{command}").unwrap();
            let mut answer = vec![];
            loop {
                let line = lines.next().unwrap().unwrap();
                let last = line == "ok" || line == "error";
                answer.push(line);
                if last {
                    return answer;
                }
            }
        };
        assert_eq!(ask("snapshot"), ["0 Snapshot", "ok"]);
        assert_eq!(ask("window 1"), ["1 Window(1)", "ok"]);
        assert_eq!(ask("snapshot"), ["1 Snapshot", "ok"]);
        assert_eq!(ask("window 9"), ["no window 9", "error"]);
        assert_eq!(ask("snapshot"), ["1 Snapshot", "ok"]);
        assert_eq!(ask("nonsense"), ["\"nonsense\" is no command (try help)", "error"]);
        assert_eq!(ask("help").last().map(String::as_str), Some("ok"));
        // A socket left there is replaced; anything else is not.
        listen(&path, send).unwrap();
        let file = dir.join("file");
        std::fs::write(&file, "keep").unwrap();
        assert!(listen(&file, send).unwrap_err().contains("no socket"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
