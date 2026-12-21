//! Every system call this crate makes that Rust's standard library doesn't: the only module with
//! `unsafe`. Each wrapper is safe to call and returns plain values.
#![expect(unsafe_code, reason = "the FFI boundary: mkfifo, openat and ioctl on both, launch_activate_socket on macOS")]

use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};

#[cfg(target_os = "macos")]
pub(crate) use darwin::*;

/// `bits` as a `mode_t`, 16 bits on macOS: the caller has checked it is at most 0o777.
#[cfg(target_os = "macos")]
fn mode(bits: u32) -> libc::mode_t {
    (bits & 0o777) as libc::mode_t
}

/// `bits` as a `mode_t`, 32 bits on Linux: the caller has checked it is at most 0o777.
#[cfg(not(target_os = "macos"))]
fn mode(bits: u32) -> libc::mode_t {
    bits & 0o777
}

/// `mkfifo(path, bits)`: the process's umask clears bits first; fails with `EEXIST` if anything is
/// at `path`, a symbolic link included, which it doesn't follow.
pub(crate) fn mkfifo(path: &CStr, bits: u32) -> io::Result<()> {
    let bits = mode(bits);
    // SAFETY: `path` is a NUL-terminated string that lives for the call; mkfifo only reads it.
    let rc = unsafe { libc::mkfifo(path.as_ptr(), bits) };
    if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// `mkfifoat(dir, name, bits)`: [`mkfifo`] for `name` in the directory `dir`.
pub(crate) fn mkfifoat(dir: BorrowedFd<'_>, name: &CStr, bits: u32) -> io::Result<()> {
    let bits = mode(bits);
    // SAFETY: `dir` is an open descriptor borrowed for the call and `name` a NUL-terminated string
    // that lives for it; mkfifoat only reads them.
    let rc = unsafe { libc::mkfifoat(dir.as_raw_fd(), name.as_ptr(), bits) };
    if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Which end of a FIFO [`open_nonblocking`] opens.
#[derive(Clone, Copy)]
pub(crate) enum End {
    Read,
    Write,
}

/// Opens `name` in `dir` read-only or write-only, never following a symbolic link, never blocking,
/// close-on-exec and never a controlling terminal. The descriptor stays non-blocking.
///
/// A FIFO's read end opens at once with `O_NONBLOCK`; its write end then fails with `ENXIO` unless
/// some process has it open to read, so the read end is opened first. `O_NONBLOCK` also keeps
/// anything else that may be at `name`, a device for one, from blocking the open.
pub(crate) fn open_nonblocking(dir: BorrowedFd<'_>, name: &CStr, end: End) -> io::Result<OwnedFd> {
    let access = match end {
        End::Read => libc::O_RDONLY,
        End::Write => libc::O_WRONLY,
    };
    let flags = access | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY;
    // SAFETY: `dir` is an open descriptor borrowed for the call and `name` a NUL-terminated string
    // that lives for it; without O_CREAT, openat reads no mode argument.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a new descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// `ioctl(fd, FIONREAD)`: the bytes waiting to be read on `fd`. On macOS a FIFO answers it only on
/// a read-only descriptor (a read-write one says 0).
pub(crate) fn fionread(fd: BorrowedFd<'_>) -> io::Result<usize> {
    let mut n: libc::c_int = 0;
    // SAFETY: FIONREAD writes one int to the pointer given, which points to `n` for the call; the
    // descriptor is borrowed for it.
    let rc = unsafe { libc::ioctl(fd.as_raw_fd(), libc::FIONREAD, &raw mut n) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    usize::try_from(n).map_err(|_| io::Error::other(format!("FIONREAD answered {n}")))
}

/// The effective user id.
pub(crate) fn geteuid() -> u32 {
    // SAFETY: geteuid has no preconditions and always succeeds.
    unsafe { libc::geteuid() }
}

#[cfg(target_os = "macos")]
mod darwin {
    use std::ffi::{CStr, c_char, c_int};
    use std::os::fd::{FromRawFd, OwnedFd};

    unsafe extern "C" {
        /// `<launch.h>`, in libSystem since macOS 10.10. libc has no copy.
        fn launch_activate_socket(name: *const c_char, fds: *mut *mut c_int, cnt: *mut libc::size_t) -> c_int;
    }

    /// The descriptors launchd made for the socket `name` in this job's plist, or the error code
    /// `launch_activate_socket` returned (not `errno`). A negative descriptor in its answer, which
    /// it never gives, is `EBADF`, and the others are closed.
    pub(crate) fn activate_socket(name: &CStr) -> Result<Vec<OwnedFd>, c_int> {
        let mut fds: *mut c_int = std::ptr::null_mut();
        let mut cnt: libc::size_t = 0;
        // SAFETY: `name` is a NUL-terminated string that lives for the call; `fds` and `cnt` are
        // valid places for the function to write the array and its length.
        let rc = unsafe { launch_activate_socket(name.as_ptr(), &raw mut fds, &raw mut cnt) };
        if rc != 0 {
            return Err(rc);
        }
        if fds.is_null() {
            return Ok(Vec::new());
        }
        let mut owned = Vec::with_capacity(cnt);
        let mut bad = false;
        for i in 0..cnt {
            // SAFETY: on success `fds` points to `cnt` ints that launchd allocated with malloc, and
            // `i < cnt`.
            let fd = unsafe { fds.add(i).read() };
            if fd < 0 {
                bad = true;
            } else {
                // SAFETY: each descriptor in the array is a new one given to this process, owned by
                // nothing else; it is taken once.
                owned.push(unsafe { OwnedFd::from_raw_fd(fd) });
            }
        }
        // SAFETY: the array was allocated with malloc and the caller frees it (launch.h); nothing
        // reads it after this.
        unsafe { libc::free(fds.cast()) };
        if bad { Err(libc::EBADF) } else { Ok(owned) }
    }
}
