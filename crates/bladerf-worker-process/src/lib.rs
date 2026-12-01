//! Process and I/O thread ownership for synchronous IPC clients.
//!
//! [`ChildGroup`] retains the child until its private process group has been
//! signaled and the leader reaped. [`IoWorker`] retains a timed-out thread so
//! the caller can retry completion after closing its input or terminating the
//! child. Protocol clients choose when to close their request channels and
//! which successful replies permit orderly shutdown.
//!
//! ```
//! use std::time::Duration;
//! use bladerf_worker_process::IoWorker;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut worker = IoWorker::spawn("pipe-reader", || {})?;
//! worker.finish(Duration::from_secs(1))?;
//! assert!(worker.is_joined());
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod child;
mod worker;

pub use child::ChildGroup;
pub use worker::{IoWorker, JoinError};
