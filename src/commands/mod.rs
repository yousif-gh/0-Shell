//! Builtin dispatch, the small builtins, and shared helpers.

mod files;
mod ls;

use crate::{Shell, sys};
use std::fmt::Display;
use std::io::{self, Write};
use std::{env, path::PathBuf};

pub enum Flow {
    Continue(i32),
    Exit(i32),
}

pub const BUILTINS: &[&str] = &[
    "cat", "cd", "cp", "echo", "exit", "help", "history", "ls", "mkdir", "mv", "pwd", "rm",
];

pub fn run(shell: &mut Shell, argv: &[String]) -> Flow {
    let (name, args) = (argv[0].as_str(), &argv[1..]);
    let status = match name {
        "echo" => echo(args),
        "pwd" => pwd(),
        "cd" => cd(args),
        "exit" => return exit(args, shell.status),
        "help" => help(),
        "history" => history(shell),
        "ls" => ls::ls(args),
        "cat" => files::cat(args),
        "cp" => files::cp(args),
        "mv" => files::mv(args),
        "rm" => files::rm(args),
        "mkdir" => files::mkdir(args),
        _ => {
            err(format!("Command '{name}' not found"));
            127
        }
    };
    let _ = io::stdout().flush();
    Flow::Continue(status)
}

/// Print an error to stderr, red on a terminal.
pub fn err(msg: impl Display) {
    let _ = io::stdout().flush();
    if sys::is_tty(2) {
        eprintln!("\x1b[31m{msg}\x1b[0m");
    } else {
        eprintln!("{msg}");
    }
}

/// `io::Error` text without std's " (os error N)" suffix, like coreutils.
pub fn os_msg(e: &io::Error) -> String {
    let s = e.to_string();
    match s.rfind(" (os error") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// Split `-abc` style flags (all must be in `allowed`) from operands.
/// `--` ends flags; a lone `-` is an operand.
pub fn parse_flags<'a>(
    cmd: &str,
    args: &'a [String],
    allowed: &str,
) -> Result<(String, Vec<&'a String>), ()> {
    let mut flags = String::new();
    let mut operands = Vec::new();
    let mut done = false;
    for a in args {
        if done || !a.starts_with('-') || a == "-" {
            operands.push(a);
        } else if a == "--" {
            done = true;
        } else {
            for c in a[1..].chars() {
                if !allowed.contains(c) {
                    err(format!("{cmd}: invalid option -- '{c}'"));
                    return Err(());
                }
                flags.push(c);
            }
        }
    }
    Ok((flags, operands))
}

fn echo(args: &[String]) -> i32 {
    let (newline, args) = match args.first().map(String::as_str) {
        Some("-n") => (false, &args[1..]),
        _ => (true, args),
    };
    let mut out = io::stdout().lock();
    let _ = write!(out, "{}", args.join(" "));
    if newline {
        let _ = writeln!(out);
    }
    0
}

fn pwd() -> i32 {
    match env::current_dir() {
        Ok(p) => {
            println!("{}", p.display());
            0
        }
        Err(e) => {
            err(format!("pwd: {}", os_msg(&e)));
            1
        }
    }
}

fn cd(args: &[String]) -> i32 {
    if args.len() > 1 {
        err("cd: too many arguments");
        return 1;
    }
    let target: PathBuf = match args.first().map(String::as_str) {
        None => match env::var("HOME") {
            Ok(h) => h.into(),
            Err(_) => {
                err("cd: HOME not set");
                return 1;
            }
        },
        Some("-") => match env::var("OLDPWD") {
            Ok(o) => {
                println!("{o}");
                o.into()
            }
            Err(_) => {
                err("cd: OLDPWD not set");
                return 1;
            }
        },
        Some(p) => p.into(),
    };
    let old = env::current_dir().ok();
    if let Err(e) = env::set_current_dir(&target) {
        err(format!("cd: {}: {}", target.display(), os_msg(&e)));
        return 1;
    }
    // SAFETY: the shell is single-threaded; nothing reads env concurrently.
    unsafe {
        if let Some(old) = old {
            env::set_var("OLDPWD", old);
        }
        if let Ok(now) = env::current_dir() {
            env::set_var("PWD", now);
        }
    }
    0
}

fn exit(args: &[String], last_status: i32) -> Flow {
    match args {
        [] => Flow::Exit(last_status),
        [n] => match n.parse::<i64>() {
            Ok(code) => Flow::Exit((code & 0xff) as i32),
            Err(_) => {
                err(format!("exit: {n}: numeric argument required"));
                Flow::Exit(2)
            }
        },
        _ => {
            err("exit: too many arguments");
            Flow::Continue(1)
        }
    }
}

fn history(shell: &Shell) -> i32 {
    for (i, line) in shell.history.iter().enumerate() {
        println!("{:>5}  {line}", i + 1);
    }
    0
}

fn help() -> i32 {
    println!(
        "\
0-shell builtins:
  echo [-n] [args...]       print arguments
  cd [dir | -]              change directory (default: $HOME)
  pwd                       print working directory
  ls [-l] [-a] [-F] [path]  list directory contents
  cat [file...]             print files (stdin if none)
  cp [-r] src... dest       copy files
  mv src... dest            move / rename files
  rm [-r] [-f] path...      remove files or directories
  mkdir [-p] dir...         create directories
  history                   show command history
  help                      show this help
  exit [code]               leave the shell

Syntax: 'single' and \"double\" quotes, \\ escapes, $VAR / ${{VAR}} / $?,
~ for $HOME, cmd1 ; cmd2 chaining.
Keys: Tab completes, Up/Down history, Ctrl+C cancels line, Ctrl+D exits."
    );
    0
}
