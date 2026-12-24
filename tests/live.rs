//! The calls on this host: FIFOs made under `CARGO_TARGET_TMPDIR`, and on macOS
//! `launch_activate_socket` outside launchd, and inside a throwaway launchd agent, an ignored test
//! that runs only with `KAE_SPECTRA_SYS_LIVE_LAUNCHD=1`.

#![expect(clippy::unwrap_used, reason = "tests: clippy 1.99 ignores allow-unwrap-in-tests in tests/*.rs")]

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use kae_spectra_sys::{Fifo, create_fifo_in, mkfifo, open_fifo_in};

/// A fresh directory only this user can write to, removed when the test ends.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }

    fn open(&self) -> File {
        File::open(&self.0).unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn mode_of(path: &Path) -> (bool, u32) {
    let meta = fs::symlink_metadata(path).unwrap();
    (meta.file_type().is_fifo(), meta.permissions().mode() & 0o7777)
}

/// Runs the ignored test `name` of this binary again in a child, through `/bin/sh -c script` with
/// `env` set, and checks that it ran and passed.
fn run_child(script: &str, name: &str, env: (&str, &Path)) {
    let exe = std::env::current_exe().unwrap();
    let out = Command::new("/bin/sh")
        .args(["-c", script])
        .arg(&exe)
        .args([name, "--exact", "--ignored", "--test-threads=1"])
        .env(env.0, env.1)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    // An exact filter that matches nothing passes too.
    assert!(stdout.contains("1 passed"), "{stdout}");
}

#[test]
fn the_umask_clears_bits_of_the_mode() {
    let dir = Dir::new("umask");
    run_child("umask 027 && exec \"$0\" \"$@\"", "umask_child", ("KAE_SPECTRA_SYS_UMASK_DIR", &dir.0));
}

#[test]
#[ignore = "run by the_umask_clears_bits_of_the_mode, under umask 027"]
fn umask_child() {
    let dir = PathBuf::from(std::env::var_os("KAE_SPECTRA_SYS_UMASK_DIR").expect("run by the_umask_clears_bits_of_the_mode"));
    mkfifo(dir.join("a"), 0o666).unwrap();
    assert_eq!(mode_of(&dir.join("a")), (true, 0o640));
    let fifo = create_fifo_in(File::open(&dir).unwrap(), "b", 0o666).unwrap();
    assert_eq!(File::from(fifo.read).metadata().unwrap().permissions().mode() & 0o7777, 0o640);
    mkfifo(dir.join("c"), 0o600).unwrap();
    assert_eq!(mode_of(&dir.join("c")), (true, 0o600));
}

#[test]
fn mkfifo_makes_a_fifo_with_the_mode_given() {
    let dir = Dir::new("mode");
    mkfifo(dir.0.join("f"), 0o600).unwrap();
    // No usual umask clears an owner bit.
    assert_eq!(mode_of(&dir.0.join("f")), (true, 0o600));
}

/// A regular file, a directory, a FIFO, a link to a file and a dangling link, in `dir`.
fn occupied(dir: &Path) -> Vec<PathBuf> {
    fs::write(dir.join("file"), "x").unwrap();
    fs::create_dir(dir.join("dir")).unwrap();
    mkfifo(dir.join("fifo"), 0o600).unwrap();
    symlink(dir.join("file"), dir.join("link")).unwrap();
    symlink(dir.join("nowhere"), dir.join("dangling")).unwrap();
    ["file", "dir", "fifo", "link", "dangling"].iter().map(|n| dir.join(n)).collect()
}

fn assert_untouched(dir: &Path) {
    assert_eq!(fs::read_to_string(dir.join("file")).unwrap(), "x");
    assert!(fs::symlink_metadata(dir.join("link")).unwrap().file_type().is_symlink());
    assert!(!dir.join("nowhere").exists(), "a dangling link was followed");
}

#[test]
fn mkfifo_refuses_anything_already_there_and_follows_no_link() {
    let dir = Dir::new("mkfifo-exists");
    for path in occupied(&dir.0) {
        assert_eq!(mkfifo(&path, 0o600).unwrap_err().kind(), io::ErrorKind::AlreadyExists, "{}", path.display());
    }
    assert_untouched(&dir.0);
}

#[test]
fn create_fifo_in_refuses_anything_already_there_and_follows_no_link() {
    let dir = Dir::new("create-exists");
    for path in occupied(&dir.0) {
        let name = path.file_name().unwrap();
        assert_eq!(create_fifo_in(dir.open(), name, 0o600).unwrap_err().kind(), io::ErrorKind::AlreadyExists, "{}", path.display());
    }
    assert_untouched(&dir.0);
}

#[test]
fn create_fifo_in_refuses_a_path_and_a_wide_mode() {
    let dir = Dir::new("create-invalid");
    fs::create_dir(dir.0.join("sub")).unwrap();
    for (name, mode) in [("sub/f", 0o600), ("..", 0o600), ("", 0o600), ("f", 0o4600)] {
        assert_eq!(create_fifo_in(dir.open(), name, mode).unwrap_err().kind(), io::ErrorKind::InvalidInput, "{name:?} {mode:#o}");
    }
    assert!(fs::read_dir(dir.0.join("sub")).unwrap().next().is_none());
    assert!(!dir.0.join("f").exists());
}

#[test]
fn a_reader_and_a_writer_pass_bytes_through_mkfifos_fifo() {
    let dir = Dir::new("pass");
    let path = dir.0.join("f");
    mkfifo(&path, 0o600).unwrap();
    // Each open waits for the other end.
    let writer = {
        let path = path.clone();
        std::thread::spawn(move || fs::OpenOptions::new().write(true).open(path).unwrap().write_all(b"hello").unwrap())
    };
    let mut got = String::new();
    File::open(&path).unwrap().read_to_string(&mut got).unwrap();
    writer.join().unwrap();
    assert_eq!(got, "hello");
}

/// The read end of `fifo` as a [`File`], sharing its open file description (and `O_NONBLOCK`).
fn reader(fifo: &Fifo) -> File {
    File::from(fifo.read.try_clone().unwrap())
}

fn writer(fifo: &Fifo) -> File {
    File::from(fifo.write.try_clone().unwrap())
}

#[test]
fn create_fifo_in_gives_both_ends_of_a_fifo() {
    let dir = Dir::new("both");
    let fifo = create_fifo_in(dir.open(), "jobs", 0o600).unwrap();
    assert_eq!(mode_of(&dir.0.join("jobs")), (true, 0o600));
    // Both ends held: opening it by name to read or to write, blocking, doesn't wait.
    let mut other_reader = File::open(dir.0.join("jobs")).unwrap();
    let mut other_writer = fs::OpenOptions::new().write(true).open(dir.0.join("jobs")).unwrap();
    writer(&fifo).write_all(b"++").unwrap();
    let mut two = [0_u8; 2];
    other_reader.read_exact(&mut two).unwrap();
    assert_eq!(&two, b"++");
    // A token written back is read on the read end, as a jobserver does.
    other_writer.write_all(b"+").unwrap();
    let mut one = [0_u8; 1];
    reader(&fifo).read_exact(&mut one).unwrap();
    assert_eq!(&one, b"+");
}

#[test]
fn the_read_end_counts_bytes_and_an_empty_read_would_block() {
    let dir = Dir::new("count");
    let fifo = create_fifo_in(dir.open(), "jobs", 0o600).unwrap();
    assert_eq!(fifo.waiting().unwrap(), 0);
    let mut buf = [0_u8; 8];
    // The write end is held, so an empty FIFO is not at end of file: the read would block.
    assert_eq!(reader(&fifo).read(&mut buf).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    writer(&fifo).write_all(b"+++++").unwrap();
    // FIONREAD on the read-only end: macOS gives 0 on a read-write descriptor.
    assert_eq!(fifo.waiting().unwrap(), 5);
    assert_eq!(reader(&fifo).read(&mut buf[..3]).unwrap(), 3);
    assert_eq!(fifo.waiting().unwrap(), 2);
    assert_eq!(reader(&fifo).read(&mut buf).unwrap(), 2, "no more than is there");
    assert_eq!(reader(&fifo).read(&mut buf).unwrap_err().kind(), io::ErrorKind::WouldBlock);
}

#[test]
fn open_fifo_in_opens_a_fifo_an_earlier_process_holds() {
    use std::os::unix::fs::MetadataExt;
    let dir = Dir::new("adopt");
    let first = create_fifo_in(dir.open(), "jobs", 0o600).unwrap();
    writer(&first).write_all(b"+++").unwrap();
    let second = open_fifo_in(dir.open(), "jobs", 0o600).unwrap();
    assert_eq!(second.waiting().unwrap(), 3);
    let ino = |f: File| f.metadata().unwrap().ino();
    assert_eq!(ino(reader(&second)), ino(reader(&first)));
    // Its ends work alone once the first process's are closed.
    drop(first);
    let mut buf = [0_u8; 3];
    reader(&second).read_exact(&mut buf).unwrap();
    writer(&second).write_all(b"+").unwrap();
    assert_eq!(second.waiting().unwrap(), 1);
}

#[test]
fn open_fifo_in_refuses_what_is_not_this_users_fifo_and_follows_no_link() {
    let dir = Dir::new("open-refused");
    occupied(&dir.0);
    // A FIFO with a wider mode than asked, a hard link to a FIFO, a link to a FIFO.
    mkfifo(dir.0.join("wide"), 0o600).unwrap();
    fs::set_permissions(dir.0.join("wide"), fs::Permissions::from_mode(0o644)).unwrap();
    fs::hard_link(dir.0.join("fifo"), dir.0.join("hard")).unwrap();
    symlink(dir.0.join("wide"), dir.0.join("to-fifo")).unwrap();
    for name in ["file", "dir", "link", "dangling", "wide", "fifo", "hard", "to-fifo", "missing"] {
        assert!(open_fifo_in(dir.open(), name, 0o600).is_err(), "{name}");
    }
    assert_eq!(open_fifo_in(dir.open(), "missing", 0o600).unwrap_err().kind(), io::ErrorKind::NotFound);
    for name in ["link", "dangling", "to-fifo"] {
        assert_eq!(open_fifo_in(dir.open(), name, 0o600).unwrap_err().kind(), io::ErrorKind::PermissionDenied, "{name}");
    }
    assert!(open_fifo_in(dir.open(), "hard", 0o600).unwrap_err().to_string().contains("2 links"));
    assert_untouched(&dir.0);
    // The same FIFO passes once its other link is gone, and a mode as wide as its own.
    fs::remove_file(dir.0.join("hard")).unwrap();
    assert!(open_fifo_in(dir.open(), "fifo", 0o600).is_ok());
    assert!(open_fifo_in(dir.open(), "wide", 0o644).is_ok());
}

#[test]
fn a_directory_others_can_write_to_is_refused_before_anything_is_made() {
    let dir = Dir::new("open-dir");
    mkfifo(dir.0.join("fifo"), 0o600).unwrap();
    for mode in [0o770, 0o703, 0o1777] {
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(mode)).unwrap();
        let e = create_fifo_in(dir.open(), "new", 0o600).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{mode:#o}: {e}");
        assert_eq!(open_fifo_in(dir.open(), "fifo", 0o600).unwrap_err().kind(), io::ErrorKind::PermissionDenied, "{mode:#o}");
        assert!(!dir.0.join("new").exists());
    }
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700)).unwrap();
    // A file is not a directory.
    fs::write(dir.0.join("file"), "x").unwrap();
    let file = File::open(dir.0.join("file")).unwrap();
    assert_eq!(open_fifo_in(&file, "fifo", 0o600).unwrap_err().kind(), io::ErrorKind::InvalidInput);
}

