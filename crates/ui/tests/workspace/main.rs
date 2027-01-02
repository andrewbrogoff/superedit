//! Tests of the whole window through GPUI's own test window, with real keys and clicks.
//!
//! Most use a [`fake`] backend, which does nothing until the test says so. The tests in `real` use the real one with real files, and those
//! in `languages` and `debugging` also real language servers and debuggers.

mod bar;
mod branches;
mod breakpoints;
mod buttons;
mod changed_files;
mod changes;
mod clone;
mod closing;
mod command_list;
mod commit;
mod compare;
mod completion;
mod debugged_test;
mod debugging;
mod definition;
mod differences;
mod documentation;
mod ending;
mod environments;
mod fake;
mod find;
mod fixes;
mod folders;
mod format;
mod go_to;
mod history;
mod home;
mod indentation;
mod keyboard;
mod keys;
mod languages;
mod late;
mod marks;
#[cfg(target_os = "linux")]
mod memory;
mod new_project;
mod node_signs;
mod panel;
mod paused;
#[path = "../shared/picture.rs"]
mod picture;
mod place;
mod printout;
mod problems;
mod program_run;
#[path = "../../../backend/tests/language/project.rs"]
mod project;
mod push;
mod questions;
mod random;
mod read_only;
mod real;
mod recovery;
mod remote;
mod rename;
mod running;
mod saving;
mod screen;
mod scrollbar;
mod search;
mod slow_tools;
mod speed;
mod starting;
mod state_files;
mod status;
mod terminal_input;
mod terminal_mouse;
mod terminals;
mod test_results;
mod test_run;
mod test_signs;
mod text_size;
mod themes;
mod title_bar;
mod tools;
mod trash;
mod tree;
mod trust_back;
mod undo;
mod uses;
mod worktrees;
mod wrap;
