//! FRC.framework logs through `NSLog` as it works: "Using ANE runtime compilation" for
//! every model it compiles when an interpolator is created (six to nine lines), and a
//! "Mean: …, STD: …" statistics line for every synthesis, two per frame pair. On a
//! terminal that buries a host's own progress lines (a 192-frame 1080p retime printed
//! 190 of them, 2026-12-17).
//!
//! [`quiet_framework_log`] filters exactly those two messages, process-wide, through
//! Foundation's `_NSSetLogCStringFunction` hook (exported by Foundation on macOS 26.5;
//! looked up at run time, so its absence only leaves the chatter in). Every other
//! `NSLog` line is still written to stderr, in `NSLog`'s own layout. Set `APPLE_FRC_LOG=1`
//! to leave `NSLog` untouched.
use std::ffi::{CStr, c_char, c_int, c_long, c_void};
use std::io::Write;
use std::sync::OnceLock;

/// Foundation's `NSLog` writer: the formatted message (not NUL-terminated), its length,
/// and whether `NSLog` would prefix it with its date and process banner.
type LogWriter = unsafe extern "C" fn(*const c_char, u32, bool);

/// The messages FRC.framework prints on its own, as they begin.
const CHATTER: [&[u8]; 2] = [b"Using ANE runtime compilation", b"Mean: "];

fn chatter(message: &[u8]) -> bool {
    CHATTER.iter().any(|c| message.starts_with(c))
}

/// Install the filter once per process. Returns whether it is in place.
pub fn quiet_framework_log() -> bool {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    *INSTALLED.get_or_init(|| {
        if std::env::var_os("APPLE_FRC_LOG").is_some_and(|v| v != "0") {
            return false;
        }
        unsafe extern "C" {
            fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        }
        const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
        let set = unsafe { dlsym(RTLD_DEFAULT, c"_NSSetLogCStringFunction".as_ptr()) };
        if set.is_null() {
            return false;
        }
        let set: unsafe extern "C" fn(LogWriter) = unsafe { std::mem::transmute(set) };
        unsafe { set(filtered) };
        true
    })
}

unsafe extern "C" fn filtered(message: *const c_char, len: u32, banner: bool) {
    if message.is_null() {
        return;
    }
    let message = unsafe { std::slice::from_raw_parts(message.cast::<u8>(), len as usize) };
    if chatter(message) {
        return;
    }
    let mut line = Vec::with_capacity(message.len() + 64);
    if banner {
        line.extend_from_slice(nslog_banner().as_bytes());
    }
    line.extend_from_slice(message);
    if !message.ends_with(b"\n") {
        line.push(b'\n');
    }
    // One write, so lines from different threads never interleave mid-line.
    let _ = std::io::stderr().lock().write_all(&line);
}

/// `2026-12-17 12:14:52.593 abner-process[47626:3637998] `, as `NSLog` writes it.
fn nslog_banner() -> String {
    #[repr(C)]
    struct Tm {
        sec: c_int,
        min: c_int,
        hour: c_int,
        mday: c_int,
        mon: c_int,
        year: c_int,
        wday: c_int,
        yday: c_int,
        isdst: c_int,
        gmtoff: c_long,
        zone: *const c_char,
    }
    unsafe extern "C" {
        fn localtime_r(clock: *const i64, result: *mut Tm) -> *mut Tm;
        fn getprogname() -> *const c_char;
        fn pthread_threadid_np(thread: *mut c_void, id: *mut u64) -> c_int;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let mut tm: Tm = unsafe { std::mem::zeroed() };
    unsafe { localtime_r(&secs, &mut tm) };
    let name = unsafe { getprogname() };
    let name = if name.is_null() {
        "?".into()
    } else {
        unsafe { CStr::from_ptr(name) }.to_string_lossy()
    };
    let mut tid = 0u64;
    unsafe { pthread_threadid_np(std::ptr::null_mut(), &mut tid) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {name}[{}:{tid}] ",
        tm.year + 1900,
        tm.mon + 1,
        tm.mday,
        tm.hour,
        tm.min,
        tm.sec,
        now.subsec_millis(),
        std::process::id(),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_frc_chatter_is_filtered() {
        assert!(super::chatter(b"Using ANE runtime compilation"));
        assert!(super::chatter(b"Mean: 0.451930, STD: 0.131821, First: 0.45"));
        assert!(!super::chatter(b"Meanwhile, something else"));
        assert!(!super::chatter(b"apple.frc: discarded a broken frame"));
        let banner = super::nslog_banner();
        assert!(banner.ends_with("] ") && banner.as_bytes()[4] == b'-', "{banner}");
    }
}
