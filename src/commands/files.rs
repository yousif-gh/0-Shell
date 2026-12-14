//! cat, cp, mv, rm, mkdir.

use super::{err, os_msg, parse_flags};
use crate::sys;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};

pub fn cat(args: &[String]) -> i32 {
    let Ok((_, paths)) = parse_flags("cat", args, "") else {
        return 1;
    };
    if paths.is_empty() {
        return cat_stdin();
    }
    let mut status = 0;
    for p in paths {
        let result = if p == "-" {
            Ok(cat_stdin() as u64)
        } else {
            File::open(p).and_then(|mut f| io::copy(&mut f, &mut io::stdout().lock()))
        };
        if let Err(e) = result {
            err(format!("cat: {p}: {}", os_msg(&e)));
            status = 1;
        }
    }
    status
}

fn cat_stdin() -> i32 {
    let mut out = io::stdout().lock();
    if !sys::is_tty(0) {
        return match io::copy(&mut io::stdin().lock(), &mut out) {
            Ok(_) => 0,
            Err(_) => 1,
        };
    }
    // Terminal: raw reads so Ctrl+C (EINTR) stops us; Ctrl+D ends input.
    let mut buf = [0u8; 4096];
    loop {
        match sys::read_stdin(&mut buf) {
            Ok(0) => return 0,
            Ok(n) => {
                let _ = out.write_all(&buf[..n]);
                let _ = out.flush();
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                let _ = writeln!(out);
                return 130;
            }
            Err(_) => return 1,
        }
    }
}

pub fn mkdir(args: &[String]) -> i32 {
    let Ok((flags, dirs)) = parse_flags("mkdir", args, "p") else {
        return 1;
    };
    if dirs.is_empty() {
        err("mkdir: missing operand");
        return 1;
    }
    let mut status = 0;
    for d in dirs {
        let r = if flags.contains('p') {
            fs::create_dir_all(d)
        } else {
            fs::create_dir(d)
        };
        if let Err(e) = r {
            err(format!(
                "mkdir: cannot create directory '{d}': {}",
                os_msg(&e)
            ));
            status = 1;
        }
    }
    status
}

pub fn rm(args: &[String]) -> i32 {
    let Ok((flags, paths)) = parse_flags("rm", args, "rRf") else {
        return 1;
    };
    let recursive = flags.contains(['r', 'R']);
    let force = flags.contains('f');
    if paths.is_empty() && !force {
        err("rm: missing operand");
        return 1;
    }
    let mut status = 0;
    for p in paths {
        let last = p.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        if p.trim_end_matches('/').is_empty() {
            err("rm: it is dangerous to operate recursively on '/'");
            status = 1;
            continue;
        }
        if last == "." || last == ".." {
            err(format!(
                "rm: refusing to remove '.' or '..' directory: skipping '{p}'"
            ));
            status = 1;
            continue;
        }
        let meta = match fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(e) if force && e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                err(format!("rm: cannot remove '{p}': {}", os_msg(&e)));
                status = 1;
                continue;
            }
        };
        let r = if meta.is_dir() {
            if !recursive {
                err(format!("rm: cannot remove '{p}': Is a directory"));
                status = 1;
                continue;
            }
            fs::remove_dir_all(p) // does not follow symlinks
        } else {
            fs::remove_file(p)
        };
        if let Err(e) = r {
            err(format!("rm: cannot remove '{p}': {}", os_msg(&e)));
            status = 1;
        }
    }
    status
}

/// Split operands into sources and destination; errors match coreutils.
fn src_dest<'a>(cmd: &str, ops: &[&'a String]) -> Option<(Vec<&'a String>, &'a String)> {
    match ops {
        [] => {
            err(format!("{cmd}: missing file operand"));
            None
        }
        [one] => {
            err(format!(
                "{cmd}: missing destination file operand after '{one}'"
            ));
            None
        }
        [srcs @ .., dest] => {
            if srcs.len() > 1 && !Path::new(dest).is_dir() {
                err(format!("{cmd}: target '{dest}' is not a directory"));
                return None;
            }
            Some((srcs.to_vec(), dest))
        }
    }
}

/// `dest/<name of src>` if dest is a directory, else dest.
fn target_for(src: &Path, dest: &Path) -> PathBuf {
    if !dest.is_dir() {
        return dest.to_path_buf();
    }
    let name = src
        .file_name()
        .map(|n| n.to_owned())
        .or_else(|| {
            fs::canonicalize(src)
                .ok()?
                .file_name()
                .map(|n| n.to_owned())
        })
        .unwrap_or_default();
    dest.join(name)
}

