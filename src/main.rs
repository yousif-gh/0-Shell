mod commands;
mod editor;
mod parser;
mod sys;

use commands::Flow;
use editor::Input;
use std::env;

pub struct Shell {
    pub history: Vec<String>,
    pub status: i32,
}

fn main() {
    sys::install_sigint_handler();
    let mut shell = Shell {
        history: Vec::new(),
        status: 0,
    };
    let code = repl(&mut shell);
    std::process::exit(code);
}

fn repl(shell: &mut Shell) -> i32 {
    loop {
        let mut line = match editor::read_line(&prompt(shell.status), &shell.history) {
            Input::Line(l) => l,
            Input::Interrupted => {
                shell.status = 130;
                continue;
            }
            Input::Eof => {
                if sys::is_tty(0) {
                    println!("exit");
                }
                return shell.status;
            }
        };

        // Keep reading while a quote or trailing backslash is open.
        let commands = loop {
            match parser::parse(&line, shell.status) {
                Ok(cmds) => break Some(cmds),
                Err(parser::Incomplete) => match editor::read_line("> ", &shell.history) {
                    Input::Line(more) => {
                        line.push('\n');
                        line.push_str(&more);
                    }
                    Input::Interrupted => break None,
                    Input::Eof => {
                        commands::err("0-shell: unexpected EOF while looking for matching quote");
                        shell.status = 2;
                        break None;
                    }
                },
            }
        };

        if !line.trim().is_empty() && shell.history.last() != Some(&line) {
            shell.history.push(line);
        }

        for argv in commands.unwrap_or_default() {
            match commands::run(shell, &argv) {
                Flow::Continue(status) => shell.status = status,
                Flow::Exit(code) => return code,
            }
        }
    }
}

/// `~/dir $ ` (colored) on a terminal, plain `$ ` otherwise.
fn prompt(last_status: i32) -> String {
    if !sys::is_tty(0) {
        return "$ ".into();
    }
    let cwd = env::current_dir().unwrap_or_else(|_| "?".into());
    let home = env::var("HOME").unwrap_or_default();
    // strip_prefix compares whole components: /home/yo does not match /home/you.
    let cwd = match cwd.strip_prefix(&home) {
        Ok(rest) if !home.is_empty() && rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) if !home.is_empty() => format!("~/{}", rest.display()),
        _ => cwd.display().to_string(),
    };
    let sign = if last_status == 0 { "32" } else { "31" };
    format!("\x1b[1;34m{cwd}\x1b[0m \x1b[1;{sign}m$\x1b[0m ")
}
