//! `au-core` – Fundament von autounpacker.
//!
//! Enthält plattformneutrale Domänentypen, Konfiguration, Ausschlussregeln,
//! Hash-Typen, Pfad-Utilities und Events. Das Crate hängt von keinem anderen
//! Workspace-Crate ab. Plattformspezifischer Code lebt ausschließlich in
//! `platform` (Windows-FFI mit Unix-Fallback).

#![deny(unsafe_code)]

pub mod config;
pub mod events;
pub mod hash;
pub mod ids;
pub mod model;
pub mod pathenc;
pub mod paths;
pub mod platform;
pub mod rules;
pub mod userpath;