/// True if `target` lies inside (or is) directory `src`.
fn is_inside(src: &Path, target: &Path) -> bool {
    let Ok(src) = fs::canonicalize(src) else {
        return false;
    };
    let parent = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let Ok(parent) = fs::canonicalize(parent) else {
        return false;
    };
    parent
        .join(target.file_name().unwrap_or_default())
        .starts_with(src)
}

fn same_file(a: &fs::Metadata, b: &Path) -> bool {
    fs::metadata(b).is_ok_and(|m| m.dev() == a.dev() && m.ino() == a.ino())
}

pub fn cp(args: &[String]) -> i32 {
    let Ok((flags, ops)) = parse_flags("cp", args, "rR") else {
        return 1;
    };
    let Some((srcs, dest)) = src_dest("cp", &ops) else {
        return 1;
    };
    let recursive = flags.contains(['r', 'R']);
    let mut status = 0;
    for src in srcs {
        let target = target_for(Path::new(src), Path::new(dest));
        let fail = |msg: String| {
            err(msg);
            1
        };
        status |= match fs::metadata(src) {
            Err(e) => fail(format!("cp: cannot stat '{src}': {}", os_msg(&e))),
            Ok(m) if m.is_dir() && !recursive => {
                fail(format!("cp: -r not specified; omitting directory '{src}'"))
            }
            Ok(m) if m.is_dir() && is_inside(Path::new(src), &target) => fail(format!(
                "cp: cannot copy a directory, '{src}', into itself, '{}'",
                target.display()
            )),
            Ok(m) if same_file(&m, &target) => fail(format!(
                "cp: '{src}' and '{}' are the same file",
                target.display()
            )),
            Ok(m) => {
                let r = if m.is_dir() {
                    copy_dir(Path::new(src), &target)
                } else if target.is_dir() {
                    Err(io::Error::other(format!(
                        "cannot overwrite directory '{}' with non-directory",
                        target.display()
                    )))
                } else {
                    fs::copy(src, &target).map(|_| ())
                };
                match r {
                    Ok(()) => 0,
                    Err(e) => fail(format!(
                        "cp: '{src}' -> '{}': {}",
                        target.display(),
                        os_msg(&e)
                    )),
                }
            }
        };
    }
    status
}

/// Recursive copy; symlinks are recreated, not followed.
fn copy_dir(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::create_dir(dst) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let to = dst.join(entry.file_name());
        let ft = entry.file_type()?;
        if ft.is_dir() {
            copy_dir(&entry.path(), &to)?;
        } else if ft.is_symlink() {
            symlink(fs::read_link(entry.path())?, &to)?;
        } else {
            fs::copy(entry.path(), &to)?;
        }
    }
    fs::set_permissions(dst, fs::metadata(src)?.permissions())
}

pub fn mv(args: &[String]) -> i32 {
    let Ok((_, ops)) = parse_flags("mv", args, "") else {
        return 1;
    };
    let Some((srcs, dest)) = src_dest("mv", &ops) else {
        return 1;
    };
    let mut status = 0;
    for src in srcs {
        let src_path = Path::new(src);
        let target = target_for(src_path, Path::new(dest));
        let meta = match fs::symlink_metadata(src) {
            Ok(m) => m,
            Err(e) => {
                err(format!("mv: cannot stat '{src}': {}", os_msg(&e)));
                status = 1;
                continue;
            }
        };
        if meta.is_dir() && is_inside(src_path, &target) {
            err(format!(
                "mv: cannot move '{src}' to a subdirectory of itself, '{}'",
                target.display()
            ));
            status = 1;
            continue;
        }
        if same_file(&meta, &target) {
            err(format!(
                "mv: '{src}' and '{}' are the same file",
                target.display()
            ));
            status = 1;
            continue;
        }
        let r = match fs::rename(src_path, &target) {
            // Different filesystem: copy then delete.
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                move_across(src_path, &meta, &target)
            }
            r => r,
        };
        if let Err(e) = r {
            err(format!(
                "mv: cannot move '{src}' to '{}': {}",
                target.display(),
                os_msg(&e)
            ));
            status = 1;
        }
    }
    status
}

fn move_across(src: &Path, meta: &fs::Metadata, target: &Path) -> io::Result<()> {
    if meta.is_dir() {
        copy_dir(src, target)?;
        fs::remove_dir_all(src)
    } else if meta.file_type().is_symlink() {
        symlink(fs::read_link(src)?, target)?;
        fs::remove_file(src)
    } else {
        fs::copy(src, target)?;
        fs::remove_file(src)
    }
}
