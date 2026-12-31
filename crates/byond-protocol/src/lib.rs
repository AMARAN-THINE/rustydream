//! BYOND wire protocol scaffolding.
//!
//! The BYOND client↔DreamDaemon protocol is undocumented. Ground truth so far:
//! - DreamDaemon RSTs the connection on any malformed first packet, so the
//!   client greeting has a strict expected shape (RE in progress).
//! - Old OpenDream (pre-Robust, commit 56c69578) implemented a BYOND-style
//!   protocol: u32-LE length prefix + u8 packet id + payload; strings are
//!   NUL-terminated ASCII; see ~/ss13re/protocol-ref for the extracted sources.
//! - A compiled test world lives in ~/ss13re/testworld (DreamDaemon on :51945).
//!
//! This crate provides the transport scaffolding; packet structs get filled in
//! as RE (Ghidra analysis of byondcore.dll) confirms formats.

pub mod account;
pub mod barred;
pub mod hub;
pub mod framing;
pub mod session;
pub mod view;
pub mod effects;
pub mod sound;
pub mod statpanel;
pub mod identity;
pub mod store;
pub mod text;
pub mod cipher;
pub mod grid;
pub mod handshake;
pub mod login;
pub mod postlogin;
pub mod datum;
pub mod rsc;
pub mod command;
pub mod ui;
pub mod driver;
