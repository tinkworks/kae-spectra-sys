//! The calls on this host: FIFOs made under `CARGO_TARGET_TMPDIR`, and on macOS
//! `launch_activate_socket` outside launchd, and inside a throwaway launchd agent when
//! `KAE_SPECTRA_SYS_LIVE_LAUNCHD=1` (skipped otherwise).

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use kae_spectra_sys::{create_fifo_in, mkfifo};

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
    let fd = create_fifo_in(File::open(&dir).unwrap(), "b", 0o666).unwrap();
    assert_eq!(File::from(fd).metadata().unwrap().permissions().mode() & 0o7777, 0o640);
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

#[test]
fn create_fifo_in_gives_a_fifo_opened_both_ways() {
    let dir = Dir::new("both");
    let mut fifo = File::from(create_fifo_in(dir.open(), "jobs", 0o600).unwrap());
    assert_eq!(mode_of(&dir.0.join("jobs")), (true, 0o600));
    // Held open both ways: opening it to read or to write doesn't wait.
    let mut reader = File::open(dir.0.join("jobs")).unwrap();
    let mut writer = fs::OpenOptions::new().write(true).open(dir.0.join("jobs")).unwrap();
    fifo.write_all(b"++").unwrap();
    let mut two = [0_u8; 2];
    reader.read_exact(&mut two).unwrap();
    assert_eq!(&two, b"++");
    // A token written back is read on the descriptor returned, as a jobserver does.
    writer.write_all(b"+").unwrap();
    let mut one = [0_u8; 1];
    fifo.read_exact(&mut one).unwrap();
    assert_eq!(&one, b"+");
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
fn a_launchd_agent_gets_its_socket() {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    if std::env::var_os("KAE_SPECTRA_SYS_LIVE_LAUNCHD").is_none_or(|v| v != "1") {
        eprintln!("skipped: set KAE_SPECTRA_SYS_LIVE_LAUNCHD=1 to load a throwaway launchd agent");
        return;
    }
    let dir = Dir::new("ld");
    let uid = String::from_utf8(Command::new("/usr/bin/id").arg("-u").output().unwrap().stdout).unwrap().trim().to_owned();
    let label = format!("com.github.tinkworks.kae-spectra-sys.test.{}", std::process::id());
    let socket = dir.0.join("s");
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
            exe = exe.display(),
            socket = socket.display(),
            err = dir.0.join("err.log").display(),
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
