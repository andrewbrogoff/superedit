# A tour of the code

This follows real actions through the program, one step at a time. It covers what exists today and grows with the program.

## The big picture

superedit is one program that will run as two processes:

- **The interface** draws the window and owns the text you type.
- **The backend** works with files, language servers, Git and debuggers. If it crashes, no text is lost, because it never held the only copy.

They talk through a pipe. The interface exists today, as an empty window. The messages and the pipe format are ready for the backend.

## Starting the program

1. [`main`](../crates/app/src/main.rs) reads the arguments and calls `ui::run`.
2. [`run`](../crates/ui/src/lib.rs) starts GPUI, the library that draws the interface, and opens one window. If there is no screen or no
   graphics driver, it prints the reason and ends.
3. GPUI asks the `Shell` view what to draw. For now that is a dark background.
4. Closing the window ends the program.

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
