//! Line input. On a terminal: raw-mode editor with cursor movement,
//! history (↑/↓) and Tab completion. Otherwise: plain line reads.

use crate::{commands::BUILTINS, sys};
use std::io::{self, BufRead, Write};
use std::{env, fs};

pub enum Input {
    Line(String),
    Eof,
    Interrupted,
}

pub fn read_line(prompt: &str, history: &[String]) -> Input {
    print!("{prompt}");
    let _ = io::stdout().flush();
    if !sys::is_tty(0) {
        return read_plain();
    }
    let Ok(_raw) = sys::RawMode::enable() else {
        return read_plain();
    };
    Editor {
        prompt,
        buf: Vec::new(),
        pos: 0,
        history,
        hist_idx: history.len(),
        draft: Vec::new(),
    }
    .run()
}

fn read_plain() -> Input {
    let mut bytes = Vec::new();
    match io::stdin().lock().read_until(b'\n', &mut bytes) {
        Ok(0) | Err(_) => Input::Eof,
        Ok(_) => {
            let mut s = String::from_utf8_lossy(&bytes).into_owned();
            if s.ends_with('\n') {
                s.pop();
                if s.ends_with('\r') {
                    s.pop();
                }
            }
            Input::Line(s)
        }
    }
}

fn read_byte() -> Option<u8> {
    let mut b = [0u8; 1];
    loop {
        match sys::read_stdin(&mut b) {
            Ok(1) => return Some(b[0]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            _ => return None,
        }
    }
}

struct Editor<'a> {
    prompt: &'a str,
    buf: Vec<char>,
    pos: usize,
    history: &'a [String],
    hist_idx: usize,
    draft: Vec<char>,
}

impl Editor<'_> {
    fn run(mut self) -> Input {
        loop {
            let Some(b) = read_byte() else {
                return Input::Eof;
            };
            match b {
                b'\r' | b'\n' => {
                    print!("\r\n");
                    let _ = io::stdout().flush();
                    return Input::Line(self.buf.iter().collect());
                }
                3 => {
                    print!("^C\r\n");
                    let _ = io::stdout().flush();
                    return Input::Interrupted;
                }
                4 if self.buf.is_empty() => {
                    print!("\r\n");
                    return Input::Eof;
                }
                4 => self.delete(),
                127 | 8 if self.pos > 0 => {
                    self.pos -= 1;
                    self.buf.remove(self.pos);
                }
                9 => self.complete(),
                1 => self.pos = 0,
                5 => self.pos = self.buf.len(),
                11 => self.buf.truncate(self.pos),
                12 => print!("\x1b[H\x1b[2J"),
                21 => {
                    self.buf.drain(..self.pos);
                    self.pos = 0;
                }
                23 => {
                    let mut start = self.pos;
                    while start > 0 && self.buf[start - 1] == ' ' {
                        start -= 1;
                    }
                    while start > 0 && self.buf[start - 1] != ' ' {
                        start -= 1;
                    }
                    self.buf.drain(start..self.pos);
                    self.pos = start;
                }
                27 => self.escape(),
                b if b >= 32 => {
                    if let Some(c) = read_utf8(b) {
                        self.buf.insert(self.pos, c);
                        self.pos += 1;
                    }
                }
                _ => {}
            }
            self.redraw();
        }
    }

    fn redraw(&self) {
        let line: String = self.buf.iter().collect();
        print!("\r{}{}\x1b[K", self.prompt, line);
        let back = self.buf.len() - self.pos;
        if back > 0 {
            print!("\x1b[{back}D");
        }
        let _ = io::stdout().flush();
    }

    fn delete(&mut self) {
        if self.pos < self.buf.len() {
            self.buf.remove(self.pos);
        }
    }

    fn escape(&mut self) {
        match read_byte() {
            Some(b'[') => match read_byte() {
                Some(b'A') => self.history_move(-1),
                Some(b'B') => self.history_move(1),
                Some(b'C') => self.pos = (self.pos + 1).min(self.buf.len()),
                Some(b'D') => self.pos = self.pos.saturating_sub(1),
                Some(b'H') => self.pos = 0,
                Some(b'F') => self.pos = self.buf.len(),
                Some(d) if d.is_ascii_digit() => {
                    // Sequences like ESC [ 3 ~ ; read up to the '~'.
                    let mut code = vec![d];
                    while let Some(b) = read_byte() {
                        if b == b'~' {
                            break;
                        }
                        code.push(b);
                    }
                    match code.as_slice() {
                        b"3" => self.delete(),
                        b"1" | b"7" => self.pos = 0,
                        b"4" | b"8" => self.pos = self.buf.len(),
                        _ => {}
                    }
                }
                _ => {}
            },
            Some(b'O') => match read_byte() {
                Some(b'H') => self.pos = 0,
                Some(b'F') => self.pos = self.buf.len(),
                _ => {}
            },
            _ => {}
        }
    }

    fn history_move(&mut self, dir: isize) {
        let len = self.history.len();
        if dir < 0 && self.hist_idx > 0 {
            if self.hist_idx == len {
                self.draft = self.buf.clone();
            }
            self.hist_idx -= 1;
        } else if dir > 0 && self.hist_idx < len {
            self.hist_idx += 1;
        } else {
            return;
        }
        self.buf = match self.history.get(self.hist_idx) {
            Some(h) => h.chars().collect(),
            None => self.draft.clone(),
        };
        self.pos = self.buf.len();
    }

    fn complete(&mut self) {
        let start = self.buf[..self.pos]
            .iter()
            .rposition(|c| c.is_whitespace() || *c == ';')
            .map_or(0, |i| i + 1);
        let cmd_start = self.buf[..start]
            .iter()
            .rposition(|c| *c == ';')
            .map_or(0, |i| i + 1);
        let word: String = self.buf[start..self.pos].iter().collect();
        let is_cmd = self.buf[cmd_start..start].iter().all(|c| c.is_whitespace());

        let mut cands: Vec<(String, bool)> = if is_cmd && !word.contains('/') {
            BUILTINS
                .iter()
                .filter(|b| b.starts_with(&word))
                .map(|b| (b.to_string(), false))
                .collect()
        } else {
            path_candidates(&word)
        };
        cands.sort();

        match cands.as_slice() {
            [] => print!("\x07"),
            [(c, is_dir)] => {
                let mut add = c[word.len()..].to_string();
                add.push(if *is_dir { '/' } else { ' ' });
                self.insert(&add);
            }
            _ => {
                let lcp = common_prefix(cands.iter().map(|c| c.0.as_str()));
                if lcp.len() > word.len() {
                    self.insert(&lcp[word.len()..]);
                } else {
                    let names: Vec<&str> = cands
                        .iter()
                        .map(|(c, _)| c.rsplit('/').next().unwrap_or(c))
                        .collect();
                    print!("\r\n{}\r\n", names.join("  "));
                }
            }
        }
    }

    fn insert(&mut self, s: &str) {
        for c in s.chars() {
            self.buf.insert(self.pos, c);
            self.pos += 1;
        }
    }
}

