//! ls with -l, -a, -F. Output modeled on GNU coreutils.

use super::{err, os_msg, parse_flags};
use crate::sys;
use std::collections::HashMap;
use std::fs::{self, Metadata};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

struct Opts {
    long: bool,
    all: bool,
    classify: bool,
    tty: bool,
}

struct Entry {
    name: String,
    path: PathBuf,
    meta: Metadata,
}

pub fn ls(args: &[String]) -> i32 {
    let Ok((flags, paths)) = parse_flags("ls", args, "laF") else {
        return 2;
    };
    let o = Opts {
        long: flags.contains('l'),
        all: flags.contains('a'),
        classify: flags.contains('F'),
        tty: sys::is_tty(1),
    };
    let dot = String::from(".");
    let paths = if paths.is_empty() { vec![&dot] } else { paths };

    let mut status = 0;
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for p in &paths {
        // Without -l, a symlink to a directory is listed as that directory.
        let meta = if o.long {
            fs::symlink_metadata(p)
        } else {
            fs::metadata(p).or_else(|_| fs::symlink_metadata(p))
        };
        match meta {
            Err(e) => {
                err(format!("ls: cannot access '{p}': {}", os_msg(&e)));
                status = 2;
            }
            Ok(meta) if meta.is_dir() => dirs.push((*p).clone()),
            Ok(meta) => files.push(Entry {
                name: (*p).clone(),
                path: PathBuf::from(p),
                meta,
            }),
        }
    }
    // Byte order, like uutils ls and GNU ls under LC_ALL=C.
    files.sort_by(|a, b| a.name.cmp(&b.name));
    dirs.sort();

    let mut out = String::new();
    if !files.is_empty() {
        render(&mut out, &files, &o, false);
    }
    let headers = paths.len() > 1;
    for (i, dir) in dirs.iter().enumerate() {
        if i > 0 || !files.is_empty() {
            out.push('\n');
        }
        if headers {
            out.push_str(&format!("{dir}:\n"));
        }
        match read_entries(Path::new(dir), &o) {
            Ok(entries) => render(&mut out, &entries, &o, true),
            Err(e) => {
                print!("{out}");
                out.clear();
                err(format!("ls: cannot open directory '{dir}': {}", os_msg(&e)));
                status = 2;
            }
        }
    }
    print!("{out}");
    status
}

