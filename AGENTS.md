# kae-spectra-sys

The host system calls that rustix lacks, for macOS and Linux: making and opening a FIFO (`mkfifo`, `create_fifo_in`, `open_fifo_in`) and launchd socket activation (`launch_activate_socket`).

## Rules

- Work on a branch and open a pull request. Never push to `main`.
- A check answers in under a second. Work grows with the change or the named target, never with the
  size of the repository.
- Never report success for work that didn't happen: no match, no input or an unreadable file is an
  error with its own exit code.
- A new dependency needs a reason: `default-features = false`, only the features used, one version
  of every crate (`deny.toml`).
- `unsafe` only in `src/sys.rs`, the FFI, each block with a `SAFETY:` comment; the crate denies it
  everywhere else.
- What can be checked without a system call is pure and tested on every platform (`src/fifo.rs`'s
  checks, `src/launchd.rs`'s error codes). Only the glue is gated by `target_os`.
- Unit tests live in the module; `tests/live.rs` makes FIFOs on this host. Tests write only under
  `CARGO_TARGET_TMPDIR`. Never load a launchd job of your own: the one live launchd test has a
  throwaway label, is booted out in a guard, is `#[ignore]`d and runs only with `KAE_SPECTRA_SYS_LIVE_LAUNCHD=1`.
- A number in the README names the machine, the date and the command that reproduces it.

## Validate

```bash
cargo fmt --check && cargo lint && cargo t
cargo clippy --all-targets --target x86_64-unknown-linux-gnu -- -D warnings  # on a Mac: the Linux glue
KAE_SPECTRA_SYS_LIVE_LAUNCHD=1 cargo t --run-ignored only -E 'test(=a_launchd_agent_gets_its_socket)'  # on a Mac, after a change to launchd: a throwaway agent
```

CI runs on Linux only and lints the macOS glue with `--target aarch64-apple-darwin`; the live tests on
macOS run where a change to `src/sys.rs` or `src/launchd.rs` is made, on a Mac.

The library is built with the Rust in `rust-toolchain.toml` and promises an older one, `rust-version`, for apps on Rune's
version. CI compiles it with that one too (`cargo +1.99.1 check`): use nothing newer.

CI also runs `cargo deny`, repo-rules (`repo-rules.toml`), lock-rules, `cargo shear`, actionlint, zizmor,
shellcheck and typos, and on pull requests nagz: a finding in what the change adds fails the job. `ci` is the one check to require.
`ci/tools.txt` and `ci/tools.sha256` pin lock-rules, nagz, release-plan and repo-rules, released binaries that
`scripts/pinned-binary.sh` downloads and checks; they are copied from the template, so a bump is made there and
copied out, never here.

## Main is red

The run summary lists the merges it covers. Run the failed test alone at a commit in that range
until you find the one that broke it, then fix forward:

```bash
gh workflow run ci.yml -f job=rust -f ref=<full sha> -f test='test(=name)'
```

## Map

- `src/lib.rs`: the API; `src/fifo.rs`: `mkfifo`, `create_fifo_in`, `open_fifo_in`, `Fifo`; `src/launchd.rs`:
  `launch_activate_socket`, `LaunchError`.
- `src/sys.rs`: the system calls, the only `unsafe`.
- `tests/live.rs`: FIFOs on this host, launchd on macOS.
- `mek/pull-request.js`: what [mek](https://github.com/tinkworks/mek) checks on a pull request, beside `ci.yml`.
