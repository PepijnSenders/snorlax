//! `snorlax` — the binary.
//!
//! Elm-style: one [`app::AppState`], `update(AppEvent) -> Vec<AppCommand>`, `draw(&state)`.
//! Everything async lives behind [`bridge`]: tokio tasks own the postgres connection, the LLM
//! client and the history store, consume `AppCommand`s and emit `AppEvent`s over an mpsc channel
//! that crossterm's `EventStream` also feeds.

// Scaffold: every item below is reachable only from a `todo!()` body, so the binary looks entirely
// dead to rustc. Delete this once the loop is implemented.
#![allow(dead_code)]

mod app;
mod bridge;
mod cli;
mod keymap;
mod slash;
mod theme;
mod ui;
mod wiring;

use std::process::ExitCode;

fn main() -> ExitCode {
    match cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("snorlax: {err}");
            ExitCode::FAILURE
        }
    }
}
