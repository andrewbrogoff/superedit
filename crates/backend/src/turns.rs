//! Lets a switch to another branch, or the half of a pull that writes files, take turns with everything of ours that writes files into the open
//! folder. Here, both are called a switch, and so is undoing the changes of a file.
//!
//! Git looks only at its start whether a file would be lost. What we wrote after that, it could replace without a word.
//! So whoever writes waits for an earlier switch, and a switch waits for earlier writes. Another window is another process, and not covered.
//! So is the backend that makes a new project. There the window looks for a switch itself.

use std::sync::{Arc, Weak};
use std::thread;
use std::time::Duration;

/// Hands out the turns. What writes gets one when it is asked for, and a switch when Git begins with it.
#[derive(Default)]
pub struct Turns {
    writes: Vec<Weak<()>>,
    switches: Vec<Weak<()>>,
}

/// It is over when this is dropped.
pub struct Turn {
    earlier: Vec<Weak<()>>,
    _own: Arc<()>,
}

impl Turns {
    pub fn for_write(&mut self) -> Turn {
        next(&mut self.writes, &self.switches)
    }

    pub fn for_switch(&mut self) -> Turn {
        next(&mut self.switches, &self.writes)
    }
}

/// Only switches and writes wait for each other.
fn next(own_kind: &mut Vec<Weak<()>>, others: &[Weak<()>]) -> Turn {
    let own = Arc::new(());
    own_kind.retain(|turn| turn.strong_count() > 0);
    own_kind.push(Arc::downgrade(&own));
    Turn { earlier: others.to_vec(), _own: own }
}

impl Turn {
    /// Waits for what comes earlier, or until `is_stopped`.
    pub fn wait(&self, is_stopped: impl Fn() -> bool) {
        while self.earlier.iter().any(|turn| turn.strong_count() > 0) && !is_stopped() {
            thread::sleep(Duration::from_millis(10));
        }
    }
}
