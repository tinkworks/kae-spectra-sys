//! The host system calls that rustix lacks, for macOS and Linux: making a FIFO ([`mkfifo`],
//! [`create_fifo_in`]) and launchd socket activation ([`launch_activate_socket`], macOS only).
//!
//! ```no_run
//! # fn main() -> std::io::Result<()> {
//! use std::fs::File;
//!
//! // A FIFO in a directory only this user can write to, opened and checked to be the one made.
//! let dir = File::open("/run/user/501/waaagh")?;
//! let fifo = kae_spectra_sys::create_fifo_in(&dir, "jobs-7", 0o600)?;
//!
//! // On macOS, the listening socket launchd made for this job, if launchd started it.
//! match kae_spectra_sys::launch_activate_socket("Listeners") {
//!     Ok(fds) => drop(fds), // accept on these
//!     Err(e) if kae_spectra_sys::LaunchError::of(&e).is_some() => {} // bind the socket here
//!     Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {}   // not macOS
//!     Err(e) => return Err(e),
//! }
//! # drop(fifo);
//! # Ok(())
//! # }
//! ```

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
compile_error!("kae-spectra-sys is for macOS and Linux");

mod fifo;
mod launchd;
mod sys;

pub use fifo::{create_fifo_in, mkfifo};
pub use launchd::{LaunchError, launch_activate_socket};
