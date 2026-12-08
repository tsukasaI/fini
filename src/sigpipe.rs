// Rust sets SIGPIPE to SIG_IGN; restore the default so a closed pipe kills the process instead
// of surfacing as an io::Error (issue #98). Must run before any threads exist.
#[cfg(unix)]
pub fn reset_sigpipe_to_default() {
    #[expect(unsafe_code, reason = "libc::signal has no safe wrapper")]
    // SAFETY: signal() with SIG_DFL/SIG_IGN sets a disposition, not a
    // handler pointer, so there's no memory-safety precondition to violate.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

#[cfg(not(unix))]
pub fn reset_sigpipe_to_default() {}
