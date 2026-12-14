//! ViceMP transport: sequencing, acks and reliable ordered events ([`Connection`]), NTP-style
//! clock sync ([`ClockSync`]), smoothed round trips ([`RttEstimator`]), snapshot interpolation
//! ([`InterpBuffer`]), snapshot delta
//! baselines ([`Baselines`] on the server, [`SnapshotHistory`] on the client) and rate limiting
//! ([`TokenBucket`]).
//!
//! Nothing here does I/O or reads a clock: callers pass times in microseconds and own their
//! sockets. That keeps every part deterministic under test and usable from the client's network
//! thread, the dedicated server and simulated clients alike. Much of it is ported from
//! ReVIvedMP's `revived-net` (see UPSTREAM.md).

mod bucket;
mod clock;
mod connection;
mod delta;
mod interp;
mod rtt;
mod seq;

pub use bucket::TokenBucket;
pub use clock::{ClockSync, Sample};
pub use connection::{Connection, MAX_QUEUED, QueueFull, Received, Stats};
pub use delta::{Baselines, HistoryStats, SnapshotHistory};
pub use interp::{DEFAULT_DELAY_US, DEFAULT_MAX_EXTRAPOLATION_US, InterpBuffer, SampleKind};
pub use rtt::RttEstimator;
pub use seq::{seq_diff, seq_newer};
pub use vicemp_protocol as protocol;
