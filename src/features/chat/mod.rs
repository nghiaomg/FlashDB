//! The chat mode: asking in plain words, with the model running SQL through cards.

pub mod commands;
#[cfg(test)]
mod live_tests;
pub mod outline;
pub mod prompt;
pub mod result;
pub mod session;
pub mod view;
