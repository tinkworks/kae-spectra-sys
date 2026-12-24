//! Making a FIFO: [`mkfifo`] at a path, and [`create_fifo_in`] and [`open_fifo_in`], which open
//! both ends of one in a directory and check, on the descriptors, what they opened.

use std::ffi::{CString, OsStr};
use std::fs::{File, Metadata};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;

use crate::sys::{self, End};

/// The permission bits a mode may have. Set-user-id, set-group-id and sticky mean nothing on a FIFO.
const PERMISSIONS: u32 = 0o777;

/// The group and other write bits: a directory with either is refused.
const WRITABLE_BY_OTHERS: u32 = 0o022;

/// Makes a FIFO at `path` with the permission bits `mode`, less the process's umask (as
/// `mkfifo(2)` does: `0o600` stays `0o600` under the usual umask `0o022`, `0o666` becomes `0o644`).
///
/// Fails with [`io::ErrorKind::AlreadyExists`] if anything is at `path`, a symbolic link included,
/// dangling or not: the link isn't followed. A `mode` with bits outside `0o777`, or a path with a
/// NUL byte, is [`io::ErrorKind::InvalidInput`].
///
/// The FIFO is made, not opened. Whoever can write to its directory can replace it between this call
/// and the caller's `open`, with another FIFO, a file or a link. To use it safely, make it in a
/// directory only this user can write to and use [`create_fifo_in`], which opens it and checks it.
pub fn mkfifo(path: impl AsRef<Path>, mode: u32) -> io::Result<()> {
    check_mode(mode)?;
    let path = c_string(path.as_ref().as_os_str())?;
    sys::mkfifo(&path, mode)
}

/// Both ends of a FIFO, from [`create_fifo_in`] or [`open_fifo_in`]: one descriptor to read and
/// count, one to write. Both are non-blocking and close-on-exec.
///
/// - `read` is read-only: macOS answers `FIONREAD` ([`Fifo::waiting`]) only on such a descriptor. A
///   read of an empty FIFO is [`io::ErrorKind::WouldBlock`], never end of file, while `write` is open.
/// - `write` is write-only. A write to a full FIFO is [`io::ErrorKind::WouldBlock`].
/// - While a `Fifo` lives the FIFO keeps its bytes, though no other process has it open, and an open
///   of it elsewhere, to read or to write, doesn't wait. There is no read-write descriptor: POSIX
///   leaves `O_RDWR` on a FIFO undefined (Linux defines it, fifo(7)), and holding both ends does the same.
///
/// A FIFO holds a bounded number of bytes, and a write to a full one is `WouldBlock`. Its capacity
/// is the system's, not set here: 8192 bytes on macOS (measured), 64 KiB by default on Linux
/// (`fcntl(F_GETPIPE_SZ)` reads it, `F_SETPIPE_SZ` changes it, fifo(7), pipe(7)).
///
/// To make them blocking, clear `O_NONBLOCK` on the one wanted (`fcntl(F_SETFL)`, rustix's
/// `fcntl_setfl`); it is set on each end's own open file description, so the other end keeps it.
#[derive(Debug)]
#[non_exhaustive]
pub struct Fifo {
    /// The read end, `O_RDONLY | O_NONBLOCK`.
    pub read: OwnedFd,
    /// The write end, `O_WRONLY | O_NONBLOCK`.
    pub write: OwnedFd,
}

impl Fifo {
    /// The bytes in the FIFO now, read without taking them (`FIONREAD` on [`Fifo::read`]).
    pub fn waiting(&self) -> io::Result<usize> {
        sys::fionread(self.read.as_fd())
    }
}

