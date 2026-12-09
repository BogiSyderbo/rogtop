//! Minimal Linux/POSIX FFI (links directly against glibc already linked by std).

#![allow(non_camel_case_types)]

use std::io::{self, Write};
use std::os::fd::RawFd;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

const TCSANOW: i32 = 0;
const TIOCGWINSZ: u64 = 0x5413;
pub const POLLIN: i16 = 0x0001;
const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
const SIGTERM: i32 = 15;
const SIGWINCH: i32 = 28;
const F_GETFL: i32 = 3;
const F_SETFL: i32 = 4;
const O_NONBLOCK: i32 = 0x800;
const VTIME: usize = 5;
const VMIN: usize = 6;

#[repr(C)]
#[derive(Clone, Copy)]
struct Termios {
    c_iflag: u32,
    c_oflag: u32,
    c_cflag: u32,
    c_lflag: u32,
    c_line: u8,
    c_cc: [u8; 32],
    c_ispeed: u32,
    c_ospeed: u32,
}

#[repr(C)]
#[derive(Default)]
struct Winsize {
    ws_row: u16,
    ws_col: u16,
    ws_xpixel: u16,
    ws_ypixel: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PollFd {
    pub fd: i32,
    pub events: i16,
    pub revents: i16,
}

#[repr(C)]
struct SigAction {
    sa_handler: extern "C" fn(i32),
    sa_mask: [u64; 16],
    sa_flags: i32,
    sa_restorer: usize,
}

#[repr(C)]
#[derive(Default)]
struct Tm {
    tm_sec: i32,
    tm_min: i32,
    tm_hour: i32,
    tm_mday: i32,
    tm_mon: i32,
    tm_year: i32,
    tm_wday: i32,
    tm_yday: i32,
    tm_isdst: i32,
    tm_gmtoff: i64,
    tm_zone: *const i8,
}

unsafe extern "C" {
    fn isatty(fd: i32) -> i32;
    fn tcgetattr(fd: i32, termios_p: *mut Termios) -> i32;
    fn tcsetattr(fd: i32, optional_actions: i32, termios_p: *const Termios) -> i32;
    fn cfmakeraw(termios_p: *mut Termios);
    fn ioctl(fd: i32, request: u64, ...) -> i32;
    fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
    fn sigaction(signum: i32, act: *const SigAction, oldact: *mut SigAction) -> i32;
    fn pipe(pipefd: *mut i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn read(fd: i32, buf: *mut core::ffi::c_void, count: usize) -> isize;
    fn write(fd: i32, buf: *const core::ffi::c_void, count: usize) -> isize;
    fn close(fd: i32) -> i32;
    fn pread(fd: i32, buf: *mut core::ffi::c_void, count: usize, offset: i64) -> isize;
    fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
    fn __errno_location() -> *mut i32;
}

static STOP_FLAG: AtomicBool = AtomicBool::new(false);
static WINCH_FLAG: AtomicBool = AtomicBool::new(false);
/// Write end of the TUI's wake pipe, or -1. Signal handlers poke it so a blocked
/// `poll()` (e.g. infinite timeout while paused) can never miss a signal.
static SIGNAL_WAKE_FD: AtomicI32 = AtomicI32::new(-1);

/// Async-signal-safe: an atomic load plus write(2); errno is preserved for the
/// interrupted code.
fn signal_wake() {
    let fd = SIGNAL_WAKE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        unsafe {
            let errno = __errno_location();
            let saved = *errno;
            let b = 1u8;
            write(fd, (&b as *const u8).cast(), 1);
            *errno = saved;
        }
    }
}

extern "C" fn on_stop(_sig: i32) {
    STOP_FLAG.store(true, Ordering::Relaxed);
    signal_wake();
}

extern "C" fn on_winch(_sig: i32) {
    WINCH_FLAG.store(true, Ordering::Relaxed);
    signal_wake();
}

fn set_handler(sig: i32, handler: extern "C" fn(i32)) {
    let act = SigAction {
        sa_handler: handler,
        sa_mask: [0; 16],
        sa_flags: 0, // no SA_RESTART: poll() wakes immediately on signal
        sa_restorer: 0,
    };
    unsafe {
        sigaction(sig, &act, std::ptr::null_mut());
    }
}

pub fn install_stop_handlers() {
    STOP_FLAG.store(false, Ordering::Relaxed);
    set_handler(SIGTERM, on_stop);
    set_handler(SIGINT, on_stop);
    set_handler(SIGHUP, on_stop);
}

pub fn stop_requested() -> bool {
    STOP_FLAG.load(Ordering::Relaxed)
}

pub fn install_winch_handler() {
    WINCH_FLAG.store(false, Ordering::Relaxed);
    set_handler(SIGWINCH, on_winch);
}

pub fn take_resized() -> bool {
    WINCH_FLAG.swap(false, Ordering::Relaxed)
}

pub fn is_tty(fd: RawFd) -> bool {
    unsafe { isatty(fd) == 1 }
}

pub fn term_size() -> (u16, u16) {
    let mut ws = Winsize::default();
    for fd in [1, 0] {
        if unsafe { ioctl(fd, TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 0 && ws.ws_row > 0 {
            return (ws.ws_col, ws.ws_row);
        }
    }
    (80, 24)
}

pub fn poll_fds(fds: &mut [PollFd], timeout_ms: i32) -> i32 {
    unsafe { poll(fds.as_mut_ptr(), fds.len() as u64, timeout_ms) }
}

/// Sleep up to `timeout_ms` with zero periodic wakeups; returns early on signal.
pub fn sleep_interruptible(timeout_ms: i32) {
    if timeout_ms <= 0 {
        return;
    }
    unsafe {
        poll(std::ptr::null_mut(), 0, timeout_ms);
    }
}

pub fn read_fd(fd: RawFd, buf: &mut [u8]) -> usize {
    let n = unsafe { read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    if n > 0 { n as usize } else { 0 }
}

pub fn pread_zero(fd: RawFd, buf: &mut [u8]) -> Option<usize> {
    let n = unsafe { pread(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
    (n >= 0).then_some(n as usize)
}

/// Non-blocking self-pipe used by one-shot worker threads to wake `poll()`.
pub struct WakePipe {
    r: RawFd,
    w: RawFd,
}

impl WakePipe {
    pub fn new() -> Option<Self> {
        let mut fds = [0i32; 2];
        if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
            return None;
        }
        for fd in fds {
            let fl = unsafe { fcntl(fd, F_GETFL) };
            if fl >= 0 {
                unsafe { fcntl(fd, F_SETFL, fl | O_NONBLOCK) };
            }
        }
        Some(WakePipe {
            r: fds[0],
            w: fds[1],
        })
    }
    pub fn read_fd(&self) -> RawFd {
        self.r
    }
    pub fn writer(&self) -> WakeWriter {
        WakeWriter(self.w)
    }
    /// Make SIGTERM/SIGINT/SIGHUP/SIGWINCH wake `poll()` through this pipe.
    pub fn wake_on_signals(&self) {
        SIGNAL_WAKE_FD.store(self.w, Ordering::Relaxed);
    }
    pub fn drain(&self) {
        let mut buf = [0u8; 32];
        while unsafe { read(self.r, buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
    }
}

impl Drop for WakePipe {
    fn drop(&mut self) {
        // stop signal handlers from writing to an fd number that may get reused
        let _ = SIGNAL_WAKE_FD.compare_exchange(self.w, -1, Ordering::Relaxed, Ordering::Relaxed);
        unsafe {
            close(self.r);
            close(self.w);
        }
    }
}

#[derive(Clone, Copy)]
pub struct WakeWriter(RawFd);

impl WakeWriter {
    pub fn wake(self) {
        let b = [1u8];
        unsafe {
            write(self.0, b.as_ptr().cast(), 1);
        }
    }
}

/// Terminal settings from before raw mode (set once raw mode was actually applied).
static SAVED_TERMIOS: OnceLock<Termios> = OnceLock::new();
/// True while the terminal is in raw mode / on the alternate screen.
static TERM_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Leave the alternate screen, show the cursor and restore the saved terminal settings.
/// Idempotent, and safe to call from a panic hook on any thread: it writes straight to
/// fd 1 instead of taking the stdout lock, which the panicking code may hold.
pub fn restore_terminal() {
    if !TERM_ACTIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    const SEQ: &[u8] = b"\x1b[0m\x1b[?25h\x1b[?1049l";
    unsafe {
        write(1, SEQ.as_ptr().cast(), SEQ.len());
    }
    if let Some(orig) = SAVED_TERMIOS.get() {
        unsafe {
            tcsetattr(0, TCSANOW, orig);
        }
    }
}

/// The release profile has `panic = "abort"`, so unwinding never runs `RawTerm`'s Drop.
/// The panic hook still runs before the abort: restore the terminal there, then let the
/// default hook print the message (now visible on the normal screen).
pub fn install_panic_restore() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev(info);
    }));
}

/// RAII raw-mode + alternate-screen guard.
pub struct RawTerm {
    _private: (),
}

impl RawTerm {
    pub fn enter() -> io::Result<Self> {
        let mut orig = Termios {
            c_iflag: 0,
            c_oflag: 0,
            c_cflag: 0,
            c_lflag: 0,
            c_line: 0,
            c_cc: [0; 32],
            c_ispeed: 0,
            c_ospeed: 0,
        };
        if unsafe { tcgetattr(0, &mut orig) } == 0 {
            let mut raw = orig;
            unsafe { cfmakeraw(&mut raw) };
            raw.c_cc[VMIN] = 1;
            raw.c_cc[VTIME] = 0;
            if unsafe { tcsetattr(0, TCSANOW, &raw) } == 0 {
                let _ = SAVED_TERMIOS.set(orig);
            }
        }
        TERM_ACTIVE.store(true, Ordering::SeqCst);
        // Guard exists before the first write, so a failed write still restores the tty.
        let guard = RawTerm { _private: () };
        let mut out = io::stdout().lock();
        out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H")?;
        out.flush()?;
        Ok(guard)
    }
}

impl Drop for RawTerm {
    fn drop(&mut self) {
        // push out any buffered frame first, so the restore sequence comes last
        let _ = io::stdout().lock().flush();
        restore_terminal();
    }
}

pub struct LocalTm {
    pub year: i32,
    pub mon: u32,
    pub day: u32,
    pub hour: u32,
    pub min: u32,
    pub sec: u32,
    pub gmtoff: i64,
}

pub fn localtime(unix_s: i64) -> Option<LocalTm> {
    let mut tm = Tm::default();
    let ptr = unsafe { localtime_r(&unix_s, &mut tm) };
    if ptr.is_null() {
        return None;
    }
    Some(LocalTm {
        year: tm.tm_year + 1900,
        mon: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        min: tm.tm_min as u32,
        sec: tm.tm_sec as u32,
        gmtoff: tm.tm_gmtoff,
    })
}
