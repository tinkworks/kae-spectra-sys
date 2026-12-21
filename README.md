# kae-spectra-sys

The host system calls that rustix lacks, for macOS and Linux: making a FIFO (`mkfifo`) and launchd socket activation (`launch_activate_socket`).

A library, `kae_spectra_sys`, with one dependency (`libc`). It is not on crates.io: depend on a git revision.

```toml
kae-spectra-sys = { git = "https://github.com/tinkworks/kae-spectra-sys", rev = "<sha>" }
```

```rust
let dir = std::fs::File::open(private_dir)?;                   // only this user can write to it
let fifo = kae_spectra_sys::create_fifo_in(&dir, "jobs-7", 0o600)?; // made, opened both ways, checked
kae_spectra_sys::mkfifo("/path/to/f", 0o600)?;                   // made only
let fds = kae_spectra_sys::launch_activate_socket("Listeners")?;   // macOS: launchd's sockets
```

| | `mkfifo` | `create_fifo_in` |
|---|---|---|
| Makes | `mkfifo(path, mode)` | `mkfifoat(dir, name, mode)` |
| Mode | `mode` less the umask | the same |
| Something already there, a link included | `AlreadyExists`, the link not followed | the same |
| Returns | nothing | the FIFO opened read-write, blocking, close-on-exec |
| Replaced before the open | the caller's problem | refused: `fstat` must show a FIFO of this user with no bit outside `mode` |

`create_fifo_in` is the one to use. Between making a FIFO and opening it by name, whoever can write
to its directory can put something else there; `create_fifo_in` opens it with `O_NOFOLLOW` and
`O_NONBLOCK` and checks the descriptor, so the caller never opens by name.

`launch_activate_socket(name)` returns the listening descriptors launchd made for the `Sockets` entry
`name` of the job's plist. Its errors carry a `LaunchError` (`LaunchError::of`): `NotLaunchedByLaunchd`
(`ESRCH`), `NoSuchSocket` (`ENOENT`) and `AlreadyActivated` (`EALREADY`). launch.h gives `ENOENT` for an
unknown name, but on macOS 26.6.2 (2026-12-21, an Apple M3 Max) launchd answered it with `ESRCH`:
`KAE_SPECTRA_SYS_LIVE_LAUNCHD=1 cargo nextest run -E 'test(a_launchd_agent_gets_its_socket)'`. On Linux
it is always `Unsupported`.

## Tests

`tests/live.rs` makes FIFOs under `CARGO_TARGET_TMPDIR` and calls `launch_activate_socket` outside
launchd. With `KAE_SPECTRA_SYS_LIVE_LAUNCHD=1`, on macOS, it also loads a launchd agent with a
throwaway label (`com.github.tinkworks.kae-spectra-sys.test.<pid>`) into this user's GUI domain,
connects to its socket and checks what the agent was given; the agent is booted out and its plist
deleted however the test ends. Without the variable that test passes without loading anything.
