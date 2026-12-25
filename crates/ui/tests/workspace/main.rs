//! Tests of the whole window through GPUI's own test window, with real keys and clicks.
//!
//! Most use a [`fake`] backend, which does nothing until the test says so. The tests in `real` use the real one with real files, and those
//! in `languages` also real language servers.

mod bar;
mod buttons;
mod changed_files;
mod changes;
mod closing;
mod commit;
mod completion;
mod definition;
mod differences;
mod fake;
mod keyboard;
mod keys;
mod languages;
mod late;
mod marks;
mod panel;
#[path = "../shared/picture.rs"]
mod picture;
mod problems;
#[path = "../../../backend/tests/language/project.rs"]
mod project;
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
