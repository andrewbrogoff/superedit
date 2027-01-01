//! A terminal in the window's process: everything but its place in the window. What programs print goes to a thread of its own, which keeps
//! the [`Screen`] and makes a [`Picture`] of it to draw. So the window does not wait,
//! however much is printed. Only a paste does, for at most `LONGEST_WAIT`.

mod screen;

pub use screen::{Colours, Cursor, CursorShape, Picture, Place, Run, Screen, Scroll, Style, TermMode, possible};

use futures::channel::{mpsc as signal, oneshot};
use protocol::{Outbox, TerminalAction, TerminalSize, ToBackend};
use std::mem::replace;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

/// One terminal, from its start until the user closes it. Dropping it ends its thread, but not its programs: that is `Stop`.
pub struct Terminal {
    orders: Sender<Order>,
    shared: Arc<Mutex<Shared>>,
    end: Option<End>,
}

/// Why nothing more comes from a terminal. Its last picture stays.
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    /// As the backend said with `TerminalEnded`.
    Exited {
        /// The exit code of the shell, if it had one.
        code: Option<i32>,
        /// What the user should know about it, or nothing.
        reason: String,
    },
    /// The backend is gone, so some of the output may be missing.
    BackendLost,
}

/// What the thread has to do, in this order.
enum Order {
    Print(Vec<u8>),
    Finish,
    /// Something in `Shared` is new.
    Look,
    /// Asks for the mode after all output so far.
    Mode(Sender<TermMode>),
    /// The user scrolls or selects.
    Do(Box<dyn FnOnce(&mut Screen) + Send>),
}

/// How long a paste may keep the window waiting. After that it is refused.
const LONGEST_WAIT: Duration = Duration::from_millis(200);

/// Of these, only the newest counts. Nobody holds the lock for longer than it takes to copy them.
struct Shared {
    size: TerminalSize,
    colours: Colours,
    has_focus: bool,
    mode: TermMode,
    picture: Arc<Picture>,
    /// Whether the window has taken the picture. Before that, another one would be made for nothing.
    is_taken: bool,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().expect("no code panics while holding this lock")
}

impl Terminal {
    /// Call this when `StartTerminal` is sent, with the number and the size in it. A signal arrives for each new picture. It ends with the terminal.
    pub fn new(id: u64, size: TerminalSize, colours: Colours, outbox: Arc<Outbox>) -> (Self, signal::Receiver<()>) {
        let (orders, receive) = channel();
        let (changed, signals) = signal::channel(0);
        let (picture, mode) = (Arc::default(), TermMode::default());
        let shared = Shared { size, colours, has_focus: false, mode, picture, is_taken: true };
        let shared = Arc::new(Mutex::new(shared));
        let worker = Worker { id, outbox, orders: receive, shared: Arc::clone(&shared), changed };
        thread::spawn(move || worker.run(size, colours));
        (Self { orders, shared, end: None }, signals)
    }

    /// Takes the bytes of a `TerminalOutput`. The thread confirms them once they are on the screen.
    pub fn print(&self, bytes: Vec<u8>) {
        self.order(Order::Print(bytes));
    }

    /// Nothing more will come. Only the first reason counts.
    pub fn finish(&mut self, end: End) {
        if self.end.is_none() {
            self.end = Some(end);
            self.order(Order::Finish);
        }
    }

    /// Why nothing more comes, or `None` while the terminal runs.
    pub fn end(&self) -> Option<&End> {
        self.end.as_ref()
    }

    /// Changes how much is seen. The thread tells the backend the newest size it finds, so it does not matter how often this is called.
    pub fn resize(&self, size: TerminalSize) {
        lock(&self.shared).size = size;
        self.order(Order::Look);
    }

    /// Programs can ask for the colours of the theme. Call this when they change.
    pub fn set_colours(&self, colours: Colours) {
        lock(&self.shared).colours = colours;
        self.order(Order::Look);
    }

    /// Says whether the keys go to this terminal.
    pub fn set_focus(&self, has_focus: bool) {
        if replace(&mut lock(&self.shared).has_focus, has_focus) != has_focus {
            self.order(Order::Look);
        }
    }

    /// What the program has asked for in all that the thread has read.
    pub fn mode(&self) -> TermMode {
        lock(&self.shared).mode
    }

