//! Turns a raw input line into commands (split on `;`) of arguments.
//! Handles '…' and "…" quoting, backslash escapes, `$VAR`/`${VAR}`/`$?`
//! expansion and a leading `~`.

use std::env;
use std::iter::Peekable;
use std::str::Chars;

/// The line ends inside a quote or after a trailing `\`: more input needed.
#[derive(Debug, PartialEq)]
pub struct Incomplete;

pub fn parse(line: &str, last_status: i32) -> Result<Vec<Vec<String>>, Incomplete> {
    let mut cmds = Vec::new();
    let mut argv = Vec::new();
    let mut word = String::new();
    // A word has started even if empty, e.g. `""`.
    let mut started = false;
    let mut chars = line.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\n' => flush(&mut argv, &mut word, &mut started),
            ';' => {
                flush(&mut argv, &mut word, &mut started);
                cmds.push(std::mem::take(&mut argv));
            }
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(ch) => word.push(ch),
                        None => return Err(Incomplete),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(n @ ('"' | '\\' | '$' | '`')) => word.push(n),
                            Some('\n') => {}
                            Some(n) => {
                                word.push('\\');
                                word.push(n);
                            }
                            None => return Err(Incomplete),
                        },
                        Some('$') => expand_var(&mut chars, &mut word, last_status),
                        Some(ch) => word.push(ch),
                        None => return Err(Incomplete),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') => {}
                Some(n) => {
                    started = true;
                    word.push(n);
                }
                None => return Err(Incomplete),
            },
            // Unquoted expansion to "" yields no argument, like sh.
            '$' => expand_var(&mut chars, &mut word, last_status),
            '~' if !started
                && word.is_empty()
                && matches!(chars.peek(), None | Some('/' | ' ' | '\t' | '\n' | ';')) =>
            {
                started = true;
                word.push_str(&env::var("HOME").unwrap_or_else(|_| "~".into()));
            }
            _ => {
                started = true;
                word.push(c);
            }
        }
    }
    flush(&mut argv, &mut word, &mut started);
    cmds.push(argv);
    cmds.retain(|c| !c.is_empty());
    Ok(cmds)
}

fn flush(argv: &mut Vec<String>, word: &mut String, started: &mut bool) {
    if *started || !word.is_empty() {
        argv.push(std::mem::take(word));
    }
    *started = false;
}

fn expand_var(chars: &mut Peekable<Chars>, word: &mut String, last_status: i32) {
    match chars.peek() {
        Some('?') => {
            chars.next();
            word.push_str(&last_status.to_string());
        }
        Some('{') => {
            chars.next();
            let name: String = chars.by_ref().take_while(|&c| c != '}').collect();
            word.push_str(&env::var(name).unwrap_or_default());
        }
        Some(&c) if c.is_ascii_alphabetic() || c == '_' => {
            let mut name = String::new();
            while let Some(&c) = chars.peek() {
                if !(c.is_ascii_alphanumeric() || c == '_') {
                    break;
                }
                name.push(c);
                chars.next();
            }
            word.push_str(&env::var(name).unwrap_or_default());
        }
        _ => word.push('$'),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Vec<Vec<String>> {
        parse(s, 0).unwrap()
    }

    #[test]
    fn splits_and_quotes() {
        assert_eq!(p("echo  a 'b  c' \"d\"e"), [["echo", "a", "b  c", "de"]]);
        assert_eq!(
            p(r#"echo a\ b "x\"y" '\n'"#),
            [["echo", "a b", "x\"y", "\\n"]]
        );
        assert_eq!(p("echo ''"), [["echo", ""]]);
        assert_eq!(p("   "), Vec::<Vec<String>>::new());
    }

    #[test]
    fn chaining() {
        assert_eq!(p("a; b ;c ';'"), [vec!["a"], vec!["b"], vec!["c", ";"]]);
        assert_eq!(p(";;"), Vec::<Vec<String>>::new());
    }

    #[test]
    fn variables() {
        assert_eq!(
            parse("echo $? '$?' $ $NO_SUCH_VAR_X", 3).unwrap(),
            [["echo", "3", "$?", "$"]]
        );
        assert_eq!(p("echo \"$NO_SUCH_VAR_X\""), [["echo", ""]]);
    }

    #[test]
    fn incomplete() {
        assert_eq!(parse("echo 'abc", 0), Err(Incomplete));
        assert_eq!(parse("echo \"abc", 0), Err(Incomplete));
        assert_eq!(parse("echo abc\\", 0), Err(Incomplete));
        assert_eq!(p("echo 'a\nb'"), [["echo", "a\nb"]]);
    }
}
