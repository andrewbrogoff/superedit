//! Tests of the whole window through GPUI's own test window, with real keys and clicks.
//!
//! Most use a [`fake`] backend, which does nothing until the test says so. The tests in `real` use the real one with real files.

mod buttons;
mod changes;
mod closing;
mod completion;
mod definition;
mod fake;
mod keys;
mod panel;
#[path = "../shared/picture.rs"]
mod picture;
mod problems;
mod questions;
mod random;
mod real;
mod recovery;
mod rename;
mod saving;
mod screen;
mod speed;
mod status;
mod themes;
mod title_bar;
mod tools;
mod tree;