    /// The same, once the thread has read all that has arrived until now. If a program holds back a picture that is not finished, and with it
    /// what it has asked for since, that is shown early.
    ///
    /// This waits for the thread, which nothing else does. The backend sends at most 256 KiB ahead, so it usually takes about a millisecond.
    /// `None` if it takes longer than anyone should wait, as after a resize or output that is slow to read on a busy machine.
    pub fn newest_mode(&self) -> Option<TermMode> {
        let (answer, mode) = channel();
        self.order(Order::Mode(answer));
        mode.recv_timeout(LONGEST_WAIT).ok()
    }

    /// The picture that was made last. Only taking it has the next one made, if something has changed. So take that of a hidden terminal
    /// once before it is drawn again, because it is from the time when it was hidden.
    pub fn picture(&self) -> Arc<Picture> {
        let mut shared = lock(&self.shared);
        if !shared.is_taken {
            shared.is_taken = true;
            self.order(Order::Look);
        }
        Arc::clone(&shared.picture)
    }

    /// Has the thread scroll or select something. The next picture shows it.
    pub fn change(&self, change: impl FnOnce(&mut Screen) + Send + 'static) {
        self.order(Order::Do(Box::new(change)));
    }

    /// The thread sends the selected text, or `None` if nothing is selected.
    pub fn selected_text(&self) -> oneshot::Receiver<Option<String>> {
        let (send, text) = oneshot::channel();
        self.change(|screen| drop(send.send(screen.selected_text())));
        text
    }

    fn order(&self, order: Order) {
        // The thread lives as long as this does.
        let _ = self.orders.send(order);
    }
}

struct Worker {
    id: u64,
    outbox: Arc<Outbox>,
    orders: Receiver<Order>,
    shared: Arc<Mutex<Shared>>,
    changed: signal::Sender<()>,
}

impl Worker {
    fn run(mut self, mut size: TerminalSize, colours: Colours) {
        let mut screen = Screen::new(size, colours);
        let mut through = 0;
        loop {
            self.show(&mut screen);
            let limit = screen.update_ends().map_or(Duration::MAX, |end| end.saturating_duration_since(Instant::now()));
            let order = match self.orders.recv_timeout(limit) {
                Ok(order) => order,
                Err(RecvTimeoutError::Timeout) => Order::Look,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if screen.update_ends().is_some_and(|end| end <= Instant::now()) {
                screen.end_update();
            }
            let wanted = {
                let shared = lock(&self.shared);
                screen.set_colours(shared.colours);
                possible(shared.size)
            };
            if wanted != size {
                size = wanted;
                screen.resize(size);
                self.tell(TerminalAction::Resize(size));
            }
            let before = through;
            match order {
                Order::Print(bytes) => {
                    screen.print(&bytes);
                    through += bytes.len() as u64;
                }
                Order::Finish => screen.finish(),
                Order::Look => {}
                Order::Do(change) => change(&mut screen),
                Order::Mode(answer) => {
                    screen.end_update();
                    let mode = screen.mode();
                    lock(&self.shared).mode = mode; // So a key that comes after the answer finds it too.
                    let _ = answer.send(mode); // Nobody listens if the time is up.
                }
            }
            {
                let mut shared = lock(&self.shared);
                screen.set_focus(shared.has_focus);
                shared.mode = screen.mode();
            }
            let answers = screen.take_answers();
            if !answers.is_empty() {
                self.tell(TerminalAction::Answer(answers));
            }
            if through > before {
                self.tell(TerminalAction::Parsed { through });
            }
        }
    }

    fn tell(&self, action: TerminalAction) {
        self.outbox.push(ToBackend::Terminal { id: self.id, action });
    }

    /// Makes a picture if the last one was taken and something has changed since.
    fn show(&mut self, screen: &mut Screen) {
        if lock(&self.shared).is_taken && screen.take_change() {
            let mut picture = Arc::new(screen.picture());
            let mut shared = lock(&self.shared);
            std::mem::swap(&mut shared.picture, &mut picture);
            shared.is_taken = false;
            drop(shared); // The old picture is freed after this.
            // If a signal waits already, the window will come anyway.
            let _ = self.changed.try_send(());
        }
    }
}
