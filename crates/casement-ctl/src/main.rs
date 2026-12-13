//! `casement-ctl`: drives an app of casement running with
//! `CASEMENT_CONTROL` set, through that socket (see `casement::control`).
//!
//! ```text
//! casement-ctl [--socket PATH] COMMAND...   one command, its words joined by spaces
//! casement-ctl [--socket PATH] -            commands from the standard input, one per line
//! ```
//!
//! The socket is `$CASEMENT_CONTROL` unless given. What the app answers is
//! printed (on the standard error, and the exit status is 1, when it went
//! wrong).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;

const USAGE: &str = "\
usage: casement-ctl [--socket PATH] COMMAND...
       casement-ctl [--socket PATH] -        (commands from the standard input, one per line)
the socket is $CASEMENT_CONTROL unless given; `casement-ctl help` lists the commands";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut socket = std::env::var("CASEMENT_CONTROL").ok().filter(|s| !s.is_empty());
    if let Some(i) = args.iter().position(|a| a == "--socket") {
        if i + 1 >= args.len() {
            eprintln!("--socket takes a path\n{USAGE}");
            return ExitCode::from(2);
        }
        socket = Some(args.remove(i + 1));
        args.remove(i);
    }
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let Some(socket) = socket else {
        eprintln!("no socket: give --socket PATH, or set CASEMENT_CONTROL as the app was run with\n{USAGE}");
        return ExitCode::from(2);
    };
    let stream = match UnixStream::connect(&socket) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cannot connect to {socket}: {e} (is the app running, with CASEMENT_CONTROL={socket}?)");
            return ExitCode::FAILURE;
        }
    };
    let commands: Vec<String> = if args == ["-"] {
        std::io::stdin().lock().lines().map_while(Result::ok).filter(|l| !l.trim().is_empty()).collect()
    } else {
        vec![args.join(" ")]
    };
    let mut answers = match stream.try_clone() {
        Ok(s) => BufReader::new(s).lines(),
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let mut out = &stream;
    for command in commands {
        if let Err(e) = writeln!(out, "{command}") {
            eprintln!("cannot send {command:?}: {e}");
            return ExitCode::FAILURE;
        }
        let mut lines = vec![];
        let ok = loop {
            match answers.next() {
                Some(Ok(line)) if line == "ok" => break true,
                Some(Ok(line)) if line == "error" => break false,
                Some(Ok(line)) => lines.push(line),
                _ => {
                    eprintln!("the app closed the connection (it ended?)");
                    return ExitCode::FAILURE;
                }
            }
        };
        if ok {
            for l in lines {
                println!("{l}");
            }
        } else {
            eprintln!("{command}: {}", lines.join("\n"));
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