/// Makes the FIFO `name` in the directory `dir` with the permission bits `mode` less the umask,
/// as [`mkfifo`] does, and opens both its ends: see [`Fifo`].
///
/// `dir` is an open directory, such as a [`File`] of it. `name` is one file name: empty, `.`, `..`
/// or a name with `/` or a NUL byte is [`io::ErrorKind::InvalidInput`]; so is a `mode` with bits
/// outside `0o777`. Anything already at `name` is [`io::ErrorKind::AlreadyExists`].
///
/// # What it checks, and what it can't
///
/// The FIFO is made by name and then opened by name, twice, so whoever can write to `dir` can put
/// something else there in between. Before it makes anything it refuses a `dir` that isn't a
/// directory owned by this process's effective user with no group or other write bit (a sticky
/// `/tmp` is refused too): then only this user can change what is at `name`. It opens the read end
/// with `O_NOFOLLOW` and `O_NONBLOCK`, then the write end, and checks with `fstat` that both are the
/// same file and that it is a FIFO, owned by the effective user, with one link and no permission bit
/// outside `mode`. A file, a directory, a link, another user's FIFO, a wider mode, and a hard link
/// to an older FIFO of this user's put in its place are refused, and what is there is left in place:
/// a retry of the same name is then [`io::ErrorKind::AlreadyExists`]. All of these are
/// [`io::ErrorKind::PermissionDenied`], a symbolic link at the name too.
///
/// The directory check reads the mode bits and the owner only, not an access control list: on macOS
/// an ACL entry (`chmod +a`) can give another user write access to a `0700` directory, and the check
/// doesn't see it. Don't put an ACL that grants write on the directory.
///
/// Any FIFO of this user's with one link and the right mode passes, though it isn't the one made:
/// another process of this user's can always swap one in. That user already has this user's rights,
/// so the check doesn't try to tell them apart.
pub fn create_fifo_in(dir: impl AsFd, name: impl AsRef<OsStr>, mode: u32) -> io::Result<Fifo> {
    check_mode(mode)?;
    let name = file_name(name.as_ref())?;
    let dir = dir.as_fd();
    let euid = sys::geteuid();
    check_dir_fd(dir, euid)?;
    sys::mkfifoat(dir, &name, mode)?;
    open_ends(dir, &name, mode, euid)
}

/// Opens both ends of the FIFO `name` that is already in `dir`, such as one an earlier process made
/// with [`create_fifo_in`] and holds open: see [`Fifo`].
///
/// It checks `dir`, `name` and what it opened as [`create_fifo_in`] does, `mode` being the widest
/// permission bits the FIFO may have. Nothing at `name` is [`io::ErrorKind::NotFound`]; a symbolic
/// link is refused with [`io::ErrorKind::PermissionDenied`], not followed. The bytes in the FIFO are kept only while some process has it
/// open: a FIFO nobody holds is empty when it is opened again.
pub fn open_fifo_in(dir: impl AsFd, name: impl AsRef<OsStr>, mode: u32) -> io::Result<Fifo> {
    check_mode(mode)?;
    let name = file_name(name.as_ref())?;
    let dir = dir.as_fd();
    let euid = sys::geteuid();
    check_dir_fd(dir, euid)?;
    open_ends(dir, &name, mode, euid)
}

/// Opens the read end of `name` and then its write end (which fails with `ENXIO` without a reader),
/// and checks both.
fn open_ends(dir: BorrowedFd<'_>, name: &CString, mode: u32, euid: u32) -> io::Result<Fifo> {
    let read = File::from(sys::open_nonblocking(dir, name, End::Read).map_err(link_refused)?);
    let read_meta = read.metadata()?;
    check_fifo(&Seen::of(&read_meta), euid, mode)?;
    let write = File::from(sys::open_nonblocking(dir, name, End::Write).map_err(link_refused)?);
    let write_meta = write.metadata()?;
    check_fifo(&Seen::of(&write_meta), euid, mode)?;
    if (write_meta.dev(), write_meta.ino()) != (read_meta.dev(), read_meta.ino()) {
        return Err(refused("the two ends opened are different FIFOs: it was replaced between the opens"));
    }
    Ok(Fifo { read: read.into(), write: write.into() })
}

/// An open that `O_NOFOLLOW` failed with `ELOOP` because a symbolic link is at the name, as
/// [`io::ErrorKind::PermissionDenied`] like the other refusals; any other error as it is.
fn link_refused(e: io::Error) -> io::Error {
    if e.raw_os_error() == Some(libc::ELOOP) { refused("a symbolic link is at the name: it is not followed") } else { e }
}

fn check_dir_fd(dir: BorrowedFd<'_>, euid: u32) -> io::Result<()> {
    let meta = File::from(dir.try_clone_to_owned()?).metadata()?;
    check_dir(meta.is_dir(), meta.uid(), euid, meta.mode())
}

/// Whether `dir` is a directory only `euid` can write to.
fn check_dir(is_dir: bool, uid: u32, euid: u32, st_mode: u32) -> io::Result<()> {
    if !is_dir {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "dir is not a directory"));
    }
    if uid != euid {
        return Err(refused(format!("the directory is owned by uid {uid}, not {euid}: it must be writable only by this user")));
    }
    if st_mode & WRITABLE_BY_OTHERS != 0 {
        return Err(refused(format!(
            "the directory has mode {:#o}, writable by group or other: it must be writable only by this user",
            st_mode & 0o7777
        )));
    }
    Ok(())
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

