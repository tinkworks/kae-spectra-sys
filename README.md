# kae-spectra-sys

The host system calls that rustix lacks, for macOS and Linux: making and opening a FIFO (`mkfifo`, `create_fifo_in`, `open_fifo_in`) and launchd socket activation (`launch_activate_socket`).

A library, `kae_spectra_sys`, with one dependency (`libc`). It is not on crates.io: depend on a git revision.

```toml
kae-spectra-sys = { git = "https://github.com/tinkworks/kae-spectra-sys", rev = "<sha>" }
```

```rust
let dir = std::fs::File::open(private_dir)?;                      // only this user can write to it (checked)
let fifo = kae_spectra_sys::create_fifo_in(&dir, "jobs-7", 0o600)?; // made, both ends opened, checked
let tokens = fifo.waiting()?;                                      // FIONREAD on the read-only end
let held = kae_spectra_sys::open_fifo_in(&dir, "jobs-7", 0o600)?;   // an existing one, the same checks
kae_spectra_sys::mkfifo("/path/to/f", 0o600)?;                      // made only
let fds = kae_spectra_sys::launch_activate_socket("Listeners")?;   // macOS: launchd's sockets
```

| | `mkfifo` | `create_fifo_in` | `open_fifo_in` |
|---|---|---|---|
| Makes | `mkfifo(path, mode)` | `mkfifoat(dir, name, mode)` | nothing |
| Mode | `mode` less the umask | the same | at most `mode` |
| Something already there, a link included | `AlreadyExists`, the link not followed | the same | opened if it passes the checks; a link refused |
| Directory | not checked | a directory of this user's, not writable by group or other | the same |
| Returns | nothing | a `Fifo`: a read-only and a write-only end, both non-blocking, close-on-exec | the same |
| Something else put at the name | the caller's problem | refused: `fstat` must show both ends to be one FIFO of this user, one link, no bit outside `mode` | the same |

`create_fifo_in` and `open_fifo_in` are the ones to use. Between making a FIFO and opening it by
name, whoever can write to its directory can put something else there. So they refuse a directory
that group or other can write to, open with `O_NOFOLLOW` and `O_NONBLOCK`, and check the
descriptors: a file, a link, another user's FIFO, a wider mode and a hard link swapped in are
refused. A FIFO of this same user's, with one link and the right mode, passes: another process of
this user's can swap one in, and that is a trust boundary the checks don't cross. A link at the name
is `PermissionDenied` like the other refusals. The directory check reads the mode bits and the owner,
not ACLs: on macOS an ACL entry (`chmod +a`) can give another user write access to a `0700`
directory, unseen.

A FIFO's capacity is the system's: 8192 bytes on macOS (measured in #2's review), 64 KiB by default
on Linux (`F_GETPIPE_SZ`, pipe(7)). A write to a full one is `WouldBlock`.

The read end is read-only because macOS answers `FIONREAD` (`waiting`) only on such a descriptor:
on macOS 26.6.2 an `O_RDWR` descriptor of a FIFO holding bytes says it holds none.
`the_read_end_counts_bytes_and_an_empty_read_would_block` checks the count on the read-only end, and
that a read of an empty FIFO is `WouldBlock`. There is no `O_RDWR` descriptor, which POSIX leaves
undefined on a FIFO: holding both ends keeps the bytes and lets other opens go without waiting.

`launch_activate_socket(name)` returns the listening descriptors launchd made for the `Sockets` entry
`name` of the job's plist. Its errors carry a `LaunchError` (`LaunchError::of`): `NotLaunchedByLaunchd`
(`ESRCH`), `NoSuchSocket` (`ENOENT`) and `AlreadyActivated` (`EALREADY`). launch.h gives `ENOENT` for an
unknown name, but on macOS 26.6.2 (2026-12-21, an Apple M3 Max) launchd answered it with `ESRCH`:
`KAE_SPECTRA_SYS_LIVE_LAUNCHD=1 cargo nextest run --run-ignored only -E 'test(=a_launchd_agent_gets_its_socket)'`. On Linux
it is always `Unsupported`.

## Tests

`tests/live.rs` makes FIFOs under `CARGO_TARGET_TMPDIR` and calls `launch_activate_socket` outside
launchd. With `KAE_SPECTRA_SYS_LIVE_LAUNCHD=1`, on macOS, it also loads a launchd agent with a
throwaway label (`com.github.tinkworks.kae-spectra-sys.test.<pid>`) into this user's GUI domain,
connects to its socket and checks what the agent was given; the agent is booted out and its plist
deleted however the test ends. That test is ignored, so a run without it reports it skipped, and run
without the variable it fails: `KAE_SPECTRA_SYS_LIVE_LAUNCHD=1 cargo nextest run --run-ignored only -E 'test(=a_launchd_agent_gets_its_socket)'`.
