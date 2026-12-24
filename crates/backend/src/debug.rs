//! Answers debugger requests. The debugger panel will connect the `dap` crate here; until then the answer says that it is missing.

use protocol::{DebugRequest, Failure, ToUi};
use std::sync::mpsc::{Receiver, SyncSender};

/// The whole life of the debugger's thread. It gets requests only for a folder the user trusts, and ends when `requests` does.
pub fn run(requests: Receiver<(u64, DebugRequest)>, send: SyncSender<ToUi>) {
    for (id, _request) in requests {
        let failure = Failure::Unsupported("superedit cannot debug yet".into());
        let _ = send.send(ToUi::Response { id, result: Err(failure) });
    }
}