fn read_entries(dir: &Path, o: &Opts) -> std::io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    if o.all {
        for n in [".", ".."] {
            let path = dir.join(n);
            if let Ok(meta) = fs::symlink_metadata(&path) {
                entries.push(Entry {
                    name: n.into(),
                    path,
                    meta,
                });
            }
        }
    }
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if !o.all && name.starts_with('.') {
            continue;
        }
        let path = e.path();
        match fs::symlink_metadata(&path) {
            Ok(meta) => entries.push(Entry { name, path, meta }),
            Err(e) => err(format!(
                "ls: cannot access '{}': {}",
                path.display(),
                os_msg(&e)
            )),
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn render(out: &mut String, entries: &[Entry], o: &Opts, is_dir_listing: bool) {
    if o.long {
        render_long(out, entries, o, is_dir_listing);
        return;
    }
    let cells: Vec<(String, usize)> = entries
        .iter()
        .map(|e| {
            let (text, width) = display_name(e, o);
            match indicator(&e.meta, o) {
                Some(c) => (format!("{text}{c}"), width + 1),
                None => (text, width),
            }
        })
        .collect();
    if o.tty {
        columns(out, &cells, sys::term_width());
    } else {
        for (text, _) in cells {
            out.push_str(&text);
            out.push('\n');
        }
    }
}

/// Vertical column layout (fill down, then across) that fits `width`.
fn columns(out: &mut String, cells: &[(String, usize)], width: usize) {
    let n = cells.len();
    if n == 0 {
        return;
    }
    let mut layout = (n, vec![0]);
    for cols in (1..=n).rev() {
        let rows = n.div_ceil(cols);
        let used = n.div_ceil(rows);
        let widths: Vec<usize> = (0..used)
            .map(|c| {
                cells[c * rows..n.min((c + 1) * rows)]
                    .iter()
                    .map(|x| x.1)
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        if widths.iter().sum::<usize>() + 2 * (used - 1) <= width || cols == 1 {
            layout = (rows, widths);
            break;
        }
    }
    let (rows, widths) = layout;
    for r in 0..rows {
        for (c, w) in widths.iter().enumerate() {
            let Some((text, tw)) = cells.get(c * rows + r) else {
                break;
            };
            out.push_str(text);
            if cells.get((c + 1) * rows + r).is_some() {
                out.push_str(&" ".repeat(w - tw + 2));
            }
        }
        out.push('\n');
    }
}

fn render_long(out: &mut String, entries: &[Entry], o: &Opts, is_dir_listing: bool) {
    let mut users = HashMap::new();
    let mut groups = HashMap::new();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);

    struct Row {
        mode: String,
        links: String,
        user: String,
        group: String,
        size: Size,
        date: String,
        name: String,
    }
    enum Size {
        Bytes(String),
        Dev(String, String),
    }

    let rows: Vec<Row> = entries
        .iter()
        .map(|e| {
            let m = &e.meta;
            let ft = m.file_type();
            let size = if ft.is_char_device() || ft.is_block_device() {
                let (major, minor) = dev_numbers(m.rdev());
                Size::Dev(major.to_string(), minor.to_string())
            } else {
                Size::Bytes(m.size().to_string())
            };
            let (mut name, _) = display_name(e, o);
            if ft.is_symlink() {
                if let Ok(target) = fs::read_link(&e.path) {
                    name.push_str(&format!(" -> {}", target.display()));
                    if let (true, Ok(tm)) = (o.classify, fs::metadata(&e.path)) {
                        name.extend(indicator(&tm, o));
                    }
                }
            } else {
                name.extend(indicator(m, o));
            }
            Row {
                mode: mode_string(m),
                links: m.nlink().to_string(),
                user: users
                    .entry(m.uid())
                    .or_insert_with(|| sys::user_name(m.uid()).unwrap_or(m.uid().to_string()))
                    .clone(),
                group: groups
                    .entry(m.gid())
                    .or_insert_with(|| sys::group_name(m.gid()).unwrap_or(m.gid().to_string()))
                    .clone(),
                size,
                date: format_time(m.mtime(), now),
                name,
            }
        })
        .collect();

    let w = |f: &dyn Fn(&Row) -> usize| rows.iter().map(f).max().unwrap_or(0);
    let links_w = w(&|r| r.links.len());
    let user_w = w(&|r| r.user.len());
    let group_w = w(&|r| r.group.len());
    let major_w = w(&|r| {
        if let Size::Dev(a, _) = &r.size {
            a.len()
        } else {
            0
        }
    });
    let minor_w = w(&|r| {
        if let Size::Dev(_, b) = &r.size {
            b.len()
        } else {
            0
        }
    });
    let dev_w = if major_w > 0 {
        major_w + 2 + minor_w
    } else {
        0
    };
    let size_w = w(&|r| {
        if let Size::Bytes(s) = &r.size {
            s.len()
        } else {
            0
        }
    })
    .max(dev_w);

    if is_dir_listing {
        let blocks: u64 = entries.iter().map(|e| e.meta.blocks()).sum();
        out.push_str(&format!("total {}\n", blocks / 2));
    }
    for r in rows {
        let size = match r.size {
            Size::Bytes(s) => format!("{s:>size_w$}"),
            Size::Dev(a, b) => format!(
                "{:>w$}",
                format!("{a:>major_w$}, {b:>minor_w$}"),
                w = size_w
            ),
        };
        out.push_str(&format!(
            "{} {:>links_w$} {:<user_w$} {:<group_w$} {size} {} {}\n",
            r.mode, r.links, r.user, r.group, r.date, r.name
        ));
    }
}

/// Linux (glibc) encoding of st_rdev.
fn dev_numbers(dev: u64) -> (u64, u64) {
    let major = ((dev >> 8) & 0xfff) | ((dev >> 32) & !0xfff);
    let minor = (dev & 0xff) | ((dev >> 12) & !0xff);
    (major, minor)
}

fn mode_string(m: &Metadata) -> String {
    let ft = m.file_type();
    let kind = if ft.is_dir() {
        'd'
    } else if ft.is_symlink() {
        'l'
    } else if ft.is_char_device() {
        'c'
    } else if ft.is_block_device() {
        'b'
    } else if ft.is_fifo() {
        'p'
    } else if ft.is_socket() {
        's'
    } else {
        '-'
    };
    let mode = m.mode();
    let mut s: Vec<char> = std::iter::once(kind)
        .chain("rwxrwxrwx".chars().enumerate().map(
            |(i, c)| {
                if mode & (0o400 >> i) != 0 { c } else { '-' }
            },
        ))
        .collect();
    for (bit, idx, set) in [(0o4000, 3, 's'), (0o2000, 6, 's'), (0o1000, 9, 't')] {
        if mode & bit != 0 {
            s[idx] = if s[idx] == 'x' {
                set
            } else {
                set.to_ascii_uppercase()
            };
        }
    }
    s.into_iter().collect()
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// "Mon dd HH:MM" if within the last six months, else "Mon dd  YYYY".
fn format_time(secs: i64, now: i64) -> String {
    const SIX_MONTHS: i64 = 31_556_952 / 2;
    let tm = sys::local_time(secs);
    let month = MONTHS[tm.tm_mon.clamp(0, 11) as usize];
    if secs > now - SIX_MONTHS && secs <= now {
        format!(
            "{month} {:>2} {:02}:{:02}",
            tm.tm_mday, tm.tm_hour, tm.tm_min
        )
    } else {
        format!("{month} {:>2}  {}", tm.tm_mday, tm.tm_year + 1900)
    }
}

/// -F suffix. In long mode symlinks get none (their target gets one).
fn indicator(m: &Metadata, o: &Opts) -> Option<char> {
    if !o.classify {
        return None;
    }
    let ft = m.file_type();
    if ft.is_dir() {
        Some('/')
    } else if ft.is_symlink() {
        (!o.long).then_some('@')
    } else if ft.is_fifo() {
        Some('|')
    } else if ft.is_socket() {
        Some('=')
    } else if m.mode() & 0o111 != 0 {
        Some('*')
    } else {
        None
    }
}

/// Name, quoted and colored for a terminal. Returns (text, visible width).
fn display_name(e: &Entry, o: &Opts) -> (String, usize) {
    if !o.tty {
        return (e.name.clone(), e.name.chars().count());
    }
    let name = quote(&e.name);
    let width = name.chars().count();
    let ft = e.meta.file_type();
    let color = if ft.is_dir() {
        "01;34"
    } else if ft.is_symlink() {
        "01;36"
    } else if ft.is_fifo() {
        "40;33"
    } else if ft.is_socket() {
        "01;35"
    } else if ft.is_char_device() || ft.is_block_device() {
        "40;33;01"
    } else if e.meta.mode() & 0o111 != 0 {
        "01;32"
    } else {
        return (name, width);
    };
    (format!("\x1b[{color}m{name}\x1b[0m"), width)
}

/// Shell-quote names with special characters, as GNU ls does on a terminal.
fn quote(name: &str) -> String {
    let special = name
        .chars()
        .any(|c| c.is_whitespace() || "!$&'()*;<>?[\\]`{|}\"".contains(c))
        || name.starts_with(['~', '#']);
    match (special, name.contains('\'')) {
        (false, _) => name.to_string(),
        (true, false) => format!("'{name}'"),
        (true, true) => format!("\"{name}\""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices() {
        assert_eq!(dev_numbers(libc::makedev(10, 58)), (10, 58));
        assert_eq!(dev_numbers(libc::makedev(259, 70000)), (259, 70000));
    }

    #[test]
    fn quoting() {
        assert_eq!(quote("plain.txt"), "plain.txt");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), "\"it's\"");
    }
}
