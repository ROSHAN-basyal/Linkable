//! Widgets. What they show is decided in `view`, `pairing`, `reply` and `screen`.

pub mod app;
pub mod context;
mod files;
pub mod home;
mod pair_dialog;
mod phones;
mod recents;
mod reply_window;
pub mod rows;
pub mod sending;
mod slab;
mod status;
mod terminals;
pub mod window;

#[cfg(all(test, feature = "demo"))]
mod tests;
