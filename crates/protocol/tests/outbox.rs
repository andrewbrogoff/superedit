//! The outbox must never lose a message that matters, and never keep text that no longer does.

use proptest::prelude::*;
use protocol::{Outbox, Request, Snapshot, ToBackend};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

fn sync(path: &str, version: u64) -> ToBackend {
    ToBackend::Sync(Snapshot { path: path.into(), version, text: String::new() })
}

fn close(path: &str) -> ToBackend {
    ToBackend::Close { path: path.into() }
}

fn request(id: u64) -> ToBackend {
    ToBackend::Request { id, body: Request::ReadFile { path: "/a".into() } }
}

/// Takes out everything that is waiting.
fn drain(outbox: &Outbox) -> Vec<ToBackend> {
    // A marker shows where the waiting messages end, because `next` would wait for more.
    let marker = request(u64::MAX);
    outbox.push(marker.clone());
    std::iter::from_fn(|| outbox.next()).take_while(|message| *message != marker).collect()
}

#[test]
fn a_rename_between_two_texts_still_gets_the_first_text() {
    let outbox = Outbox::new();
    let sent = [sync("/a", 1), request(1), sync("/a", 2)];
    sent.iter().cloned().for_each(|message| outbox.push(message));
    assert_eq!(drain(&outbox), sent);
}

#[test]
fn a_document_closed_and_opened_again_is_not_mixed_up() {
    let outbox = Outbox::new();
    let sent = [sync("/a", 1), close("/a"), sync("/a", 1)];
    sent.iter().cloned().for_each(|message| outbox.push(message));
    assert_eq!(drain(&outbox), sent);
}

#[test]
fn a_stuck_backend_does_not_pile_up_copies_of_two_documents_edited_in_turn() {
    let outbox = Outbox::new();
    for version in 0..1000 {
        outbox.push(sync("/a", version));
        outbox.push(sync("/b", version));
    }
    assert_eq!(drain(&outbox), [sync("/a", 999), sync("/b", 999)]);
}

/// What the backend knows after some messages: the newest version of each open document, noted at each request and close.
fn seen_by_backend(messages: &[ToBackend]) -> Vec<(ToBackend, Vec<(String, u64)>)> {
    let mut open: Vec<(String, u64)> = Vec::new();
    let mut seen = Vec::new();
    for message in messages {
        match message {
            ToBackend::Sync(new) => {
                open.retain(|(path, _)| *path != new.path);
                open.push((new.path.clone(), new.version));
                continue;
            }
            ToBackend::Close { path } => open.retain(|(open_path, _)| open_path != path),
            ToBackend::Request { .. } | ToBackend::Cancel { .. } | ToBackend::Terminal { .. } => {}
        }
        open.sort();
        seen.push((message.clone(), open.clone()));
    }
    seen
}

proptest! {
    /// Dropping replaced text is invisible: the backend carries out the same requests with the same text.
    #[test]
    fn the_backend_cannot_tell_that_text_was_dropped(choices in prop::collection::vec((0..4_u8, 0..3_u8), 0..40)) {
        let mut sent: Vec<_> = choices.iter().zip(1..).map(|((kind, path), number)| {
            let path = format!("/{path}");
            match kind {
                0 => request(number),
                1 => close(&path),
                _ => sync(&path, number),
            }
        }).collect();
        // A last request, so that the text after the last one is compared too.
        sent.push(request(0));

        let outbox = Outbox::new();
        sent.iter().cloned().for_each(|message| outbox.push(message));
        let received = drain(&outbox);

        prop_assert_eq!(seen_by_backend(&received), seen_by_backend(&sent));
    }
}

#[test]
fn the_writer_thread_wakes_for_a_message_and_ends_when_the_outbox_closes() {
    let patience = Duration::from_secs(10);
    let outbox = Arc::new(Outbox::new());
    let (report, received) = mpsc::channel();
    let writer = Arc::clone(&outbox);
    thread::spawn(move || {
        while let Some(message) = writer.next() {
            report.send(Some(message)).unwrap();
        }
        report.send(None).unwrap();
    });
    // Nothing was pushed yet, so the writer is waiting, or about to.
    assert!(received.recv_timeout(Duration::from_millis(50)).is_err());
    outbox.push(sync("/a", 1));
    assert_eq!(received.recv_timeout(patience), Ok(Some(sync("/a", 1))));
    assert!(received.recv_timeout(Duration::from_millis(50)).is_err());
    outbox.close();
    assert_eq!(received.recv_timeout(patience), Ok(None));
}

#[test]
fn closing_drops_what_was_not_sent_and_what_comes_later() {
    let outbox = Outbox::new();
    outbox.push(sync("/a", 1));
    assert!(!outbox.is_closed());
    outbox.close();
    assert!(outbox.is_closed());
    outbox.push(request(1));
    assert_eq!(outbox.next(), None);
}
