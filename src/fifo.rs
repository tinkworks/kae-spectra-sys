//! Making a FIFO: [`mkfifo`] at a path, and [`create_fifo_in`], which also opens it and checks that
//! what it opened is the FIFO it made.

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;

use crate::sys;

/// The permission bits a mode may have. Set-user-id, set-group-id and sticky mean nothing on a FIFO.
const PERMISSIONS: u32 = 0o777;

/// Makes a FIFO at `path` with the permission bits `mode`, less the process's umask (as
/// `mkfifo(2)` does: `0o600` stays `0o600` under the usual umask `0o022`, `0o666` becomes `0o644`).
///
/// Fails with [`io::ErrorKind::AlreadyExists`] if anything is at `path`, a symbolic link included,
/// dangling or not: the link isn't followed. A `mode` with bits outside `0o777`, or a path with a
/// NUL byte, is [`io::ErrorKind::InvalidInput`].
///
/// The FIFO is made, not opened. Whoever can write to its directory can replace it between this call
/// and the caller's `open`, with another FIFO, a file or a link. To use it safely, make it in a
/// directory only this user can write to, or use [`create_fifo_in`], which opens it and checks it.
pub fn mkfifo(path: impl AsRef<Path>, mode: u32) -> io::Result<()> {
    check_mode(mode)?;
    let path = c_string(path.as_ref().as_os_str())?;
    sys::mkfifo(&path, mode)
}

/// Makes the FIFO `name` in the directory `dir` with the permission bits `mode` less the umask,
/// as [`mkfifo`] does, and returns it opened for reading and writing.
///
/// `dir` is an open directory, such as a [`File`] of it. `name` is one file name: empty, `.`, `..`
/// or a name with `/` or a NUL byte is [`io::ErrorKind::InvalidInput`]; so is a `mode` with bits
/// outside `0o777`. Anything already at `name` is [`io::ErrorKind::AlreadyExists`].
///
/// After it opens `name` (without following a link and without blocking), it checks with `fstat`
/// that the descriptor is a FIFO, owned by this process's effective user, with no permission bit
/// outside `mode`: something put there between the two calls is refused, and left in place. The
/// descriptor returned is blocking and close-on-exec. Holding it open both ways, the FIFO never
/// reaches end of file for a reader, and opening it from elsewhere, to read or to write, doesn't wait.
pub fn create_fifo_in(dir: impl AsFd, name: impl AsRef<OsStr>, mode: u32) -> io::Result<OwnedFd> {
    check_mode(mode)?;
    let name = file_name(name.as_ref())?;
    let dir = dir.as_fd();
    sys::mkfifoat(dir, &name, mode)?;
    let file = File::from(sys::open_rdwr_nonblocking(dir, &name)?);
    let meta = file.metadata()?;
    check_made(meta.file_type().is_fifo(), meta.uid(), sys::geteuid(), meta.mode(), mode)?;
    let fd = OwnedFd::from(file);
    sys::set_blocking(fd.as_fd())?;
    Ok(fd)
}

fn check_mode(mode: u32) -> io::Result<()> {
    if mode & !PERMISSIONS == 0 {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidInput, format!("mode {mode:#o} has bits outside 0o777")))
    }
}

fn c_string(s: &OsStr) -> io::Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a path with a NUL byte"))
}

/// `name` as one file name in a directory.
fn file_name(name: &OsStr) -> io::Result<CString> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("\"{}\" is not one file name", name.display())));
    }
    c_string(name)
}

/// Whether the opened file is the FIFO just made: a FIFO, owned by `euid`, with no permission bit
/// outside `mode` (the umask may have cleared some).
fn check_made(is_fifo: bool, uid: u32, euid: u32, st_mode: u32, mode: u32) -> io::Result<()> {
    if !is_fifo {
        return Err(io::Error::other("what was opened is not a FIFO: it was replaced after it was made"));
    }
    if uid != euid {
        return Err(io::Error::other(format!("the FIFO opened is owned by uid {uid}, not {euid}: it was replaced after it was made")));
    }
    let extra = st_mode & 0o7777 & !mode;
    if extra != 0 {
        return Err(io::Error::other(format!(
            "the FIFO opened has mode {:#o}, wider than {mode:#o}: it was replaced after it was made",
            st_mode & 0o7777
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_outside_the_permission_bits_is_refused() {
        assert!(check_mode(0o777).is_ok());
        assert!(check_mode(0).is_ok());
        for mode in [0o1600, 0o2600, 0o4600, 0o10600, u32::MAX] {
            assert_eq!(check_mode(mode).unwrap_err().kind(), io::ErrorKind::InvalidInput, "{mode:#o}");
        }
    }

    #[test]
    fn a_name_must_be_one_file_name() {
        assert_eq!(file_name(OsStr::new("jobs-7")).unwrap().as_bytes(), b"jobs-7");
        for name in ["", ".", "..", "a/b", "/abs", "dir/", "nul\0byte"] {
            assert_eq!(file_name(OsStr::new(name)).unwrap_err().kind(), io::ErrorKind::InvalidInput, "{name:?}");
        }
        assert!(file_name(OsStr::new("...")).is_ok());
    }

    #[test]
    fn a_path_with_a_nul_byte_is_invalid_input() {
        assert_eq!(c_string(OsStr::new("a\0")).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn only_the_fifo_just_made_passes() {
        let fifo = 0o010_000;
        assert!(check_made(true, 501, 501, fifo | 0o600, 0o600).is_ok());
        // The umask cleared bits: fewer is fine.
        assert!(check_made(true, 501, 501, fifo | 0o640, 0o666).is_ok());
        assert!(check_made(true, 501, 501, fifo, 0o600).is_ok());
        // A regular file, another user's FIFO, a wider mode, a set-user-id bit.
        assert!(check_made(false, 501, 501, 0o100_600, 0o600).unwrap_err().to_string().contains("not a FIFO"));
        assert!(check_made(true, 0, 501, fifo | 0o600, 0o600).unwrap_err().to_string().contains("owned by uid 0"));
        assert!(check_made(true, 501, 501, fifo | 0o666, 0o600).unwrap_err().to_string().contains("0o666"));
        assert!(check_made(true, 501, 501, fifo | 0o4600, 0o600).is_err());
    }
}