/// What `fstat` showed of an opened file.
struct Seen {
    is_fifo: bool,
    uid: u32,
    st_mode: u32,
    nlink: u64,
}

impl Seen {
    fn of(meta: &Metadata) -> Self {
        Self { is_fifo: meta.file_type().is_fifo(), uid: meta.uid(), st_mode: meta.mode(), nlink: meta.nlink() }
    }
}

/// Whether the opened file passes: a FIFO, owned by `euid`, with one link (a hard link swapped in
/// has two) and no permission bit outside `mode` (the umask may have cleared some).
fn check_fifo(seen: &Seen, euid: u32, mode: u32) -> io::Result<()> {
    if !seen.is_fifo {
        return Err(refused("what was opened is not a FIFO"));
    }
    if seen.uid != euid {
        return Err(refused(format!("the FIFO opened is owned by uid {}, not {euid}", seen.uid)));
    }
    if seen.nlink != 1 {
        return Err(refused(format!("the FIFO opened has {} links, not 1: a hard link was put there", seen.nlink)));
    }
    let extra = seen.st_mode & 0o7777 & !mode;
    if extra != 0 {
        return Err(refused(format!("the FIFO opened has mode {:#o}, wider than {mode:#o}", seen.st_mode & 0o7777)));
    }
    Ok(())
}

fn refused(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, why.into())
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
    fn a_symbolic_link_at_the_name_is_permission_denied_and_other_errors_pass() {
        let link = link_refused(io::Error::from_raw_os_error(libc::ELOOP));
        assert_eq!(link.kind(), io::ErrorKind::PermissionDenied);
        assert!(link.to_string().contains("symbolic link"));
        assert_eq!(link_refused(io::Error::from_raw_os_error(libc::ENOENT)).kind(), io::ErrorKind::NotFound);
        assert_eq!(link_refused(io::Error::from_raw_os_error(libc::ENXIO)).raw_os_error(), Some(libc::ENXIO));
    }

    #[test]
    fn a_path_with_a_nul_byte_is_invalid_input() {
        assert_eq!(c_string(OsStr::new("a\0")).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn only_a_fifo_of_this_user_with_one_link_and_the_mode_passes() {
        let fifo = 0o010_000;
        let seen = |is_fifo, uid, st_mode, nlink| Seen { is_fifo, uid, st_mode, nlink };
        assert!(check_fifo(&seen(true, 501, fifo | 0o600, 1), 501, 0o600).is_ok());
        // The umask cleared bits: fewer is fine.
        assert!(check_fifo(&seen(true, 501, fifo | 0o640, 1), 501, 0o666).is_ok());
        assert!(check_fifo(&seen(true, 501, fifo, 1), 501, 0o600).is_ok());
        // A regular file, another user's FIFO, a hard link, a wider mode, a set-user-id bit.
        let refused = |s: &Seen| check_fifo(s, 501, 0o600).unwrap_err();
        assert!(refused(&seen(false, 501, 0o100_600, 1)).to_string().contains("not a FIFO"));
        assert!(refused(&seen(true, 0, fifo | 0o600, 1)).to_string().contains("owned by uid 0"));
        assert!(refused(&seen(true, 501, fifo | 0o600, 2)).to_string().contains("2 links"));
        assert!(refused(&seen(true, 501, fifo | 0o600, 0)).to_string().contains("0 links"));
        assert!(refused(&seen(true, 501, fifo | 0o666, 1)).to_string().contains("0o666"));
        assert_eq!(refused(&seen(true, 501, fifo | 0o4600, 1)).kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn only_a_directory_only_this_user_can_write_to_passes() {
        let dir = 0o040_000;
        assert!(check_dir(true, 501, 501, dir | 0o700).is_ok());
        assert!(check_dir(true, 501, 501, dir | 0o755).is_ok());
        assert_eq!(check_dir(false, 501, 501, 0o100_600).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(check_dir(true, 0, 501, dir | 0o700).unwrap_err().to_string().contains("owned by uid 0"));
        for mode in [0o720, 0o702, 0o1777, 0o770] {
            assert_eq!(check_dir(true, 501, 501, dir | mode).unwrap_err().kind(), io::ErrorKind::PermissionDenied, "{mode:#o}");
        }
    }
}
