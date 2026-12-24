# A tour of the code

This follows real actions through the program, one step at a time. It covers what exists today and grows with the program.

## The big picture

superedit is one program that will run as two processes:

- **The interface** draws the window and owns the text you type.
- **The backend** works with files, language servers, Git and debuggers. If it crashes, no text is lost, because it never held the only copy.

They talk through a pipe. The interface exists today, as an empty window. The document it will show, and the messages and pipe format for the
backend, are ready.

## Starting the program

1. [`main`](../crates/app/src/main.rs) reads the arguments and calls `ui::run`.
2. [`run`](../crates/ui/src/lib.rs) starts GPUI, the library that draws the interface, and opens one window. If there is no screen or no
   graphics driver, it prints the reason and ends.
3. GPUI asks the `Shell` view what to draw. For now that is a dark background.
4. Closing the window ends the program.

## Typing a character

The window does not show text yet. This is what happens inside a document, a [`Buffer`](../crates/text/src/buffer.rs), once it does.

1. The interface calls `Buffer::insert` with what was typed. It says whether this belongs to the same undo step as the last edit, because only
   the interface knows how much time passed.
2. `insert` makes one `Edit` for each caret. Enter becomes the line ending that the document already uses. If the document would grow past
   8 MiB, the edit is refused before the typed text is copied for each caret.
3. `commit` notes the text that will be replaced, and [`follow`](../crates/text/src/selection.rs) works out where each caret goes.
4. [`apply`](../crates/text/src/history.rs) changes the text, starting with the last edit so that the offsets of the others stay right.
5. The edit goes on the undo list as a `Step`. If it belongs to the last step, `join` first makes one change out of the two.
6. `insert` returns the `Change`, which is all that the recovery journal and the syntax colours need to know.

Undo takes the last `Step`, and [`invert`](../crates/text/src/history.rs) turns its change around: what was inserted is removed, and what was
removed is inserted. That is then applied like any other change, and returned like any other change.

An arrow key calls `Buffer::move_selections`, which asks [`destination`](../crates/text/src/motion.rs) where each caret goes.
Carets that meet become one, in [`normalize`](../crates/text/src/selection.rs).

## Sending a message to the backend

The backend does not exist yet. This is how the parts that are ready will be used.

1. The interface makes a [`ToBackend`](../crates/protocol/src/messages.rs) message, for example `Sync` with a document's newest text.
2. It puts the message in the [`Outbox`](../crates/protocol/src/outbox.rs) and carries on at once. If older text of the same document is still
   waiting there, the newer text takes its place, so a slow backend never faces a pile of outdated copies. If something else waits between the
   two, such as a rename, both are sent, because the rename is about the older text.
3. A separate thread takes messages out and calls [`write_frame`](../crates/protocol/src/frame.rs), which writes the length and then the message as JSON.
4. The backend calls `read_frame` to get the message back. Data that is cut off, malformed or too large gives an error.

Answers and news travel the other way as [`ToUi`](../crates/protocol/src/messages.rs) messages.
Language servers and debuggers use a slightly different format, in [`content_length`](../crates/protocol/src/content_length.rs).
