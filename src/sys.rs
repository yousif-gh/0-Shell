//! Thin safe wrappers over the few libc calls std does not expose.

use std::ffi::CStr;
use std::{io, mem, ptr};

pub fn is_tty(fd: i32) -> bool {
    // SAFETY: isatty only inspects the descriptor.
    unsafe { libc::isatty(fd) == 1 }
}

extern "C" fn on_sigint(_: libc::c_int) {}

/// Keep the shell alive on Ctrl+C. No SA_RESTART, so a blocking read
/// (e.g. `cat` waiting on the terminal) returns EINTR and can stop.
pub fn install_sigint_handler() {
    // SAFETY: the handler does nothing, so it is async-signal-safe.
    unsafe {
        let mut sa: libc::sigaction = mem::zeroed();
        sa.sa_sigaction = on_sigint as *const () as libc::sighandler_t;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGINT, &sa, ptr::null_mut());
    }
}

/// Unbuffered read from fd 0. Surfaces EINTR as `ErrorKind::Interrupted`.
pub fn read_stdin(buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY: buf is a valid writable region of buf.len() bytes.
    let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}

/// Puts the terminal in raw mode; restores the previous mode on drop.
pub struct RawMode(libc::termios);

impl RawMode {
    pub fn enable() -> io::Result<Self> {
        // SAFETY: termios is plain data; tcgetattr fills it.
        unsafe {
            let mut t: libc::termios = mem::zeroed();
            if libc::tcgetattr(0, &mut t) != 0 {
                return Err(io::Error::last_os_error());
            }
            let orig = t;
            t.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG | libc::IEXTEN);
            t.c_iflag &= !(libc::IXON | libc::ICRNL);
            t.c_cc[libc::VMIN] = 1;
            t.c_cc[libc::VTIME] = 0;
            if libc::tcsetattr(0, libc::TCSADRAIN, &t) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(RawMode(orig))
        }
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        // SAFETY: restoring the attributes read in enable().
        unsafe {
            libc::tcsetattr(0, libc::TCSADRAIN, &self.0);
        }
    }
}

pub fn term_width() -> usize {
    // SAFETY: winsize is plain data; ioctl fills it or fails.
    unsafe {
        let mut ws: libc::winsize = mem::zeroed();
        if libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_col > 0 {
            return ws.ws_col as usize;
        }
    }
    80
}

pub fn user_name(uid: u32) -> Option<String> {
    // SAFETY: buffers outlive the call; pw_name points into `buf`.
    unsafe {
        let mut pw: libc::passwd = mem::zeroed();
        let mut buf = vec![0 as libc::c_char; 16 * 1024];
        let mut res = ptr::null_mut();
        if libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut res) != 0
            || res.is_null()
        {
            return None;
        }
        Some(CStr::from_ptr(pw.pw_name).to_string_lossy().into_owned())
    }
}

pub fn group_name(gid: u32) -> Option<String> {
    // SAFETY: as in user_name.
    unsafe {
        let mut gr: libc::group = mem::zeroed();
        let mut buf = vec![0 as libc::c_char; 16 * 1024];
        let mut res = ptr::null_mut();
        if libc::getgrgid_r(gid, &mut gr, buf.as_mut_ptr(), buf.len(), &mut res) != 0
            || res.is_null()
        {
            return None;
        }
        Some(CStr::from_ptr(gr.gr_name).to_string_lossy().into_owned())
    }
}

/// Broken-down local time for a unix timestamp.
pub fn local_time(secs: i64) -> libc::tm {
    // SAFETY: tm is plain data; localtime_r fills it.
    unsafe {
        let mut tm: libc::tm = mem::zeroed();
        libc::localtime_r(&(secs as libc::time_t), &mut tm);
        tm
    }
}
