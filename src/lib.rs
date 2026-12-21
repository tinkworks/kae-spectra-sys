//! The host system calls that rustix lacks, for macOS and Linux: making and opening a FIFO
//! ([`mkfifo`], [`create_fifo_in`], [`open_fifo_in`]) and launchd socket activation
//! ([`launch_activate_socket`], macOS only).
//!
//! ```no_run
//! # fn main() -> std::io::Result<()> {
//! use std::fs::File;
//!
//! // A FIFO in a directory only this user can write to (checked), both ends opened and checked.
//! let dir = File::open("/run/user/501/waaagh")?;
//! let fifo = kae_spectra_sys::create_fifo_in(&dir, "jobs-7", 0o600)?;
//! let tokens = fifo.waiting()?; // FIONREAD on the read-only end
//!
//! // The same FIFO, made by an earlier process that still holds it open.
//! let again = kae_spectra_sys::open_fifo_in(&dir, "jobs-7", 0o600)?;
//!
//! // On macOS, the listening socket launchd made for this job, if launchd started it.
//! match kae_spectra_sys::launch_activate_socket("Listeners") {
//!     Ok(fds) => drop(fds), // accept on these
//!     Err(e) if kae_spectra_sys::LaunchError::of(&e).is_some() => {} // bind the socket here
//!     Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {}   // not macOS
//!     Err(e) => return Err(e),
//! }
//! # drop((fifo, again, tokens));
//! # Ok(())
//! # }
//! ```

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
compile_error!("kae-spectra-sys is for macOS and Linux");

mod fifo;
mod launchd;
mod sys;

pub use fifo::{Fifo, create_fifo_in, mkfifo, open_fifo_in};
pub use launchd::{LaunchError, launch_activate_socket};
