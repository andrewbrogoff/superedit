//! Lets a switch to another branch take turns with everything of ours that writes files into the open folder.
//!
//! Git looks only at its start whether a file would be lost. What we wrote after that, it could replace without a word.
//! So whoever writes waits for an earlier switch, and a switch waits for earlier writes. Another window is another process, and not covered.

use std::sync::{Arc, Weak};
use std::thread;
use std::time::Duration;

/// Hands out the turns. The order is that of the requests, whichever thread gets to work first.
#[derive(Default)]
pub struct Turns {
    writes: Vec<Weak<()>>,
    switch: Weak<()>,
}

/// It is over when this is dropped.
pub struct Turn {
    earlier: Vec<Weak<()>>,
    _own: Arc<()>,
}

impl Turns {
    pub fn for_write(&mut self) -> Turn {
        let own = Arc::new(());
        self.writes.retain(|write| write.strong_count() > 0);
        self.writes.push(Arc::downgrade(&own));
        Turn { earlier: vec![self.switch.clone()], _own: own }
    }

    pub fn for_switch(&mut self) -> Turn {
        let own = Arc::new(());
        self.switch = Arc::downgrade(&own);
        // An earlier switch is over when this one begins, because one thread does both.
        Turn { earlier: self.writes.clone(), _own: own }
    }
}

impl Turn {
    /// Waits for what comes earlier, or until `is_stopped`.
    pub fn wait(&self, is_stopped: impl Fn() -> bool) {
        while self.earlier.iter().any(|turn| turn.strong_count() > 0) && !is_stopped() {
            thread::sleep(Duration::from_millis(10));
        }
    }
}
