//! End-to-end: pipe a script into the binary, inspect stdout/stderr/exit code.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn sandbox(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("0shell-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Returns (stdout without prompts, stderr, exit code).
fn run(dir: &Path, script: &str) -> (String, String, i32) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_0-shell"))
        .current_dir(dir)
        .env("HOME", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout)
            .replace("$ ", "")
            .replace("> ", ""),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

#[test]
fn echo_quotes_and_not_found() {
    let d = sandbox("echo");
    let (out, err, code) = run(
        &d,
        "echo \"Hello There\"\necho 'a  b' c\\ d \"x\"'y'\nsomething\n",
    );
    assert_eq!(out, "Hello There\na  b c d xy\n");
    assert_eq!(err, "Command 'something' not found\n");
    assert_eq!(code, 127);
}

#[test]
fn cd_pwd_and_vars() {
    let d = sandbox("cd");
    let real = fs::canonicalize(&d).unwrap();
    let (out, err, _) = run(
        &d,
        "mkdir sub\ncd sub\npwd\ncd\npwd\ncd /nope\necho $?; echo '$HOME' \"$NOPE_X\"x\n",
    );
    assert_eq!(out, format!("{0}/sub\n{0}\n1\n$HOME x\n", real.display()));
    assert_eq!(err, "cd: /nope: No such file or directory\n");
}

#[test]
fn file_operations() {
    let d = sandbox("files");
    fs::write(d.join("a.txt"), "data\n").unwrap();
    let script = "cp a.txt b.txt\nmkdir d\nmv b.txt d\ncat d/b.txt\nrm d\nrm -r d\nls\n";
    let (out, err, _) = run(&d, script);
    assert_eq!(out, "data\na.txt\n");
    assert_eq!(err, "rm: cannot remove 'd': Is a directory\n");
    assert!(!d.join("d").exists());
}

#[test]
fn cp_same_file_keeps_data() {
    let d = sandbox("same");
    fs::write(d.join("f"), "keep").unwrap();
    let (_, err, _) = run(&d, "cp f f\ncp f ./f\n");
    assert_eq!(fs::read_to_string(d.join("f")).unwrap(), "keep");
    assert_eq!(err.lines().count(), 2);
}

#[test]
fn cp_and_mv_directories() {
    let d = sandbox("dirs");
    fs::create_dir_all(d.join("src/inner")).unwrap();
    fs::write(d.join("src/inner/f"), "x").unwrap();
    let (_, err, _) = run(
        &d,
        "cp src dst\ncp -r src dst\nmv src src/inner\nmkdir other\nmv dst other\n",
    );
    assert!(err.contains("omitting directory 'src'"));
    assert!(err.contains("subdirectory of itself"));
    assert_eq!(
        fs::read_to_string(d.join("other/dst/inner/f")).unwrap(),
        "x"
    );
    assert!(d.join("src/inner/f").exists());
}

#[test]
fn ls_flags() {
    let d = sandbox("ls");
    fs::write(d.join("f"), "1234").unwrap();
    fs::write(d.join("x"), "").unwrap();
    fs::set_permissions(d.join("x"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir(d.join("sub")).unwrap();
    fs::write(d.join(".hidden"), "").unwrap();

    let (out, _, _) = run(&d, "ls\nls -aF\n");
    assert_eq!(out, "f\nsub\nx\n./\n../\n.hidden\nf\nsub/\nx*\n");

    let (out, _, _) = run(&d, "ls -l f\n");
    assert!(out.starts_with("-rw"), "{out}");
    assert!(out.ends_with(" 4 ") || out.contains(" 4 "), "{out}");
    assert!(out.ends_with(" f\n"), "{out}");

    let (out, _, _) = run(&d, "ls -lF\n");
    assert!(out.starts_with("total "), "{out}");
    assert!(out.contains(" sub/\n") && out.contains(" x*\n"), "{out}");

    let (_, err, code) = run(&d, "ls nope\n");
    assert_eq!(err, "ls: cannot access 'nope': No such file or directory\n");
    assert_eq!(code, 2);
}

#[test]
fn continuation_and_chaining() {
    let d = sandbox("cont");
    let (out, _, _) = run(&d, "echo \"a\nb\"; echo c\n");
    assert_eq!(out, "a\nb\nc\n");
}

#[test]
fn exit_codes() {
    let d = sandbox("exit");
    assert_eq!(run(&d, "exit 3\necho unreachable\n").2, 3);
    assert_eq!(run(&d, "exit 1 2\nexit\n").2, 1);
    assert_eq!(run(&d, "").2, 0);
}

#[test]
fn survives_bad_input() {
    let d = sandbox("bad");
    let script = "ls -z\ncd a b\ncat nope\nrm\nmv\ncp x\nmkdir\n\n   \n;;;\necho $\necho ${\nrm -r .\nrm /\ncat .\necho 'open\n";
    let (_, err, code) = run(&d, script);
    assert!(!err.contains("panicked"), "{err}");
    assert_eq!(code, 2); // unterminated quote at EOF
}