#[cfg(target_os = "macos")]
#[test]
fn outside_launchd_there_is_nothing_to_activate() {
    use kae_spectra_sys::{LaunchError, launch_activate_socket};
    let e = launch_activate_socket("Listeners").unwrap_err();
    assert_eq!(LaunchError::of(&e), Some(LaunchError::NotLaunchedByLaunchd), "{e}");
    assert_eq!(e.kind(), io::ErrorKind::NotFound);
}

/// A launchd agent with a throwaway label in this user's GUI domain: booted out, and its plist and
/// socket deleted with its directory, however the test ends.
#[cfg(target_os = "macos")]
struct Agent {
    target: String,
    _dir: Dir,
}

#[cfg(target_os = "macos")]
impl Drop for Agent {
    fn drop(&mut self) {
        let _ = Command::new("/bin/launchctl").args(["bootout", &self.target]).output();
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "loads a throwaway launchd agent: KAE_SPECTRA_SYS_LIVE_LAUNCHD=1 and --run-ignored"]
fn a_launchd_agent_gets_its_socket() {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    assert!(
        std::env::var_os("KAE_SPECTRA_SYS_LIVE_LAUNCHD").is_some_and(|v| v == "1"),
        "set KAE_SPECTRA_SYS_LIVE_LAUNCHD=1 to load a throwaway launchd agent"
    );
    let dir = Dir::new("ld");
    let uid = String::from_utf8(Command::new("/usr/bin/id").arg("-u").output().unwrap().stdout).unwrap().trim().to_owned();
    let label = format!("com.github.tinkworks.kae-spectra-sys.test.{}", std::process::id());
    let socket = dir.0.join("s");
    // sockaddr_un's sun_path is 104 bytes on macOS, its NUL included.
    let len = socket.as_os_str().len();
    assert!(len < 104, "the socket path is {len} bytes, over macOS's 103: set a shorter CARGO_TARGET_DIR ({})", socket.display());
    let plist = dir.0.join("agent.plist");
    let exe = std::env::current_exe().unwrap();
    fs::write(
        &plist,
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{label}</string>
  <key>ProgramArguments</key>
  <array><string>{exe}</string><string>launchd_child</string><string>--exact</string><string>--ignored</string></array>
  <key>EnvironmentVariables</key><dict><key>KAE_SPECTRA_SYS_LAUNCHD_CHILD</key><string>1</string></dict>
  <key>Sockets</key>
  <dict><key>Listeners</key><dict><key>SockPathName</key><string>{socket}</string><key>SockPathMode</key><integer>384</integer></dict></dict>
  <key>StandardErrorPath</key><string>{err}</string>
</dict>
</plist>
"#,
            exe = xml(&exe),
            socket = xml(&socket),
            err = xml(&dir.0.join("err.log")),
        ),
    )
    .unwrap();
    let agent = Agent { target: format!("gui/{uid}/{label}"), _dir: dir };
    let out = Command::new("/bin/launchctl").args(["bootstrap", &format!("gui/{uid}")]).arg(&plist).output().unwrap();
    assert!(out.status.success(), "launchctl bootstrap: {}", String::from_utf8_lossy(&out.stderr));
    // The first connection starts the job; it answers and exits.
    let mut conn = UnixStream::connect(&socket).unwrap();
    conn.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let mut got = String::new();
    conn.read_to_string(&mut got).unwrap();
    // launch.h says ENOENT for a name the plist doesn't have; macOS 26.6 answers ESRCH.
    assert_eq!(got, "activated 1; again AlreadyActivated; Nope NotLaunchedByLaunchd\n");
    drop(agent);
}

/// `path` as XML text: `&`, `<` and `>` escaped.
#[cfg(target_os = "macos")]
fn xml(path: &Path) -> String {
    path.display().to_string().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "run by launchd for a_launchd_agent_gets_its_socket"]
fn launchd_child() {
    use std::os::unix::net::UnixListener;

    use kae_spectra_sys::{LaunchError, launch_activate_socket};
    if std::env::var_os("KAE_SPECTRA_SYS_LAUNCHD_CHILD").is_none() {
        return;
    }
    let fds = launch_activate_socket("Listeners").unwrap();
    let n = fds.len();
    let again = LaunchError::of(&launch_activate_socket("Listeners").unwrap_err()).unwrap();
    let nope = LaunchError::of(&launch_activate_socket("Nope").unwrap_err()).unwrap();
    let listener = UnixListener::from(fds.into_iter().next().unwrap());
    let (mut conn, _) = listener.accept().unwrap();
    writeln!(conn, "activated {n}; again {again:?}; Nope {nope:?}").unwrap();
}
