//! `au-engine` – Kern-Ablauf von autounpacker.
//!
//! Überwacht Eingangsordner, erkennt Volume-Sets, wartet auf Stabilität und
//! Vollständigkeit, sucht Passwörter, entpackt (mit Hashing im Datenstrom)
//! und räumt anschließend auf. Plattformneutral und `tokio`-basiert;
//! blockierende Archivarbeit läuft in `spawn_blocking`.

#![deny(unsafe_code)]

pub mod api;
pub mod cleanup;
pub mod comment;
pub mod control;
pub mod engine;
pub mod log;
pub mod naming;
pub mod netio;
pub mod password;
pub mod pipeline;
pub mod postprocess;
pub mod ratelimit;
pub mod repair;
pub mod scan;
pub mod scheduler;
pub mod sink;
pub mod stability;
pub mod state;
pub mod stats;
pub mod watch;

pub use api::{
    CommandReply, EngineCommand, EngineSnapshot, GroupSnapshot, InputSnapshot, JobSnapshot,
    RateScope, RepairSnapshot, SessionStats, SetSnapshot,
};
pub use engine::{Engine, EngineError, EngineHandle, EngineOptions};