/// Completions for a (possibly partial) path. Returns full replacement words.
fn path_candidates(word: &str) -> Vec<(String, bool)> {
    let (dir_part, prefix) = match word.rfind('/') {
        Some(i) => word.split_at(i + 1),
        None => ("", word),
    };
    let dir = match dir_part {
        "" => ".".to_string(),
        d if d.starts_with("~/") => format!("{}{}", env::var("HOME").unwrap_or_default(), &d[1..]),
        d => d.to_string(),
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
                return None;
            }
            let is_dir = fs::metadata(e.path()).is_ok_and(|m| m.is_dir());
            Some((format!("{dir_part}{name}"), is_dir))
        })
        .collect()
}

fn common_prefix<'a>(mut words: impl Iterator<Item = &'a str>) -> String {
    let Some(first) = words.next() else {
        return String::new();
    };
    let mut len = first.len();
    for w in words {
        len = first
            .char_indices()
            .zip(w.chars())
            .take_while(|((_, a), b)| a == b)
            .last()
            .map_or(0, |((i, a), _)| i + a.len_utf8())
            .min(len);
    }
    first[..len].to_string()
}

/// Decode one UTF-8 char whose first byte is `lead`, reading the rest.
fn read_utf8(lead: u8) -> Option<char> {
    let extra = match lead {
        0x00..=0x7f => 0,
        0xc0..=0xdf => 1,
        0xe0..=0xef => 2,
        0xf0..=0xf7 => 3,
        _ => return None,
    };
    let mut bytes = vec![lead];
    for _ in 0..extra {
        bytes.push(read_byte()?);
    }
    std::str::from_utf8(&bytes).ok()?.chars().next()
}

#[cfg(test)]
mod tests {
    use super::common_prefix;

    #[test]
    fn prefix() {
        assert_eq!(common_prefix(["mkdir", "mv"].into_iter()), "m");
        assert_eq!(
            common_prefix(["src/a.rs", "src/ab.rs"].into_iter()),
            "src/a"
        );
        assert_eq!(common_prefix(["héllo", "hé"].into_iter()), "hé");
    }
}
