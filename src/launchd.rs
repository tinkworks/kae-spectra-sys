//! launchd socket activation: the listening sockets launchd made for this job, so a daemon starts on
//! its first connection.

use std::ffi::{CString, c_int};
use std::fmt;
use std::io;
use std::os::fd::OwnedFd;

/// Why [`launch_activate_socket`] gave no sockets, for the three answers launchd documents. Read it
/// from the [`io::Error`] with [`LaunchError::of`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LaunchError {
    /// `ESRCH`: this process wasn't started by launchd as a job, such as one run from a shell. A
    /// daemon then binds its socket itself. [`io::ErrorKind::NotFound`].
    ///
    /// launch.h gives `ENOENT` for a name the job's plist doesn't have, but macOS 26.6 answers that
    /// with `ESRCH` too (tests/live.rs, `a_launchd_agent_gets_its_socket`): a job that gets this
    /// may have asked for the wrong name.
    NotLaunchedByLaunchd,
    /// `ENOENT`: the job's plist has no socket of that name in `Sockets`, as launch.h documents it.
    /// [`io::ErrorKind::NotFound`].
    NoSuchSocket,
    /// `EALREADY`: this process already took that socket's descriptors. [`io::ErrorKind::AlreadyExists`].
    AlreadyActivated,
}

impl LaunchError {
    /// The `LaunchError` in `e`, if [`launch_activate_socket`] made it from one of launchd's three
    /// documented answers.
    pub fn of(e: &io::Error) -> Option<Self> {
        e.get_ref()?.downcast_ref::<Failure>().map(|f| f.error)
    }

    fn kind(self) -> io::ErrorKind {
        match self {
            Self::NotLaunchedByLaunchd | Self::NoSuchSocket => io::ErrorKind::NotFound,
            Self::AlreadyActivated => io::ErrorKind::AlreadyExists,
        }
    }
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotLaunchedByLaunchd => "this process was not launched by launchd, or its job has no socket of that name",
            Self::NoSuchSocket => "the launchd job has no socket of that name",
            Self::AlreadyActivated => "the socket was already activated by this process",
        })
    }
}

impl std::error::Error for LaunchError {}

/// The error inside the [`io::Error`]: which answer, for which socket name.
#[derive(Debug)]
struct Failure {
    error: LaunchError,
    name: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "launch_activate_socket({:?}): {}", self.name, self.error)
    }
}

impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// The listening sockets launchd made for the entry `name` of this job's `Sockets` (launchd.plist(5)),
/// one descriptor or more (one per address `getaddrinfo` gave), each owned by the caller. macOS only.
///
/// launchd's three documented answers are errors that [`LaunchError::of`] reads:
/// [`LaunchError::NotLaunchedByLaunchd`], [`LaunchError::NoSuchSocket`] and
/// [`LaunchError::AlreadyActivated`]. Any other code is the [`io::Error`] of that `errno`. A `name`
/// with a NUL byte is [`io::ErrorKind::InvalidInput`]. On other systems it is always
/// [`io::ErrorKind::Unsupported`].
pub fn launch_activate_socket(name: &str) -> io::Result<Vec<OwnedFd>> {
    let c_name = CString::new(name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a socket name with a NUL byte"))?;
    activate(name, &c_name)
}

#[cfg(target_os = "macos")]
fn activate(name: &str, c_name: &std::ffi::CStr) -> io::Result<Vec<OwnedFd>> {
    crate::sys::activate_socket(c_name).map_err(|code| error_of(name, code))
}

#[cfg(not(target_os = "macos"))]
fn activate(_name: &str, _c_name: &std::ffi::CStr) -> io::Result<Vec<OwnedFd>> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "launch_activate_socket: launchd is macOS only"))
}

/// The `io::Error` of the code `launch_activate_socket` returned for `name`.
#[cfg_attr(all(not(target_os = "macos"), not(test)), expect(dead_code, reason = "called on macOS; tested everywhere"))]
fn error_of(name: &str, code: c_int) -> io::Error {
    let error = match code {
        libc::ESRCH => LaunchError::NotLaunchedByLaunchd,
        libc::ENOENT => LaunchError::NoSuchSocket,
        libc::EALREADY => LaunchError::AlreadyActivated,
        _ => return io::Error::from_raw_os_error(code),
    };
    io::Error::new(error.kind(), Failure { error, name: name.to_owned() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launchds_three_answers_are_named() {
        for (code, error, kind) in [
            (libc::ESRCH, LaunchError::NotLaunchedByLaunchd, io::ErrorKind::NotFound),
            (libc::ENOENT, LaunchError::NoSuchSocket, io::ErrorKind::NotFound),
            (libc::EALREADY, LaunchError::AlreadyActivated, io::ErrorKind::AlreadyExists),
        ] {
            let e = error_of("jobs", code);
            assert_eq!(LaunchError::of(&e), Some(error));
            assert_eq!(e.kind(), kind);
            assert_eq!(e.to_string(), format!("launch_activate_socket(\"jobs\"): {error}"));
        }
    }

    #[test]
    fn another_code_is_its_errno() {
        let e = error_of("jobs", libc::EPERM);
        assert_eq!(e.raw_os_error(), Some(libc::EPERM));
        assert_eq!(LaunchError::of(&e), None);
        assert_eq!(LaunchError::of(&io::Error::other("other")), None);
    }

    #[test]
    fn a_name_with_a_nul_byte_is_invalid_input() {
        assert_eq!(launch_activate_socket("a\0b").unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn other_systems_have_no_launchd() {
        assert_eq!(launch_activate_socket("jobs").unwrap_err().kind(), io::ErrorKind::Unsupported);
    }
}
