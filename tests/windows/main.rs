//! Tests for Windows, against real files, programs and a registry of their own.
#![cfg(windows)]

#[path = "../common/mod.rs"]
mod common;

mod apps;
mod clean;
mod cli;
mod delete;
mod files;
mod leftovers;
mod lists;
mod old;
mod remove;
mod scan;
mod trash;
mod tui;
