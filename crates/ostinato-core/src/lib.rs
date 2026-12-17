//! Ostinato's core: the session model, the command bus every client shares, the mixer, and
//! analysis. No UI and no audio device here, so it runs anywhere, headless included.

pub mod analysis;
pub mod command;
pub mod mix;
pub mod model;
pub mod source;
pub mod studio;
pub mod wav;

pub use command::{Command, Origin};
pub use mix::{MixSnapshot, Target};
pub use model::{Id, Session};
pub use studio::{LogEntry, Studio, ViewState};

#[cfg(test)]
mod tests;
