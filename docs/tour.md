# A tour of the code

This follows real actions through the program, one step at a time. It covers what exists today and grows with the program.

## The big picture

superedit is one program that runs as two processes:

- **The interface** draws the window and owns the text you type.
- **The backend** works with files, language servers, Git and debuggers. If it crashes, no text is lost, because it never held the only copy.

They talk through two pipes, one for each direction. The interface does everything with files through them.

## Starting the program

1. [`main`](../crates/app/src/main.rs) reads the arguments. On Linux, `restart_with_memory_setting` starts the same process again with a
   setting for how memory is shared out. This happens before it can ask another window to open anything.
   [`startup`](../crates/app/src/startup.rs) finds the state folder and checks the file or folder. If another window takes the request,
   the command ends. Otherwise `main` calls `ui::run`. A bad argument gives the reason in the terminal.
   On Windows, [`superedit.manifest`](../crates/app/windows/superedit.manifest) keeps a terminal from opening too. That needs Windows 11 24H2
   or newer. After a start from Explorer nobody would see the reason, so `tell_without_window` opens a terminal for it.
2. [`run`](../crates/ui/src/lib.rs) starts GPUI, the library that draws the interface, and opens one window. `window_options` in
   [`place`](../crates/ui/src/place.rs) chooses the last screen if it is still there, otherwise the main one.
   [`bounds`](../crates/ui/src/place/bounds.rs) checks the saved size and position. Without a usable place, the window opens
   in the middle of the chosen screen. Wayland names no main screen and chooses the place by itself.
   If there is no screen or no graphics driver, it prints the reason and ends.
3. The window holds one [`Workspace`](../crates/ui/src/workspace.rs). `open_folder` brings back unsaved text of an earlier crash, starts a
   backend, and asks once whether the user trusts the folder. Before that, `ask_for_trust` in [`trust`](../crates/ui/src/trust.rs) has another thread look whether they trust all working copies of its repository.
   `repository_of` in [`working_copy`](../crates/ui/src/working_copy.rs) finds the repository, and only if that names the folder too. After two seconds without an answer, the question comes without the box for the other worktrees. Without a folder, `open_last_folder` takes the one that was open last, and
   asks for one if that is gone. `bring_back` opens the tabs of the last time, the one in front first. Before the first of them is shown,
   each window locks a small file for the folder and writes "opening". It clears its own mark when all the tabs are there in colour.
   A start that finds a mark without a lock leaves the tabs closed, because one of them may have ended the program.
4. GPUI asks the views what to draw, now and after each change. [`tabs`](../crates/ui/src/tabs.rs) puts the parts together: the
   [`bar`](../crates/ui/src/bar.rs) with the folder and the branch, the [`panel`](../crates/ui/src/panel.rs) with the [`tree`](../crates/ui/src/tree.rs)
   or the [`changes`](../crates/ui/src/changes.rs), the tabs, the [`Editor`](../crates/ui/src/editor.rs) in front,
   the list of [`problems`](../crates/ui/src/problems.rs) below them, the lines of [`notice`](../crates/ui/src/notice.rs), and the bar of [`status`](../crates/ui/src/status.rs).
   All buttons are made in [`button`](../crates/ui/src/button.rs), and the icons are drawn in [`icon`](../crates/ui/src/icon.rs).
   Where the system draws no title bar, such as GNOME on Wayland, [`title_bar`](../crates/ui/src/title_bar.rs) adds a row for it on top,
   except in full screen.
5. Closing the window ends the program, but first the user is asked about unsaved text. Then `Workspace::finish` closes the outbox of
   the backend, which asks it to end, and waits up to five seconds until the journals and what the state folder should keep are written.
   What the next start finds again is among that. While the window is open, `keep_place` hands it over every two
   seconds. `OnDisk`, on the thread that writes, compares it with what it has written last.
   Last, `finish_cleanup` waits until each backend has ended or has been killed. On macOS the program ends before that, and the backend cleans up by itself.

## Handing a file to an open window

1. For `superedit src/main.rs:12:5`, `window_to_open` first looks for the whole name. Only if it is absent does
   [`file_place`](../crates/protocol/src/lib.rs) take numbers off the end. The caller follows links to find the window.
   Both a first launch and a later request use `OpenFile::in_window` to keep the spelling in the tree, so a link has the same tab either way.
   A link that leads outside the folder opens with its target.
   Windows and macOS can accept several spellings. `disk_spelling` uses the names in the directory listings.
2. [`running::send`](../crates/ui/src/running.rs) looks in the state folder under `windows`. Each window has a directory with
   a random name. Starts take turns on `windows.lock` and clear unfinished starts. A window locks `lock`, writes its path
   to `folder.new`, closes it and renames it to `folder`. Only then can a caller find the window. It chooses the deepest open folder containing the
   file, or an exact match for a folder argument. The caller holds a shared lock on `folder` so that cleaning up a dead
   window cannot remove the request while the caller waits.
3. The caller writes a small file and renames it into place. One thread looks every 500 ms and wakes the window only for requests.
   The window [checks each path](../crates/ui/src/running/check.rs) against its own folder, including where links lead.
   For a new file, it checks the parent directory. It takes a request only if it can lock the file and delete it by name.
   It leaves invalid requests alone while a caller waits. After 1.5 seconds the caller tries the same lock and deletion.
   If the lock is busy or access is denied, the caller retries for up to 465 ms before reporting the error.
   If the caller wins it checks the path again before opening its own window. If the window dies after
   taking a request and before showing the tab, ask again.
4. During a quit question, a check of running programs for quit or a save before quit, requests stay with their senders.
   Starting to quit also revokes a poll already in progress. The worker checks that permission under the request lock.
   Other questions keep the keyboard. The window checks the waiting paths again when the question closes.
   While the user types, `open_requested` puts the caret in the background tab without moving the keyboard.
   For a file still being read, `show_file` takes the requested place from `requested_carets`, even if the debugger asked for the same file.
   A missing file in an existing folder gets an unsaved tab.
   No request can answer a question, give trust or save a document.
5. With no window to take a file, [`folder_for_file`](../crates/ui/src/place.rs) chooses its deepest recent folder,
   then the nearest ancestor with a `.git` file or directory, then its own parent. On Windows, the name used for a junction
   or mapped drive keeps its trust and journals. A file link or a path outside that folder uses the target to choose the folder.

## Opening another folder

1. A click on the folder's name in the [`bar`](../crates/ui/src/bar.rs), or its key, calls `recent_folders` in [`folders`](../crates/ui/src/folders.rs).
   It opens the box of [`picker`](../crates/ui/src/picker.rs) with "Open folder…", "New project…", "Clone…" and "Close project" at once. `recent` in `place` reads `folders.json` on another thread.
   Then `look_at` starts a thread for each folder, where [`working_copy`](../crates/ui/src/working_copy.rs) reads the start of `.git`, `HEAD` and `commondir`, if they are files.
   Each answer goes into its line as it comes, so a folder that never answers only stays without a branch. While it has not answered, a list that is opened again
   waits for the same thread. `show_folders` puts the working copies of a repository together.
2. Enter or a click calls `take_folder`, and that `go_to_folder`: another thread looks whether the chosen folder can be read and where it really is. If another window has it,
   `running::send` brings that one to the front, as for the command line. If a folder is open when the answer comes, it counts only if the user has not gone on meanwhile. The dialog of the
   system leads there too, through `choose_folder`.
   Then `take_found` does nothing for the open folder. A window without a folder goes on with `open_after_writes`. With Shift, `take_found` calls what the program gave as `NewWindow`:
   `new_window` in [`connection`](../crates/app/src/connection.rs) starts the program once more. The key that takes a folder off the list calls `forget_folder`,
   and `forget` in `place` takes only that folder out of the file.
3. Otherwise `take_found` calls `end_for`, which notes the folder in `next` and asks with `may_leave`, which is all of `may_close` but its first line. Wherever the questions end with a yes,
   `leave` is called. With nothing in `next`, it removes the window. Otherwise it takes an open question away, closes the way to the backend, hands the place of the folder
   to the thread that writes, and puts a new `Workspace` in the window with `replace_root`. It does not wait for the disk, and `finish` does not run for this view.
   The new one gets the thread that writes, so that its own `finish` waits for the last writes of the old folder, and the sizes of the window and its panels,
   which may not be on the disk yet.
   The new one says "Opening…" in `open_after_writes` until that thread has done all of it, or for five seconds at most, and then opens the folder. So a folder that comes back
   at once has its tabs and its answer about trust.
   The task of the old view that hears the backend can still be at work, and must not start the backend again at its end, so it looks whether the outbox is still there.

## Taking trust back

1. `take_folder` in [`folders`](../crates/ui/src/folders.rs) calls `ask_to_stop_trusting` in [`trust`](../crates/ui/src/trust.rs). After a yes, `set_trust` notes the answer in `Unwritten` and gives
   it to the thread that writes. For all worktrees, that thread looks for them with `copies_of`, and those with a yes of their own get a "no" in the same change of the file. Until the disk has it, `Unwritten` counts more than the disk. `leave` hands it to the next view. `keeps_no` holds up a window that closes, before the question about unsaved text, so that whoever keeps the window open there has given up no text.
2. `end_trust` in [`backend`](../crates/ui/src/backend.rs) takes away what the tools have shown, tells the old backend to stop Git and that the trust is gone, and starts another one.
   The old one begins with nothing more that needs trust: `still_trusted` in [`lib.rs`](../crates/backend/src/lib.rs) is asked when waiting work begins. Only answers to saves, files that are created or moved, and a commit or a switch of the branch are still taken from it, also if the new one ends meanwhile (`last_before`). `end_backend` waits for them for at most seven seconds and closes the way to it.
   Then the guard in [`connection`](../crates/app/src/connection.rs) ends it with all it has started. A save that got no answer goes to the new one.
3. `watch_trust` looks at the disk every two seconds while the folder is trusted, unless `Unwritten` has a newer answer of this window, and calls `end_trust` if another window has said no to the folder, or to the repository if only that is trusted.

## Home, a window without a folder

1. `open_last_folder` in [`place`](../crates/ui/src/place.rs) reads the newest folder from `folders.json`, and `is_closed` from `window.json`. On another thread it looks whether the folder can be read, and
   `has_window` in [`running`](../crates/ui/src/running.rs) whether another window has it, without asking that one for anything. If all is well, the folder opens. In every other case `go_home` in
   [`home`](../crates/ui/src/home.rs) shows Home. It does so too while the folder has not answered after `HOME_COMES`. From then on `user_acted` clears `looking_for`, and a late answer does nothing.
   A folder that the user chooses there is in `opening` until `go_to_folder` has its answer, and no key clears that.
2. Home is the same box as in "Opening another folder", opened by `open_folders` for `Purpose::Home`. So `show_folders`, `take_folder` and `forget_folder` do their work for both. The `Picker` is then a part of the
   window and does not float. It has a place of its own in the `Workspace`, `home`, so another box can open above it. It stays open until `show_folder` or `open_after_writes` calls `leave_home`.
3. "Close project" in the list calls `close_project`. It goes the way of another folder, through `end_for`, `may_leave` and `leave`, with `Next::Home` in place of a folder. The new `Workspace` has `is_closed` written by
   `note_closed`, and its list waits for what the old folder still had to write. The first write of a folder that opens takes the flag back. `write_frame` keeps it as it is on the disk, because other windows write the same file.

## Making a new project

1. The button on Home and the line "New project…" in the list call `ask_for_project` in [`new_project`](../crates/ui/src/new_project.rs). While its box is open, the window has the keys of `NEW_PROJECT` in place of its
   own, and `go_round` keeps Tab inside. `project_name` in [`protocol`](../crates/protocol/src/lib.rs) says whether the typed name is one name and not a path, and the backend asks it again.
2. Create calls `create_project`, and `make` does the steps one after the other. On another thread, `find_place` finds the real path and looks that nothing is there. Then `forget` takes the answers about trust
   and the chosen tools for that path and all below it out of their files, because an earlier folder may have had that path. If that fails, nothing is made.
3. `ask_to_create` starts a backend of its own with the same `connect` as for a folder, and sends one `CreateProject`. Dropping `Making` ends that backend, whether it was done, given up, or went with the window.
   That backend cannot take turns with a switch of the branch, so nothing is made while this window runs one: the working copy can be larger than the open folder.
4. `create` in the backend's [`new_project`](../crates/backend/src/new_project.rs) makes the folder, which fails if anything is there, and the starter files. Then `init` in [`commit`](../crates/git/src/commit.rs) runs
   `git init` in a `Group`, because a template of the user can bring hooks. `StopGit` ends it as it ends a commit. Without Git, the project is whole all the same, and the answer says why it has no repository.
   No folder is open in this backend, so nobody is asked for trust, and no file of the project runs.
5. For Python, `make` in [`new_environment`](../crates/backend/src/new_environment.rs) then makes `.venv` with the first Python on `PATH`, and adds pip and pytest with the Python in it. Each step goes through the `run` of `git init`, so `StopGit`
   ends it and each one after it. They start with `-I` and at the root of the disk, so nothing in or around the project has a say. Until all is done, the file `UNFINISHED` lies in `.venv`, and `python_at` in
   [`environment`](../crates/backend/src/environment.rs) calls such an environment broken. What fails is removed: the whole environment, or only what pip had put there. `what_helps` turns the usual reasons into advice.
   The window hears `MakingEnvironment` and `AddingPytest`, and `choose_environment` keeps the new one in `environments.json` before the project opens, because a `VIRTUAL_ENV` from the start of superedit would win otherwise.
6. `project_was_made` goes the way of another folder, with `Next::Project`. `open_made` gives the main file to `open_at`, which opens it once the question about trust has an answer, as for a file from the command line.
   `opens_new` has that question asked, whatever the disk says: another window can have answered its own about the earlier folder meanwhile.

## Cloning a repository

1. `ask_for_clone` in [`clone`](../crates/ui/src/clone.rs) opens the box of a new project with a `Source`, the address. `follow_address` takes the name from it. `clone_address` in
   [`protocol`](../crates/protocol/src/clone.rs) says which addresses are taken, and the backend asks it again, because Git would run a program for some others.
2. "Clone" goes the way of "Create" up to the backend of its own, which gets one `Clone`. `download` in the backend's [`clone`](../crates/backend/src/clone.rs) makes a private folder beside the place.
3. `clone` in [`git`](../crates/git/src/clone.rs) runs Git there as for a fetch, without questions and with its advice. `run_heard` in [`commit`](../crates/git/src/commit.rs) gives the end of what Git prints to `progress`, which makes an
   event `Cloning` of it. `StopGit` and a window that closes kill Git at once, and `download` removes the private folder if it is still the same one.
4. `rename_folder` in [`names`](../crates/backend/src/names.rs) gives the clone its name in one step that replaces nothing. If that fails, the answer says where the clone is, the box keeps that in `finished`, and the next `Clone` only moves it.
5. `project_was_made` opens it like a new project, and the question about trust comes.

## Opening a file

1. A double click on a file in the [`tree`](../crates/ui/src/tree.rs) calls `open_file`, and so does Enter. A single click only selects it.
   If the file has a tab, that is shown. Otherwise `read_for_tab` uses a pending read or asks for one with `ReadFile`.
   A read for the debugger can serve both. If the program runs on, the user still gets the tab.
2. The answer arrives in `receive` in [`backend`](../crates/ui/src/backend.rs), and `answered` finds the note. An answer for a tab that was closed
   meanwhile is dropped here.
3. `show_file` makes a [`Document`](../crates/ui/src/document.rs) with the text and the stamp of the file, and an `Editor` that shows it.
   The user may have gone on meanwhile, and what they type must not end up in this file. So it comes to the front and gets the keyboard only
   if `wanted` still names it. Every key and click clears that, and so do typed text and a question, but not Ctrl, Alt or Shift alone, or a drag of
   the edge of the panel or of the window. Otherwise its tab waits behind the others.
4. If the file cannot be opened, a line at the bottom of the window says why. [`read_file`](../crates/backend/src/files.rs) refuses what is not text in UTF-8.
5. Of a file larger than 8 MiB, `read_file` sends the first 8 MiB as `Start`. Then the `Document` has a reason in `read_only`, which a line at the bottom shows.
   `Document::edit` refuses every change, and the `Editor` has the reason shown at the caret, with `say_if_read_only`. Language servers do not get
   this text. If an open file grows that large, its tab becomes such a one, unless it has unsaved text. That is a conflict, and both texts stay as they are.
   When the file is small enough again, its text can be changed again. Undo does not go back past that, see `Buffer::forget_history`.

## Finding a file in the tree

1. `follow_front` in [`tree`](../crates/ui/src/tree.rs) runs before each drawing, as `note_front` does. If another file has come to the front,
   `reveal` chooses it and lists the closed folders around it. Nothing else calls for that, so a folder that the user closes stays closed.
   While the tree or its field for a name has the keyboard, it waits until the user leaves.
2. `type_letter` goes to the next row whose name begins with the letters that came quickly one after another.
3. With each list of a folder, `folder_changed` also asks which names Git ignores. `ignored` in [`walk`](../crates/backend/src/walk.rs) says so. It is
   the walk of "go to file" from the open folder on, but only as far as this folder, so both always agree. It has a thread of its own, so
   neither the list nor a save waits for it. `add_rows` passes the colour on to what is inside such a folder. A change of a `.gitignore` asks again for the folders below it. Changes of Git's other files with rules show when
   the window gets the keyboard back. Git itself is not asked, so a file that it tracks against the rules is faint too.

## Creating and renaming files

1. In Files, [`file_commands`](../crates/ui/src/file_commands.rs) puts a field above the list so scrolling cannot take the keyboard away.
   Both processes check that the path stays in the project. On Windows they also check for reserved names. The thread that saves, with
   [`names`](../crates/backend/src/names.rs), refuses to go through a link. It can rename the link itself.
   A relative link must stay in its folder. Before moving a folder, it checks each part of the path below it for every
   open file and every file still opening. `Asked::opening_path` counts both ordinary reads for a tab and source reads for the debugger.
   A link can lead out and back through the old folder name, so even one that ends inside
   stops the move. If any part cannot be checked, the move also stops. Closing the tab lets the link move with the folder.
   Neither command needs trust.
2. `try_move` waits for files being created under the old name and for earlier saves, even if their tabs have closed.
   Further saves wait for the answer. Opening a new tab at either name has to wait too. On success `moved` gives
   every affected tab and its journal the new name, closes the old name for language servers and sends the text again.
   Recent files, the way back and breakpoints forget any earlier file at the destination before following the move.
   The debugger updates the last program, the last built program and the paths behind any open prompts. A rename during the
   check of a built program's timestamp or a Rust test makes the window repeat the check with the new paths.
   A pending move to the trash also delays startup until the backend answers, even if it refuses the move.
3. Before moving, the backend sends the volume and file number in `Moving`. After a disconnect, `check_move` asks the next
   backend to check both names. Only if the old spelling is gone, the new one is listed and the numbers match do the tabs and journals follow.
   A second hard link has the same numbers. The window never resends the rename after a disconnect.
4. A change of case on a disk that treats both names as one is checked against the listing and stays in the same folder. On Windows, `FindFirstFile` checks
   the stored name first because `MoveFileEx` alone can remove the source when the destination is another hard link to it.
   The backend holds readable handles to the folders above each name without sharing delete access, so they cannot be renamed while it checks them.
   If Windows denies access or reports a sharing violation, it retries for up to a second. Before retrying, it checks the source identity, open files and destination again.
   On Unix, a move needs an exclusive rename from the disk. If the disk does not support one, the backend refuses the move without creating a destination entry.
5. The trash is a move without a new name: it waits, and others wait for it, as for a rename. `ask_to_trash` first asks the backend what is at
   the path, and only then the user, unless they have gone on. If something else is there after the answer, it stays. A save changes what is
   there, so the backend looks on the thread that saves. `trashed` closes the tabs without unsaved text. The others notice that
   their file is gone, as when another program deletes it. After a disconnect, `check_move` only asks what is at the path now. Tabs close
   if there is nothing, and stay if that cannot be told.
6. [`trash`](../crates/backend/src/trash.rs) never copies or deletes. On Linux it renames into the trash of the same disk: the user's own, or
   else one at the top of that disk. The top is where the disk is mounted, because desktops look for a trash only there. So a project that is
   mounted itself can have a `.Trash-1000`, with the number of the user. The user's trash folder must belong to that user and grant no
   permissions to the group or others. Moving a file out of a private project could otherwise let other users read it. If no private,
   writable trash is available, the file stays in place and a line says why. The backend leaves existing permissions alone.
   A folder with a mount inside stays, because emptying the trash would delete the contents of the mount too.
   [`mounts`](../crates/backend/src/trash/mounts.rs) reads the records from `/proc/self/mountinfo` and compares paths within each
   file system. That catches a mount visible only under another name for the same folder. Before the rename, the backend writes
   the note that says where the file was and reserves its name.
   If the rename fails, the note goes away again. Windows and macOS do it themselves, and refuse too.
7. A name that is not Unicode is shown with replacement marks, and another file can really have that name. So `exact` in
   [`files`](../crates/backend/src/files.rs) refuses to open, rename or move anything by such a name.

## Starting the backend

`start_backend` in [`backend`](../crates/ui/src/backend.rs) calls `connect` when a folder is opened, and again when a backend has ended, up to a limit.

1. [`connect`](../crates/app/src/connection.rs) starts superedit a second time, with `--backend`. The new process is cut off from our terminal, and is
   the first of its own group of programs. On Windows it gets a "job", which holds everything it will ever start.
2. In the new process, `main` calls [`run_backend`](../crates/app/src/cleanup.rs), and that calls `backend::run`. "Inside the backend" below goes on from here.
3. `connect` starts three threads. One writes what the interface puts into the `Outbox`, and one reads what the backend says. The third, `Guard`,
   waits for the end. If the backend was asked to end and has not done so after four seconds, `Guard` kills it.
   The last two seconds of that wait also serve to end terminal jobs if the backend is frozen.
4. The interface gets a `Link`: the outbox, and the backend's messages. If it does not take them, the reading thread waits, then the pipe is full, and
   then the backend waits. So nothing piles up.

## When one of the two processes dies

If it is the backend:

1. The system closes its pipes. Its tools see their input end, and most of them end too.
2. `read_messages` in [`connection`](../crates/app/src/connection.rs) reaches the end, so the interface's messages end. The interface can start a new backend at once.
   If something keeps it from the end, `Guard` still notices, because it asks the system four times a second whether the backend is alive.
3. `Guard` kills the group of the debugged program or of the tests at once, if there is one, and the groups of commits and tool checks. Both processes learn their
   numbers from the news that passes through them, in `Groups::note`. The same list holds whole terminal sessions, described below. The other tools
   get two seconds. Then `Guard` kills what is left of the backend's own group.
4. If the user closes the window during that time, `main` waits for it in `finish_cleanup`.
5. On Windows, `Guard` ends the whole job at once.

If it is the interface, the backend's input ends. `backend::run` finishes its work and returns, and `run_backend` kills the same groups, which
includes itself. On Windows the system does this when it closes the job of the dead interface.

[`cleanup`](../crates/app/src/cleanup.rs) says what can still escape.

## Answering an agent

A host such as T3 Code starts `superedit mcp` in the agent's working folder, or passes that folder as the next argument.
On Linux, if the window uses a custom `XDG_STATE_HOME`, set it in the host's environment for this command too.
Some hosts drop it. Without the same state folder the agent cannot see the same trust decisions and tool choices.
Diagnostics can quote source text, including secrets, and the host may send them on.

1. [`serve_agent`](../crates/app/src/mcp.rs) opens no window. It keeps a handle to the original folder.
   `read_messages` takes one line at a time from standard input, answers simple requests and queues tool calls in order.
   Cancellation removes a call, including one already waiting for a server. Only protocol messages go to standard output.
2. [`Agent`](../crates/app/src/agent.rs) checks [trust](../crates/ui/src/trust.rs) and the folder's identity before each call,
   every two seconds while running tools and before returning results. Without trust every tool gives the same advice.
   `folder` names the folder. Only `problems` needs one of four file locks shared by all this user's agent processes.
3. `connect_for` starts a private backend with the window's environment choices and no local history.
   [`ReadSource`](../crates/backend/src/agent.rs) checks the relative path, the working copy and Git's ignore rules.
   Outside a repository it uses the same global ignore file as the file picker. A nearer `.gitignore` can make an exception.
   A missing file and an ignored one get the same refusal. Tracked files still count if they match an ignore rule.
   It accepts whole UTF-8 sources up to 8 MiB. The agent sends that saved text as a `Sync` and waits for each language server.
   Before passing it on, [`Server`](../crates/backend/src/language/server.rs) checks the folder for changes the watcher
   has yet to report, including edits to imports. The same check runs on every retry. If nothing changed, the server
   can finish the previous check. While the document is open, a server refresh or a change on disk that triggers
   a new check sends `Rechecking`. This withdraws that server's report, even a partial one, and expires any remaining pages.
   Reports from servers that did not request or start a new check still count.
   If the check was interrupted, the agent still sees problems already reported for this version,
   with a note that the check was incomplete.
   Rust compiler errors often arrive later without a version, so the answer advises running `cargo check`.
   ZLS 0.17.1 gives no version at all, so Zig is reported as unchecked.
   For JavaScript, the answer includes the same limit on type checks as the Problems panel.
4. The backend reads the file again. A different stamp gets one retry. A refused file leaves the servers running.
   Large answers continue with a cursor tied to the whole report. A changed file or a replaced report starts a new check.
   After 30 seconds a slow check stays open for the next call.
   The backend closes the document when done or switching files.
5. After ten minutes without a tool call, loss of trust, replacement of the folder or the end of input,
   `finish_cleanup` stops the backend and its tools before the lock is released.

## Pressing a shortcut

1. GPUI looks the key up in the tables of [`keys`](../crates/ui/src/keys.rs), which differ between a Mac and the other systems. It finds an action,
   such as `NextTab`, and gives it to the element that has the keyboard, or else to one around it. The outermost one is the `Workspace`.
2. So something in the window must always have the keyboard. `focus_document` in [`tabs`](../crates/ui/src/tabs.rs) gives it to the document in front.
   If there is none, the tree gets it, and if that is hidden too, the `Workspace` itself. A question keeps the keyboard until it is answered, and then gives it back.
   An answer that comes late moves the keyboard only if the user still waits for it, or if it needs a decision. When a tab closes after its save
   has ended, the keyboard moves only if it was in that tab.
3. Alt+1, or Cmd+1 on a Mac, calls `files_panel` in [`tree`](../crates/ui/src/tree.rs). It shows the tree and gives it the keyboard. If the tree has that already,
   it is hidden, and `focus_document` decides who is next.
4. To add carets, the user presses Ctrl, or Option on a Mac, presses it again and holds it, and then presses Up or Down. GPUI knows such rows of keys: `ctrl ctrl-up`
   leads to `add_caret_above` in [`editor`](../crates/ui/src/editor.rs). From then on the editor also has the name `AddingCarets`, for which Ctrl+Up
   (Option+Up on a Mac) does the same, as long as that key is held. `stop_adding_carets` takes the name away when the key is let go, or when
   the editor or the window loses the keyboard.
5. The list of all commands comes from the table in [`command_list`](../crates/ui/src/command_list.rs): a name, an action and what that needs.
   `show_commands` asks the tables of keys for the key that works where the keyboard was, and `why_not` for the reason if the command cannot be done now.
   Until then, `keyboard` says that the place from before still has the keyboard, so nothing there closes. Enter calls `take_command`. It gives the keyboard back and sends the action, so from there on everything is as after the key.
   On a Mac, `fill_menu_bar` gives the same table to the system. An action that has a key but no name in the table makes a test fail.

## Typing a character

1. The system gives the typed text to `replace_text_in_range` in [`input`](../crates/ui/src/input.rs). Keys that type nothing, such as arrows,
   take another way: [`keys`](../crates/ui/src/keys.rs) lists what each one does.
2. `Editor::type_sign` in [`typing`](../crates/ui/src/typing.rs) looks whether it is a bracket or a quote. If so, it reads the code near the caret
   again, decides what comes with the sign, and calls `Buffer::type_sign`. All other text goes on to `Editor::type_text`, which calls
   `Buffer::insert`. It says whether this belongs to the same undo step as the last edit, because only the interface knows how much time passed. From
   here on, the text is the business of [`Buffer`](../crates/text/src/buffer.rs).
3. `insert` makes one `Edit` for each caret. Enter becomes the line ending that the document already uses. If the document would grow past
   8 MiB, the edit is refused before the typed text is copied for each caret.
4. `commit` notes the text that will be replaced, and [`follow`](../crates/text/src/selection.rs) works out where each caret goes.
5. [`apply`](../crates/text/src/history.rs) changes the text, starting with the last edit so that the offsets of the others stay right.
6. The edit goes on the undo list as a `Step`. If it belongs to the last step, `join` first makes one change out of the two.
7. `insert` returns the `Change`. All this happened inside [`Document::edit`](../crates/ui/src/document.rs), the only way to change a text, which now
   gives a copy of the `Change` to the journal. A thread writes it, so typing goes on even if the disk is stuck. While the disk
   works, that usually takes less than a millisecond, and then the text survives if superedit dies. If it takes long, a line in the window says so.
   A power cut can still take the last second or so.
8. `Editor::changed` passes the `Change` on to the syntax colours, and asks GPUI for a new drawing.
9. The `Workspace` hears of it too. When nothing was typed for 50 ms, `sync_now` sends the whole text to the backend.

Undo takes the last `Step`, and [`invert`](../crates/text/src/history.rs) turns its change around: what was inserted is removed, and what was
removed is inserted. That is then applied like any other change, and returned like any other change.

An arrow key calls `Buffer::move_selections`, which asks [`destination`](../crates/text/src/motion.rs) where each caret goes.
Carets that meet become one, in [`normalize`](../crates/text/src/selection.rs). Where long lines are wrapped, it is `move_selections_in_rows` instead: the interface
tells it where the rows of a line start, because `text` knows no widths.

Another thread reads the code again after each edit. If the next bracket or quote comes before it is done, `type_sign` first lets
`Highlighter::read_near_carets` in [`highlight`](../crates/ui/src/highlight.rs) read the lines that changed near the caret, up to the caret's own. If
the first or the last of them begins or ends in a string, a comment or between tags, all of that is read too, from its start to its end. If that
is more than 20,000 bytes, only the lines are read, and only if the caret is in code. For everything else, the old tree still answers, moved along
with the edits. A [`Walk`](../crates/ui/src/walk.rs) goes through these trees and
says what is code. `Highlighter::typed` decides for each caret what the sign does: it brings what closes it, steps over the same sign, or moves to the
indentation of the line with its opening one. There is no memory of what was closed before, so all of that follows from the text and its tree.
`Buffer::type_sign`, in the [file of the same name](../crates/text/src/typing.rs) in the `text` crate, makes the edits. Enter works in the same way:
`line_break` says whether the new line goes deeper, and `Buffer::insert_line_break` does it. So does Backspace: `closing_behind` says what goes
together with the deleted sign, and `Buffer::backspace` does it.

Tab and the commands on lines take the same way too, only with other edits. The next section follows one of them.

How deep Tab and Enter go is what `indent_unit` in [`commands`](../crates/ui/src/commands.rs) returns, and the project has the first word. `follow_indentation` in
[`indentation`](../crates/ui/src/indentation.rs) runs before each drawing. If another file, or another view of the same one, has come to the front, it asks the backend, where the
[file of the same name](../crates/backend/src/indentation.rs) reads each `.editorconfig` from the folder of the file upwards. The answer goes to the `Editor`, and how wide a tab is
also to the view of changes. When an `.editorconfig` changes, or everything is read again, `forget_indentation` has the file in front asked about once more.

With a dead key or an input method, the system calls `replace_and_mark_text_in_range` instead. The text goes into the document at once, but it is
underlined, and the next call replaces it. All of that is one undo step, and `Buffer::cancel` takes it back if the user gives up.

## Commenting some lines

1. Ctrl+/ leads to `comment_lines` in [`commands`](../crates/ui/src/commands.rs). It asks the [`Highlighter`](../crates/ui/src/highlight.rs) how a comment
   looks in these lines, because only the interface knows the language. Some files without colours are in the list `WITH_HASH`. For HTML and CSS,
   `comment_signs` also looks whether a line is inside a longer comment. For HTML and Markdown, `code_around` in [`embedded`](../crates/ui/src/embedded.rs)
   finds the scripts, styles and blocks around the lines in the tree, and their languages.
   If all lines agree on the signs, it goes on.
2. `Buffer::toggle_comments` in [`lines`](../crates/text/src/lines.rs) does the rest. `chosen_lines` finds the lines, each only once. If all of them are comments,
   it makes edits that take the signs away, and otherwise edits that put them there.
3. All of them go to `Buffer::edit` at once, as one step to undo. From there it goes on as for a typed character.

The other commands on lines are built in the same way. Extending the selection changes no text: `larger_part` in `commands` asks the tree of the code for the next
larger part, in a script first that of the script. `extended` in the [`Editor`](../crates/ui/src/editor.rs) keeps each step with the version of the text, so shrinking goes back only if nothing else has changed.

## Drawing the document

1. GPUI calls `lay_out` in [`drawing`](../crates/ui/src/drawing.rs) with the size of the window. If a caret was moved, it scrolls there first.
2. For each line in view, `lay_out_row` copies the text. The [`Highlighter`](../crates/ui/src/highlight.rs) says what kind of code each byte is, for many
   lines at once, and the [`Theme`](../crates/ui/src/theme.rs) has a colour for each kind.
   [`Line`](../crates/ui/src/line.rs) finds the place of each character. Lines out of view cost nothing.
   A line can be as long as the document. So `Widths::measure` in [`long_line`](../crates/ui/src/long_line.rs) cuts it into pieces of about 4,096 bytes and adds
   up the widths of all letters and words, which says where each piece starts. If one grapheme is longer than a piece, the editor
   measures and draws it as one replacement sign. It keeps the original bytes for editing and clicks. Only the pieces in view get to `lay_out_row`.
   The fonts are part of the program: [`font`](../crates/ui/src/font.rs) loads them at the start. It also knows which emoji GPUI cannot draw, and
   `Line::paint` draws a box for those.
   If long lines are wrapped, `rows_from` in [`wrap`](../crates/ui/src/wrap.rs) says which rows are in view, see below. Each `Row` holds its part of the line,
   whether that is a wrapped row or some of the pieces, and everything after this step looks at rows only.
3. The result is a `Screen`. `paint` draws it: the background of the line with the caret, line numbers, marked matches, selections, text,
   boxes around the bracket beside the caret and its other one, which `brackets_at` in [`typing`](../crates/ui/src/typing.rs) finds in the tree, and then the carets.
4. The `Screen` is kept. When the user clicks, [`mouse`](../crates/ui/src/mouse.rs) looks there for the character under the mouse.
   If the text was edited since, the window is drawn again first, because the places in the old `Screen` are no longer right.

5. [`scrollbar`](../crates/ui/src/scrollbar.rs) draws the thumb and the marks, for documents and for the output of programs. The terminal shares the thumb.
   `lay_out` says which part is in view, in lines. For the marks, `Groups` puts so many lines together that each group has room for one.
   Only where the groups start is looked up in the text, so 10,000 problems in a million lines cost little. `press_scrollbar` finds out what a click was meant for,
   and until the button is up, `drag_thumb` scrolls with the scrollbar as it was at the press.

## Wrapping long lines

1. `wrap_button` in [`status`](../crates/ui/src/status.rs) changes what is `Chosen` for files with this ending, and
   [`state_file`](../crates/ui/src/state_file.rs) keeps it for the next start. The next drawing asks `is_wrapped`. An editor with `wraps` set, such as the commit message, always does it.
2. [`Wrap::breaks`](../crates/ui/src/wrap.rs) returns where the rows of one line start. GPUI measures that, and it is kept until the text or the width changes.
   Of a line of more than 16 KB, `measure_again` measures only the rows near an edit and takes over the others.
3. No one counts all rows of a document. `top` in the `Editor` is a line and a part of it, such as 7.5. `row_of` finds the place of a caret, and `below` a place
   some rows further on. Whatever scrolls uses these two.
4. If the width, the letters or the choice change, `follow_look` in [`drawing`](../crates/ui/src/drawing.rs) finds the text at the top among the new rows and scrolls there.
   It remembers which letter that was while that row stays at the top and nobody types. Otherwise the view would creep upwards while somebody drags the edge of the window.

## Finding and replacing

1. Ctrl+F calls `open_find` in [`find`](../crates/ui/src/find.rs), which shows the bar. `searched_editor` says what is searched: the document in front, or what a program has printed.
2. Each edit of the field changes the `Query`, and `search` starts a thread that copies the text and searches it. A search for something else takes the place of the last one.
   In [`search`](../crates/text/src/search.rs), `Pattern` looks at each line by itself.
3. If the text was edited in the meantime, `search_has_ended` moves all that was found along with the edits, which are in `found_since`. If one of them
   touches the line of the match to go to, it searches again. Steps that the user asked for in the meantime are the next search.
   The first matches become `found` in the `Editor`, and `drawing` gives them a background.
   If the user has done nothing since, the match that they wanted to go to is selected.
4. If the text changes, the marks move along at first. The next drawing calls `keep_searching`, which sees that the text is another one and searches again, but only once
   the running search has ended. Otherwise a program that prints all the time would keep every search from ending.
5. For "Replace all", `Pattern::replacements` makes the edits on the other thread, or says that the text would get too large. They are one step for `Buffer::edit`.
   With very many matches, those near each other are in one edit, unless there is a caret, a mark or a breakpoint between them. These are the `kept_places`.

## Showing the problems in the code

1. A tool of the backend reports all problems of a file, with a `Diagnostics` event. `problems_were_found` in [`problems`](../crates/ui/src/problems.rs)
   keeps the list, one for each tool and file. If the file has a tab, its `Editor` gets a `Mark` for each problem, and notes in `reported` which text the
   tool has reported on.
2. The problem is about the text that the tool knew, so `Mark::follow` moves its mark along with every edit. If its text is replaced, the mark
   is gone. The tool looks at the new text and reports again, and `change_problems` in [`session`](../crates/lsp/src/session.rs) passes that on after
   each edit, also if the problems are still the same. What rustc finds is about the saved text, so [`change`](../crates/lsp/src/change.rs)
   first compares that text with the one on the screen, and moves each problem to where its line or its words are now.
3. [`drawing`](../crates/ui/src/drawing.rs) draws a wavy line under each mark in view. `render_problems` makes the panel, with the places of the marks.
   For a file without a tab it takes the places from the list. Hints are not in the panel. If the list is empty, `what_was_reported` in
   [`tools`](../crates/ui/src/tools.rs) says which tools report no problems in the text in front, and why others do not.
4. Ctrl+F1 calls `show_problem`, which shows the message at the caret. When the mouse rests on a mark, `mouse_rests` does that, as the next part says.
5. A click on a line of the panel calls `open_problem`. It opens the file if it has no tab, and moves the caret there.
6. When the backend ends, all problems are forgotten. The tools of the next one find them again.

For JavaScript, `session` asks TypeScript which configuration covers the file with `custom/projectInfo`.
`javascript_types` checks the leading comments and the settings. For inherited settings or comments in the configuration,
the backend asks TypeScript itself with `--showConfig`, in [`settle_types`](../crates/backend/src/language/server.rs) on a thread of its own,
so that only the events wait for it. The window and the agent get the result with the diagnostics.
Without a project, [`javascript_project`](../crates/backend/src/language.rs) finds the place for a new file, or the project file that leaves this one out.
After confirmation `CheckJavaScript` looks for the place again, writes `JSCONFIG` with `create_whole` and tells the server.

## Showing the documentation of a name

1. Ctrl+Q calls `show_documentation` in [`documentation`](../crates/ui/src/documentation.rs). Each move of the mouse calls `mouse_moved`, which starts to wait anew. After half a
   second without another move, a key or a click, `mouse_rests` looks up in what was drawn last which name and which problems are below it.
2. Both call `ask_about`. It shows the problems at once and asks the language server about the name, with the question `Hover`. `Asking` holds what is still to come.
3. [`answer::read`](../crates/lsp/src/answer.rs) makes one text of the several forms that the answer can have. Two of the servers send Markdown, which `needs_markdown` names, and
   the others plain text. Plain text keeps even long lines of dashes, since the server does not say who wrote them.
   `without_markup` pairs runs of backticks within each paragraph and keeps escapes and entities literal inside code. It counts indentation
   after quote and list markers. Only a file link immediately after the label's closing bracket loses its address.
   While the server still loads the project, no answer means that it does not know yet.
4. `show_known` takes the problems anew and puts the text into an [`Editor`](../crates/ui/src/editor.rs) that takes no letters, inside the small window. An answer for a key counts as long as `is_waiting` says so. One for the mouse
   counts if the user has done nothing since, and the mouse is still on the name or in its own window. If there is no documentation, only a key gets a line that says why.
5. While a program is paused, `ask_about` also calls `look_up` in [`evaluate`](../crates/ui/src/evaluate.rs). `variable_at` reads the names in the tree of the code, such as `self` and `items`, and
   `DebugRequest::Value` asks for what they hold. `show_value` puts that on top, whichever answer comes first. It belongs to one stop, so `close_old_popup` closes it with the next step.
6. The text below keeps the keyboard. So `copy_documentation` gets Ctrl+C first, wherever the keyboard is, and takes it if something is selected in the window.
   `close_old_popup` closes the window after any other key. `scrolled` closes it when something else is scrolled, and drops what is still to come.

## Completing a name

1. `Editor::type_text` tells the `Workspace` that the user typed. `typed` in [`completion`](../crates/ui/src/completion.rs) asks `is_worth_asking`
   whether suggestions are wanted here. Ctrl+Space always wants them.
2. The wish is noted with its [`Spot`](../crates/ui/src/popup.rs): the document, the version of its text, the caret, and how much the user had done
   until then, which `user_acted` in [`workspace`](../crates/ui/src/workspace.rs) counts. If no answer about this document is awaited,
   `ask_language` sends the newest text and then the question. Otherwise that happens after the answer, if the user still waits.
3. The answer arrives through `Workspace::request`. If the user has gone elsewhere or done anything else, `is_waiting` says so, and it is dropped.
   Otherwise its edits become [`Suggestions`](../crates/ui/src/completion.rs), and those that fit the name are shown.
4. `popup_canvas` in [`popup`](../crates/ui/src/popup.rs) puts the list below the name, or above it if there is no room.
   The document keeps the keyboard. While the list is there, a few keys have another meaning, which [`keys`](../crates/ui/src/keys.rs) lists.
5. With each further letter, `follow_name` filters the list at once, and a new question is asked. After anything else, `close_old_popup` closes it.
6. Enter calls `Editor::complete`. It moves the edits by what was typed since the question, repeats the one at the caret at other
   carets behind the same name, and makes all of them as one step for Undo.

Going to a definition, in [`definition`](../crates/ui/src/definition.rs), asks in the same way. If there is one place, `go_to` notes the way back and
calls `open_file`, which also opens a file without a tab. The place then waits in `wanted`, as "Opening a file" says. If there are several, the
small window lists them. Each edit moves the places on the way back along with their text, in `keep_way_back`.

Looking for the uses of a name, in [`uses`](../crates/ui/src/uses.rs), asks in this way too, but for the Search panel. `look_for_uses` ends what runs
there, and its task waits for the answer, so whatever takes the place of that task cancels the question. In `lsp`, `uses` of
[`answer`](../crates/lsp/src/answer.rs) makes the lines from the text of each file, the unsaved one if it is open. `uses_came` hands them to `add_found`, like those of a search.
If a file that clangd or ZLS reads was closed or has changed on the disk since it started, the backend first starts a new one, as before each rename.
A rename that is still open comes first: until then the question waits in `postponed`.

## Going to a file

1. When a folder is opened, and each time the box opens, `list_files` in [`go_to`](../crates/ui/src/go_to.rs) asks the backend for all files.
   [`walk`](../crates/backend/src/walk.rs) finds them on a thread of its own, so a save never waits for it. It sends them in `Paths` events of at most 256 KiB,
   because all of them can be too large for one message, and other answers get their turn in between. A new request ends the walk before.
   `walker` does not read a folder of another user, or one whose rules never end or are longer than 256 KiB. It names them, and the answer says how many there are.
2. `files_came` collects the parts. The old list serves until `files_are_complete` puts the new one in its place.
   If the box was opened while the first list was still coming, that asks once more, because a file made meanwhile can be missing.
3. The box is a [`Picker`](../crates/ui/src/picker.rs): a field, a list and a line of news. It knows nothing about files, and reports what the user does as `Picked`.
   The news give the number of unread folders even beside the file limit or "No file fits".
   Going to a line uses the same box without a list.
4. With each letter, `search_files` has [`best`](../crates/ui/src/fit.rs) find the files that fit, on another thread. A newer search ends the one before.
   Without a letter, the list has the files that were in front lately, which `note_front` collects before each drawing.
   If a place such as `:12:5` is typed too, there can be words before the path. `typed_paths` gives `best` all the ends that can be the path.
5. Enter calls `take_picked`, which notes the way back and calls `open_file`. If the search is still running or the first list is not there yet, the
   `Picker` remembers the Enter, and `show` says when the file is known. A line that the user chose meanwhile stays chosen, or none is if it is gone.
   After a click elsewhere, `close_old_picker` closes the box before the next drawing.

## Searching in all files

1. Ctrl+Shift+F calls `search_in_files` in [`search`](../crates/ui/src/search.rs), which shows the panel with the selection or the word at the caret in its field.
   Alt+3 and the icon call `search_panel`, which shows it as it was. The button "In all files" of the bar that finds text calls `show_search` with its `Query`.
2. An edit of a field reaches `search_all` through `field_was_edited` of `find`. It tells the backend to end the search before, and waits a quarter of a second
   for more letters. Enter and the switches search at once.
3. `ask_to_search` takes the texts of the documents with unsaved text as they are, and sends `Search` with the folder, the `Query`, what "Only in" says
   and the paths of these documents.
4. In the backend, [`search`](../crates/backend/src/search.rs) goes through the files of [`walk`](../crates/backend/src/walk.rs), which gives the names of each folder in order.
   One thread deals the files out to four that read and search them, and `run` takes their answers in the same turn. So the lines come in the order of the paths.
   `only_in` reads "Only in" with the `ignore` crate, and takes a path that starts with `/` and is there letter for letter. `look_in` says why a file is left out.
   A file with unsaved text is not read: it comes without lines. A folder that `walker` does not read is counted if `Only::may_take_below` says that
   files in it were wanted.
5. `next` and `add` send the lines in `Found` events of at most 256 KiB: the first at once, and then one when it is full or 100 ms have passed.
   At 10,000 lines or 4 MiB the search ends.
   A new `Search` or opening another folder drops the old `Handle`. The search ends at the next file, line or match and answers `Stale`.
   A `Search` for nothing only ends it. Answering the trust question opens the same folder again and leaves the search running.
6. `lines_were_found` drops lines of an older request, and the others wait their turn. For a file without lines, `search_unsaved` searches the text that was taken,
   on another thread, with `Pattern::lines` of [`text`](../crates/text/src/search.rs) and for as many lines as the list still takes, once the rows of the search before are gone. `add_found` counts them against
   the same limits and adds the rows at the end of the list. `files_were_searched` takes the answer: which files were left out, how many folders were not read, and whether there were more lines.
7. Enter on a row calls `open_found`, which calls `open_file` with the match. `search_saw_edit` and `search_saw_change` note each file and folder that changes
   from the moment when the search took its texts. If such a file has rows, or a file below such a folder, the head offers "Search again".
8. Ctrl+Alt+Down, Ctrl+Alt+Up and the two buttons in the head call `step_found`, which chooses a row and goes there with `visit_chosen`, like `open_found`. Once the file is there, `go_to_place` has
   `Match::place_in` of [`text`](../crates/text/src/search.rs) look for the line, and `Twins` tells which of several with the same words it is. `step_arrived` then gives a screen reader the words, and `found_news` is what the status bar shows.

## Renaming something

1. Shift+F6 calls `start_rename` in [`rename`](../crates/ui/src/rename.rs). The box is a second [`Editor`](../crates/ui/src/editor.rs), whose `Document` is a field:
   it has no journal and is never saved.
2. Enter calls `name_was_given`. It notes the version of every open text in `before`, sends the newest texts, and asks the language server.
   "Asking a language server" below says what happens there.
3. The answer has the edits of each file, and names the exact text that they were made for. If the server warns that it may have missed files,
   `change_files` asks the user first. Then it has each file without a tab read, and compares the stamp of what was read.
4. `make_edits` does the rest in one go, so nothing can come between. If any text is not as it was in `before`, or any edit does not work in
   a copy of its text, it ends here and nothing was changed. The user may have opened and closed other tabs.
5. Now all texts change, each as one step for Undo. A file without a tab gets one behind the others. Its text is unsaved, has a journal, and knows the stamp of the file.
6. A line in the window offers to save all of them. That is the normal save, so a file that another program changed since is a conflict as always.
   It also offers to undo the last rename in all of its files. `undo_rename` leaves out each text that is not the renamed one any more.

## Fixing a problem

1. Alt+Enter calls `show_fixes` in [`fixes`](../crates/ui/src/fixes.rs). From the list of problems, `fix_chosen` in [`problems`](../crates/ui/src/problems.rs) opens the file with `Goal::Problem`, which calls it there.
   It notes the version of every open text in `before`, as a rename does, and asks each server of the file with `LanguageAsk::Fixes`. The small window is there from now on, but shows nothing yet. It holds the task, so closing it gives up the questions.
2. In `lsp`, the question waits until the server has reported on the newest text, but at most ten seconds. `for_server` and `problems_at` send back what the server itself has said about the caret.
3. [`fixes::read`](../crates/lsp/src/fixes.rs) leaves out all that is not only a change of text, sorts the rest and has `file_edits` check each, which a rename uses too. `read_answer` in the session then checks the files.
   What only one server does is handled by `keep_right_fixes`. In the backend, `pass_on` leaves out a fix for a file that has changed on the disk.
4. `fixes_came` takes all answers of the first half second together and sorts them. Each later one goes to the end of the list.
5. Enter calls `make_fix`, which passes the edits to `change_files`. From there on it is step 3 of "Renaming something". Only if nothing but the text in front changes, `make_edits` shows no line about unsaved files.

## Reformatting a file

1. Ctrl+Alt+L calls `reformat` in [`format`](../crates/ui/src/format.rs). `formatter` in `protocol` names the tool for this kind of file. All five are language servers, so
   the question goes the same way as that for a definition. Each tool follows the settings of the project. TypeScript's alone wants to be told
   how the code is indented, so the question says what Tab would do. rust-analyzer is asked only once it has loaded the project, because before that it does not know the edition.
2. The answer is a list of edits, or none. ruff, rust-analyzer and zls also answer with none if they cannot read the code, and do not say so. So the note names the reasons that it can have.
3. If the text is another one by now, nothing happens and a line says so. The same goes if a rename or a list of choices has come up meanwhile, because new text
   would close it, and the next key would go into the text. Otherwise `check` in `rename` makes the edits in a copy.
4. Ruff answers with one edit from the first change to the last, which would take all carets, breakpoints and marks in between out of their places. So `differences` compares
   the old and the new lines without their blanks, then each pair of lines letter by letter. Only what differs is edited, as one step for Undo. Breakpoints
   look for their old line in the new text. If a line was split and is not there any more, they stay with its first letter.

## Colouring code

`Language::of` in [`highlight`](../crates/ui/src/highlight.rs) tells the language by the ending of the file's name or by a well known name. `Dialect` in
[`servers`](../crates/protocol/src/servers.rs) knows the endings of JavaScript and TypeScript for all crates. For
a name without an ending, `Language::of_first_line` reads which program the first line names. `Language::is_code` tells programs from data and text,
for which nobody has suggestions.

1. `Editor::parse` copies the text and hands it to the document's own thread, its `Reader`, where the tree-sitter library builds a tree of the code.
   Then `read_embedded` in [`embedded`](../crates/ui/src/embedded.rs) finds the scripts and styles of a page, or the blocks of Markdown that name their language.
   Each of these pieces gets a tree of its own, which counts from the start of the piece.
   The interface never waits for it. A second thread does, only until the tree is there, so that searches and other work keep all of GPUI's threads.
2. When the tree is ready, the document is drawn again, now with colours. `Highlighter::syntax` asks only for the lines in view.
   After a mistake, one node of the tree can hold the whole document. So `searched` picks the nodes in and around these lines, and only they cost time.
   Markdown has a second grammar for what is inside a paragraph. `paint_inside_paragraphs` reads with it only the paragraphs in these lines,
   because over a whole document it can take a minute. It remembers them by their text, so that a key reads only the paragraph it changes.
   At last, the colours of the scripts and other pieces in these lines are put on top.
3. After an edit, `Highlighter::follow` moves the old tree along at once, so that the colours stay on their words. (After 1,000 edits at once
   that would take too long, so the text has no colours until it is read again.) `Embedded::follow` moves each script behind the edit as a whole.
   Then the changed parts are read again as in step 1. A script without a change keeps its tree.
4. If the text or its language changed while the other thread was reading, its tree is thrown away and the newest text is read.
5. Five seconds after the last change, a new `Reader` reads the document afresh. The old one takes the old trees apart and ends. Only then does the
   system get their memory back, which can be more than 100 MB. Broken code also gets its final colours then: tree-sitter can come to another tree
   for it if it reads only what changed. In code without a mistake, the colours are the final ones at once.

## Changing the size of the letters

1. A key calls `change` in [`text_size`](../crates/ui/src/text_size.rs), wherever the keyboard is. `size_wheel` in the same file lies over each text and takes the wheel while Ctrl is held.
   `turn` makes sizes of what the system says: every system counts a notch in its own way, and a touchpad sends many tiny movements, which are added up.
2. `change` notes the size for the whole program and has the window drawn again. Whatever shows such text calls `sized` in each drawing, as it calls `theme` for a colour.
3. The [`Editor`](../crates/ui/src/drawing.rs), the [`Differences`](../crates/ui/src/differences.rs) and the [`Output`](../crates/ui/src/output.rs) know how high their lines were in the last drawing.
   If that is different now, they scroll so that the line at the top stays, or the one under the mouse in the view that got the wheel, and the editor forgets the widths of letters.
   In the editor, `follow_look` does that.
4. A terminal is drawn with the new cells at once, but `fit_terminal` in [`drawing`](../crates/ui/src/terminal_panel/drawing.rs) tells its program only when `is_settling` has ended.
5. [`place`](../crates/ui/src/place.rs) writes the size with the place of the window.

## Choosing a theme, dark or light

1. The system says at the start and after each change whether it wants a dark or a light window. A Linux desktop may say it a moment later, or never.
   Until then the window is light.
2. The `Workspace` passes that on to `set_appearance` in [`theme`](../crates/ui/src/theme.rs), which notes it and has the window drawn again.
3. `theme` in the same file picks one of six sets of colours: three themes, each dark and light. If the user chose `Dark` or `Light`, it does not
   matter what the system wants. Whatever is drawn calls `theme` each time and keeps no colour, so no old colour can stay on the screen.
4. A click on one of the two buttons in the [`status`](../crates/ui/src/status.rs) bar calls `choose` in `theme` with the next choice.
   [`state_file`](../crates/ui/src/state_file.rs) then keeps it in a small file, which `Workspace::new` reads at the next start. A thread
   of its own writes it, so the click waits for nothing. `Workspace::keep` gives it the work, and says so if it fails.
5. [`TerminalPanel::new`](../crates/ui/src/terminal_panel.rs) listens for changes to the theme. It tells every terminal the new colours,
   because a program can ask for the background colour even while the panel is hidden.

## Getting unsaved text back after a crash

1. After the first edit of a saved document, `Document::record` calls [`Journals::create`](../crates/journal/src/lib.rs). Like all calls that follow,
   it only sends an `Order` to a thread, `write_all` in [`writer`](../crates/journal/src/writer.rs). That makes a folder with a random name, locks it,
   and writes the document's path and text as the first line of a file.
2. `Journal::append` adds each change as one more line. Once that is written, the text is with the operating system, so it survives if superedit dies.
   Another thread, `sync_all` in [`sync`](../crates/journal/src/sync.rs), has changed files put on the disk about once a second, so that they also survive
   a power cut. The writer does not wait for it.
   Every two seconds `look_at_journals` asks each journal how it is doing. If something could not be written or synced, or the disk takes longer than a
   second, a line in the window says that a crash would lose this text. A journal that has stopped starts again from the whole text, until that works.
   While the disk is stuck, what waits for it is kept in memory, up to a limit. A change for which there is no room is left out, and `append` says so.
   Then the journal starts again too, with the next edit for which there is room, or when `look_at_journals` or the end of the window comes first.
3. When the document is saved, `Journal::delete` removes all this. If the user typed on during the save, `Journal::replace` starts a second
   file from the current text instead. The sync thread deletes the first file once the second is on the disk.
4. When the window closes, `Journals::finish` has all that waits written, and then the writer lets go of the locks. After a crash the system frees them.
   A window that opens the same folder after that calls [`Journals::recover`](../crates/journal/src/recovery.rs), which looks for journals that
   nobody has locked. A lock can stay for a moment, while the disk still takes what a thread gave it.
   A window that opens just then does not show the text, but one that opens later does.
5. `replay` takes the text in the first line and makes each change again. It stops at a line that is cut off, which is an edit that was being written.
6. If a complete line makes no sense, the file is damaged. A copy is kept, and `recover` says where, so that the interface can tell the user.
   Damage that still reads as a valid change is not noticed.
7. Each text comes back as a tab with unsaved text. Its file is read again, because another program may have changed it since.
   If two windows had the same file open, the second text becomes a new document.

## Sending a message to the backend

1. The interface makes a [`ToBackend`](../crates/protocol/src/messages.rs) message, for example `Sync` with a document's newest text.
2. It puts the message in the [`Outbox`](../crates/protocol/src/outbox.rs) and carries on at once. If older text of the same document is still
   waiting there, the newer text takes its place, so a slow backend never faces a pile of outdated copies. If something else waits between the
   two, such as a rename, both are sent, because the rename is about the older text.
3. A separate thread, `write_messages` in [`connection`](../crates/app/src/connection.rs), takes messages out and calls [`write_frame`](../crates/protocol/src/frame.rs), which writes the length and then the message as JSON.
4. The backend calls `read_frame` to get the message back. Data that is cut off, malformed or too large gives an error.

Answers and news travel the other way as [`ToUi`](../crates/protocol/src/messages.rs) messages.
Language servers and debuggers use a slightly different format, in [`content_length`](../crates/protocol/src/content_length.rs).

## When the backend ends

1. The stream of messages ends, and `backend_ended` in [`backend`](../crates/ui/src/backend.rs) starts another one. Typing goes on all the time.
   After five new ones within a minute it stops trying when the last one ends, and the window shows a Restart button.
2. `start_backend` tells the new one everything: the folder, all open texts, and each save that was not answered, exactly as it was.
   If the old one had done that save already, the new one sees that the file holds this text, and says that it is saved.
3. The folders in the tree are listed again at once. When the new backend says that it notices changes, every folder and file on the screen is read
   again, because some may have been missed. A file that was about to be opened is not, and the window says so.

## Showing what has changed

1. [`git_changed`](../crates/ui/src/git.rs) is called whenever Git may answer differently than before: after a save, after news of a file or of Git, when
   another tab comes to the front, and when the window gets the keyboard. It starts a round of questions. If there is a round already, it only
   notes that there must be another one after it. So a rebase with hundreds of steps never makes the questions pile up.
2. A round asks first for the branch and the changed files, and then for the view of differences. Only when the view shows its answer does `show_status`
   show the other one. The view is asked about only while it is in front, so it keeps the stamp of the status that it came with. A commit is checked against
   both, so it takes nothing newer than what the view shows, apart from the few milliseconds that [design.md](design.md) names. Last come the lines that have changed in the document in front. What was on the screen stays there until the new answer has come, so nothing flickers.
3. [`changed_lines`](../crates/ui/src/changed_lines.rs) keeps the changed lines together with the text that they are about. They are only drawn while the editor
   shows exactly that text, so they are never beside a wrong line. The answer brings the stamp of the text that Git compared, and the lines count only if
   that is the text in the editor.
4. `Changes::arrange` in [`changes`](../crates/ui/src/changes.rs) makes the list of the panel, and finds the line again that was chosen before.

## Staging part of a file

In the window, this starts in [`staging`](../crates/ui/src/staging.rs). `open_difference` shows a tab with the [`Differences`](../crates/ui/src/differences.rs) of a file, and
`ask` fills it with the answer to `Diff`. [`rows`](../crates/ui/src/compared.rs) makes lines with colours of that, on another thread. The view knows nothing
about Git: it gets lines and names for its buttons, and says which button was pressed, and for which old and new lines. `marked_lines` finds these from what is
marked, and [`go_together`](../crates/ui/src/compared.rs) adds the lines that belong to them. A change without marks is all of its lines. `move_seen` then sends step 3 below, or `ApplyFile` for the whole
file, also with the stamp. If nothing was staged, the window says why, and the next round of questions shows what the file is like now.

Text in the view can be marked and copied, whatever it shows. `lines` draws a row and tells the view where its letters are, so that `place_at` finds the
letter nearest to the mouse, also when the mouse is beyond the rows. `press` on a line begins a drag, `scroll_while_dragging` scrolls past the edge with the
arithmetic of the editor's [`mouse`](../crates/ui/src/mouse.rs), and `end_drag` ends it: for the mouse button, new content, the keyboard and
another tab. `marked_in` says what of a row is marked, and `copy` asks each
[`Row`](../crates/ui/src/compared.rs) for that part of its line as it is in the file, which can be more than the row shows.

1. A thread of the backend does one Git request after the other, in [`git::run`](../crates/backend/src/git.rs). So a slow commit hook holds up only Git.
   [`Repo::find`](../crates/git/src/lib.rs) asks Git for the top folder of the repository. `Repo::run` then carries out the request by
   starting the user's own `git`.
2. For `Diff`, it runs `git diff` with options that keep the user's settings from changing its format. [`Patch::parse`](../crates/git/src/patch.rs) takes the
   output apart into hunks. Git makes one hunk of edits that are close together, so [`RawHunk::cut`](../crates/git/src/patch.rs) cuts it between them, and each
   run of removed and added lines is a change of its own. The interface gets the changes together with a stamp of the exact output.
3. The user picks a change or some lines, and the interface sends `ApplyLines` with the numbers of the old and the new lines and that stamp.
4. `Repo` makes the diff again. If its stamp is another one, the file changed in the meantime, and the answer is `Stale`.
5. [`select_lines`](../crates/git/src/patch.rs) goes through Git's own hunks. An old line that was not picked stays as an unchanged one, and a new one is left
   out. It corrects the start lines of the hunks below. For a file that Git does not follow yet, `diff_of_new` first asks Git for a diff.
6. `git apply --cached` puts the result into what is staged. The file in the folder is not touched.

From the list, `move_files` in [`changes`](../crates/ui/src/changes.rs) sends `ApplyFiles` with the paths of one file or of a group, and no stamp. `Repo::move_files`
refuses if a file came into conflict meanwhile. `sort_out_losses` leaves out each file that would drop what is staged of another one. `move_once` calls Git once for each kind of file. If that fails, `sort_out_moved` asks Git which files are
still where they were, and only those are tried again. The answer names what is left in the end, and the window says it.

Unstaging takes the same steps. It only starts from another diff: the one that would take the staged changes back, which Git makes with `-R`.

The marks beside changed lines come from `Repo::changed_lines`, which compares the file on disk with the last commit. It asks the repository that the file is in,
which can be a submodule. Before sending the marks, it checks both the target of any links and the bytes again.

When Git is used elsewhere, such as in a terminal, `take_git_news` in [`watch.rs`](../crates/backend/src/watch.rs) sees that Git wrote one of its own files,
and the interface hears `GitChanged` and asks again.

## Undoing changes

A single change is undone in the text, and all changes of a file are undone on the disk. Both begin in [`undo`](../crates/ui/src/undo.rs).

1. A click on a mark finds its line with `mark_at` in [`changed_lines`](../crates/ui/src/changed_lines.rs) and sends the action `UndoChanges`, as the key does.
   `compare_with_commit` opens the tab that also compares an earlier version, see "Keeping earlier versions", but with the last commit.
2. In each round of questions, `ask` gets the text of the last commit with `LastCommit`, so the view follows a new commit. `Repo::last_commit` in
   [`undo.rs`](../crates/git/src/undo.rs) has Git write it as it would into the folder. The button edits the text, and nothing else.
3. For a whole file, `ask_to_undo` first sends `UndoFile` without `seen`. The answer names the file, its changes and what comes in their place by their stamps, or says why this cannot be undone.
4. `Keep` has the local history record the file at once. It says `Done` only if its last version is the file with that stamp. Only then comes the question.
   After the answer it is asked once more, and nothing is written if the text is no longer kept, or if the text in the tab has changed.
5. `UndoFile` with the stamps waits for a commit or a switch that is under way. `undo_file` in [`git.rs`](../crates/backend/src/git.rs) looks at both again. Then it writes the bytes that
   `git restore` would write as a save does, or with `create_whole` if the file is gone.
6. A saved text follows its file as after any other program. One that is not saved follows only if it is still the one that the question was about.

## Making a commit

1. The message is a text field at the bottom of the panel, in [`commit`](../crates/ui/src/commit.rs). `keep_message` has it written to a file in the state folder with every edit.
   Its long lines are wrapped, and `message_height` makes the field higher with each row, up to two fifths of the window.
2. Ctrl+Enter or the button calls `commit`. If there is no message, or nothing is staged, it does not ask Git, and the panel says what is missing.
   Nor does it while files are being staged. If `shows_older_than` says that the view in front is older than the list, everything is asked again instead. The request has the stamp of the status on the screen.
3. `Repo::stamp` looks again at the branch, its commit and what is staged, but not at the files in the folder. If the stamp is another one, the answer is `Stale` and there is no commit. Otherwise `run` in [`commit.rs`](../crates/git/src/commit.rs) starts `git commit`, with the message as its input. Git runs the user's hooks and signs, which can take minutes. Later requests to Git wait
   for it, and everything else goes on. Meanwhile `work_begins` in [`git`](../crates/ui/src/git.rs) has the panel and the status bar say how long it has been.
   If the user closes the window all the same after `may_close` has asked, `Dispatcher::stop` stops the commit as in step 5. What is left about three seconds later
   is killed, and there is no commit unless Git had already made it.
4. Git can never ask for a password in a terminal that nobody sees. A key with a password needs an agent, or a program that asks in a window
   (`SSH_ASKPASS`). Without them, the commit fails at once and says why.
5. A hook can hang. After a second there is a button "Stop", which sends `StopGit`. The thread for Git is busy, so the `Dispatcher` sets the flag of `last_change`,
   and `run` sees it. Git is started as a [`Group`](../crates/git/src/group.rs): a process group of its own, or on Windows a job, and its hooks belong to that. `Group::end` asks all of them to end, as Ctrl+C
   does, and kills what is left after five seconds. On Windows it kills them at once. Only a program that a hook has set free, such as with `setsid`, goes on.
   Windows can report an empty job while a child still holds a file. Before ending the job, [`Group`](../crates/git/src/group/windows.rs)
   takes wait handles for the members it can see. It gives the job and those processes one second in total to finish. This also applies
   to programs left running by tests. A process started after that snapshot is stopped with the job but has no separate wait.
   `was_made` then looks whether there is a new last commit with our message, and the window says what it found.
6. If it worked, `commit_was_made` empties the field, unless the user has written something else in it meanwhile. The status bar shows the first
   line of the message for a moment.
7. If it failed, [`show_output`](../crates/ui/src/output.rs) shows the end of what Git and the hooks have said, and the message stays. A hook can print without end, so
   `keep_end` reads all of it and keeps only the last MiB. If the backend ended meanwhile,
   nobody knows whether there is a new commit, and the window says that.

## Switching to another branch

1. A click on the branch in the bar, or the key, calls `choose_branch` in [`branches`](../crates/ui/src/branches.rs). It opens the box that also goes to files, and asks Git for the branches each time.
2. `branches` in [`branches.rs`](../crates/git/src/branches.rs) of the `git` crate asks `git for-each-ref` for all of them, and the log of `HEAD` for the order in which they were used.
3. `show_branches` filters with each letter. Enter calls `take_branch`. For a new branch, a second box asks for the name, and stays open until Git has taken it.
   If a document with a place is not saved, `ask_before_switch` says what becomes of it.
4. `switch` has Git do it. Git runs the hooks as for a commit, so there is the same button "Stop" in a line of [`notice`](../crates/ui/src/notice.rs), and only one of the two can run at a time:
   `Work` in `git` stands for either.
5. In the backend, a [`Turn`](../crates/backend/src/turns.rs) has the switch wait for what was written before, and has everything that writes files wait for the switch.
   Then `switch` runs `git switch` with what keeps it from overwriting anything, and then looks where `HEAD` is. A hook that fails afterwards does not undo a switch.
6. `switch_is_over` shows what Git said, if it said anything. A save that has waited finds another file than it expects, and the user chooses which text counts. Open files, marks and the list of
   changes follow without more code: the backend [notices](#noticing-changes-by-other-programs) the files and the branch as after a switch in a terminal.

## Fetching, pulling and pushing

1. The buttons of the panel "Changes", or the keys, call `fetch` or `pull` in [`remote`](../crates/ui/src/remote.rs), or `push` in [`push`](../crates/ui/src/push.rs). `use_network` sends the request and notes the `Work` in `git.remote`, beside
   the commit or switch in `git.work`. So both go on, and each has its own "Stop": here it sends `StopRemote`.
2. In the backend, `git_request` gives `Fetch` and `Push` to the worker `network`. All else from Git has answers meanwhile.
3. [`remote.rs`](../crates/git/src/remote.rs) of the `git` crate runs Git. `Settings` says which branch of which remote this one follows. `over_network` makes sure that Git and SSH ask nobody for a password, and `not_done` says what to do if it wanted one.
4. For a pull, `use_network` sends `FastForward` once the fetch has worked. That goes to the worker for Git and takes a [`Turn`](../crates/backend/src/turns.rs) like a switch, because now files are written.
   `fast_forward` counts the commits of both sides, and has Git go on only if this one has none of its own.
5. For a push, `target` in [`push.rs`](../crates/git/src/push.rs) works out where Git would push to. If the branch does not follow that one yet, the answer is `AskFirst`, and after a yes the window sends the same place back as `agreed`.
6. `network_is_done` says what became of it. The line with the numbers comes with each `Status`.

## Keeping earlier versions

[`History`](../crates/git/src/history.rs) keeps copies of the files in the opened folder, in a Git repository of its own in the state folder.
The project's own repository is only asked which files there are. The panel "History" lists the copies of the file in front, see below.

[`history.rs`](../crates/backend/src/history.rs) in the backend decides when to record. `OpenFolder` starts a thread for it if the user trusts the folder and the
request names the state folder. The thread handles three kinds of requests.

- The watcher asks for a recording as soon as it starts, then names the paths that change. A recording begins three seconds after the last change, but at most a minute after the first.
- A save asks to record its path at once, because another program could write over the file within those three seconds.
- The interface asks for versions with `HistoryRequest`. If a recording is due, that comes first, so the answer has what was just saved.

[`history_paths`](../crates/backend/src/history.rs) keeps up to 128 paths across batches. Missing changes or a longer list mean the next recording checks all files.
After each recording, the event `Tool` for the "local history" says whether it worked, and `tool_changed` shows a line if not.
A recording can run while a save is on its way. The file that the save writes first, such as `.main.rs.superedit-0`, is not recorded.
If one fails, it is tried once more at once, unless the folder was closed or the user took back their trust meanwhile.
Another folder gets another thread, and the old one records nothing new. When the backend ends, it does not wait for this thread, and `run_backend` kills its Git.

What a recording does:

1. `History::open` finds the store of a folder by a stamp of the folder's real path, or makes one. Only this user can read it.
   It also deletes each history to which nothing was recorded for 30 days, unless a window has its folder open.
2. `record` refuses if the folder was opened through a link that leads somewhere else by now. Then it waits for the lock, so that two windows take turns.
   Once a day, `delete_old` deletes what was replaced more than 30 days ago, even if the folder has become too large to be recorded.
   A clock that is more than 30 days ahead makes that happen too early: only the newest recording of the open folder is left, and the histories that
   no window uses at that moment go.
   `allowed` asks the project's Git for all files that it does not ignore, and leaves out what is too large, behind a link, in a repository of its own, or ours,
   and what the user has left out.
   In a folder without a repository, the store's Git makes the list, by the same rules. If Git cannot read a file that says what to ignore, nothing is recorded.
3. What the store knows and is not allowed any more is taken out first, so that Git never reads the new text of a file that is ignored by now.
   Only what is in a folder that Git may not look into at the moment stays. `recheck` drops cached file details from the store's index for
   the paths that changed. It also checks spellings that differ only in case. On opening the folder, after a failed recording, or when
   the list is missing, too long or has an unfamiliar non-ASCII spelling, it does this for all paths.
   Then `git diff` checks their contents even when a replacement has the same size and timestamps.
   Changed files and new ones go to `git update-index`. Files that cannot be opened are left out because Git would stop there.
   Before that, `make_room` looks at the size. If the new files do not fit into 1 GB, it deletes the older half of all recordings, again and again.
   If they do not even fit beside the last recording, or there are more than 100,000 files, it deletes nothing for them. Then nothing is recorded, and the window says why.
   `pack` tells Git with which recording the history begins, and Git deletes the rest. If that fails, such as because the disk is nearly full,
   recording goes on as long as there is room, and it is tried again the next day. Without room it is tried again first, so that nothing is deleted twice.
   Once a history has reached 1 GB, this needs Git 2.31 or newer.
4. `commit` makes a commit of that, unless everything is as it was.
5. `versions` and `deleted` read their lists out of `git log`, and `read` gives back the bytes of one version. They refuse like `record` if a link has moved.
   [`changes`](../crates/git/src/records.rs) reads the modes, object names and status separately from the file names.
   A rename takes two names. The old one still counts when deciding which deletion came last.
   `versions` leaves out what holds the text that the window sent along, a version in which only the right to run the file has changed, and
   where a link led, because the window shows the text of the file behind it. A file behind a link, also one to a folder, has no list.
   If nothing is left, `why_not` says whether the file is outside the folder or a link, whether Git ignores it and by which rule, or whether it is
   left out, too large or in a repository of its own.

The panel is [`history.rs`](../crates/ui/src/history.rs) in the interface:

1. `history_panel` shows it in the place of the files. Before each drawing, `keep_history_fresh` looks whether another file is in front, its text has
   changed, or the "local history" has recorded something. Then `list` asks for the versions again, with the text of the document. For the same file it
   first waits until nothing was typed for a moment, and the old list stays. It says that it waits only after a moment, and a question that fails is asked once more.
   Only one question is under way, because each holds the whole text. What changes meanwhile is asked after the answer.
2. Enter or two clicks call `open_version`. It puts a `Source::History` into the tab that also shows what Git says, and reads the version.
   `compare_with_earlier` compares that with the text of the document, with the same `content` as the comparison with the file on disk, and again after each edit.
3. "Put back" and "Put back all" reach `wished_of_earlier`, which makes the edits that came with the comparison. The document is edited as by typing.
   Ctrl+S in the tab saves the document. If the version is no longer kept when it is read, the tab says so, and the list is asked for again.
   When the file of the document was read again, `file_of_earlier_was_read` closes the tab if the text can only be read by now. It also
   closes it if the backend has read the file through a link, as `File` says: the file, or a folder between the open folder and it, is
   a link by now, so the text is that of another file. The list of that file goes with it, and until the next answer is there the old
   rows may still be clicked: so the backend refuses `Read` for a file behind a link, which is the one way to a version.
   A file that is gone has no file behind the link that a save could write into, so its last text is still shown.
4. "Deleted files" at the top of the panel has `list` ask for `Deleted`. `History::deleted` lists the files that are gone from the disk, with
   the last one first. It leaves out links, and a file that only got another name: Git sees that if nothing else about the file changed
   in the same recording, and not if its text changed too. A file whose content came under a new name in the recording in which it went
   counts as moved there too, unless it was empty. The tab shows the last text of the chosen file as lines that are gone.
   `wait_for_deleted_file` hides “Open file” while the tab waits for the text or for the file to be put back.
   On Linux, history leaves the user’s trash out of the recording, including a trash folder on the mounted project itself.
   "Put back file" reaches `put_back_file`, which sends `PutBack`. `History::gone` gives its content and
   whether it may be run, which is all that Git keeps of its rights, and `create_whole` in `names.rs` writes it: beside its place, under the
   name of a save on its way, and for the user alone, because nobody knows any more whether it was private. Once the disk has all of it,
   it gets its name, with the folders that are missing, but only if nothing has that name, and never through a link.
   On Unix this takes an exclusive rename or a hard link. Before reporting success, it checks that the new name still belongs to the file it wrote.
   Another program can change the name after that check. If neither publication method works, the restore fails without reserving an empty file. A backend that is
   killed in the middle leaves the file to be put back again. Then the window opens the file if it is text, unless the user did something
   else meanwhile. A line in the window says that it is back, and on Unix that only the user can read it, or what was refused, also if the
   user looks at another file by then: that view stays.
5. After each list, or alone if no file can be listed, the panel asks with `Kept` how much room the history takes and what is left out, for its foot.
   "Leave out…" there and in the menu of the tree asks with `ask_to_leave_out`, and "Clear history…" with `ask_to_clear_history`.
   `change_history` sends `LeaveOut` or `Clear` and says what is under way, because both wait for a recording. `Clear` can leave something out
   first. If that fails, nothing is cleared.
   `History::leave_out` keeps the names in a JSON file beside the store, replaced in one step and under the lock, so two windows agree.
   If any of that file cannot be read, nothing is recorded: what is missing could be a secret. A link is refused, because the file behind it would still be recorded.
   A name counts as it is written: `*` stands for nothing else, and a folder that gets another name is recorded again. `folded` says where
   capital letters matter, and that an accent counts the same however it is written. The next recording takes the file out of the store's list, but the earlier recordings still hold its text.
   Only `History::clear` deletes that: it moves the store aside in one step, deletes it and starts a new one. It needs no room on the disk. What an interrupted clearing
   has left goes with the next lock. The list of what is left out stays. After both, the folder is recorded at once as it is now.

## Debugging a program

1. The interface sends `Launch` with the program and its breakpoints. The debugger's thread in the backend runs
   [`debug`](../crates/backend/src/debug.rs). `find_adapter` sees by the ending of the name which debug adapter is needed. That is a separate
   program that does the real debugging: debugpy for Python, js-debug for JavaScript and TypeScript, lldb-dap for the rest. If it is not there, the answer
   says how to get it. For a TypeScript file, `node_runs_typescript` first asks Node whether it can run one, here and before a test. A Python program has its libraries in an environment, mostly the `.venv` of the open folder, and `python` in
   [`environment`](../crates/backend/src/environment.rs) finds that, or says that it is broken. ty and the tests ask there too.
   If another program is being debugged, or the tests run, the answer is a refusal.
2. [`Session::launch`](../crates/dap/src/session.rs) starts a thread that owns everything about this program, and returns at once. So `Stop`, or
   another folder, can end a slow start. [`Process`](../crates/dap/src/adapter.rs) starts the adapter and connects to it.
3. `Debugger::start` introduces us, asks for the launch, sends the breakpoints, says that errors pause the program too, and lets it run. js-debug needs a second
   connection for the program itself, so there this happens twice. `Launch` is answered once the program runs, or with the reason why it cannot.
   From then on the thread carries out one request at a time in `Debugger::carry_out`: it asks the adapter and waits.
   [`replies`](../crates/dap/src/replies.rs) turns the answer into our own types, and lines counted from one into lines counted from zero.
4. When the program reaches a breakpoint or an error that it does not handle, the adapter sends an event. `Debugger::stopped` finds out what the
   error is called, and passes it on as `Event::Stopped`. The interface then asks for the stack, the scopes of a frame,
   and the variables in them.
5. When the program ends, or the user stops it, or the adapter dies, `Debugger::shut_down` ends whatever is left and sends `Event::DebugEnded` once.
   The two seconds allowed for the adapter to answer include time already spent stopping the program. On Windows that can include a call to `taskkill`.
   A program that has to be ended takes along what it has started. One that ends by itself may leave something running, as in a terminal.
   js-debug never says which process it started, so it shares a process group with its program, and `Process::kill_program` ends both.

## Running a program without the debugger

Shift+F10 calls `run_program` in [`starting`](../crates/ui/src/starting.rs) and goes the same way as Shift+F9, but `launch` sends `DebugRequest::Run` without breakpoints.
The debugger's thread in the backend calls `start` in [`program_run`](../crates/backend/src/program_run.rs). It starts Python, Node or the built program itself in a group of its own,
and takes no debug adapter, because js-debug and lldb-dap stay attached even if they are told not to debug. The output, the end and Stop use the code of
[`test_run`](../crates/backend/src/test_run.rs). A built program prints into a terminal of its own on Unix, because into a pipe it would lose its last words in a crash.
`Debugger::is_plain` makes the panel leave out all that is about a debugger.

[`arguments`](../crates/ui/src/arguments.rs) keeps what the user has typed for each program in `arguments.json` of the state folder, which only the user can read.
`launch` turns it into single arguments with [`split_arguments`](../crates/text/src/arguments.rs), for both ways of starting. If a quote is open, nothing starts.

## From a click on a line number to variables on the screen

The section above tells what the backend does. This is the same program, seen from the window. It is one of several that
[`debugger`](../crates/ui/src/debugger.rs) sees one after the other, so it numbers them, and drops what belongs to an older one.

1. A click on a line number calls `toggle_breakpoint` in [`breakpoints`](../crates/ui/src/breakpoints.rs). A breakpoint is the place of the first letter
   in its line, so it goes along with every edit. `send_breakpoints` tells the backend if a program is running. The answer says for each one where it
   really is, or that it cannot stop there. Then its dot is only an outline. Undo brings back a breakpoint that an edit has taken away, because
   `breakpoints_follow` remembers those from before each undo step. The debugger counts the lines of the text at the start. When Undo has led back to
   that text, `look_for_return` sends the breakpoints again, and gives the paused line its colour back. The same happens when a tab is closed without saving.
2. Shift+F9 calls `start_debugging` in [`starting`](../crates/ui/src/starting.rs). A Python, JavaScript or TypeScript file is run as it is. For any other language the user
   chooses the built program, once. `save_and_start` saves everything first, because the debugger reads the files on disk, and reads the files again that have breakpoints
   but no tab. `go_on_starting` waits for both. If the file in front is newer than
   the built program, the user is asked what to do. Then `launch` sends `DebugRequest::Launch` with all breakpoints, and the panel opens. `Started` keeps the stamps of the files, so the panel can
   say later that a file has changed since.
3. `Event::Stopped` arrives, and `has_stopped` in [`paused`](../crates/ui/src/paused.rs) asks one question after the other: the functions that the program is in,
   the text of the first one that has a source file, or after an error of the first one in the open folder, its groups of variables, and what is in the groups that are open. What was open at the last stop is
   opened again. Each stop has a number, so an answer that comes after the next step leaves the debugger alone.
4. When all of it is there, `show_stop` makes one copy of it, and [`debug_panel`](../crates/ui/src/debug_panel.rs) draws that. Until then the panel goes on
   showing the last stop, for 200 ms at most. Otherwise it would flicker with every step.
   `go_to_paused_line` shows the file in front, unless `is_typing` says that the user is just writing something.
   `mark_paused_line` gives the line to its `Editor`, and [`drawing`](../crates/ui/src/drawing.rs) draws it in a colour of its own.
   A pending rename finishes before launch. After a file or folder moves, `Started` keeps both names until the program ends. Stack frames follow the new path.
   Breakpoint requests still use the path the debug adapter knew at launch.
5. F8 calls `step`. The line is no longer marked, because the program runs, and it goes on with 3. Values that differ from the last stop are marked.
6. Enter in the field above the variables calls `work_out` in [`evaluate`](../crates/ui/src/evaluate.rs), which sends `DebugRequest::Evaluate` for the chosen function. In `dap`, `work_out_typed` asks the adapter.
   `show_answer` puts the answer above the groups, as one more `Node`, and asks for all variables again, because the expression may have changed them.

What the program prints arrives as `Event::Output`. [`Printout`](../crates/ui/src/printout.rs) collects it, and changes the text on the screen every 60 ms at most.
[`Printed`](../crates/text/src/printed.rs) leaves out the codes for a terminal, and the oldest lines if it is more than a mebibyte. The rest is an `Editor` that nobody can type in.
A program can print faster than the window reads. So `start_backend` in [`backend`](../crates/ui/src/backend.rs) rests for a millisecond after four of work,
and keys and drawing get their turn. The pipe is full meanwhile, and the program waits.

## Running tests

The tests take the place of a debugged program, in the window and in the backend. So there is one Stop, one output, and one of the two at a time.

1. A `TestScope` says which tests are to run: all, those of a file, or what has a name in a file.
   Alt+Shift+F10 or the button calls `run_all_tests` in [`test_run`](../crates/ui/src/test_run.rs). `suits` compares the names at the top of the folder with what each
   tool needs. `ask_about_unsaved` asks what to do with unsaved files, and `start_chosen` in `starting` goes on as with a program: it saves, waits, and sends
   `DebugRequest::RunTests`. If the user leaves some files out, it saves nothing, but still waits for saves that are under way.
   A part of the tests begins at `run_tests`, with a `TestSelection` from `tests_around` for a sign or the caret, from the menu in Files, or from `chosen_tests` in the panel.
   It keeps a Rust module distinct from a function with the same name, also for a rerun. Indentation belongs to the declaration on its right.
   For Python, `tests_around` refuses a test if a later definition with the same name in the same block or an enclosing one replaces it.
   Definitions in separate branches of an `if` can still be chosen.
   Before launch, `go_on_starting` follows renames confirmed during a question or a save. The report keeps the names the tool used.
   To open a result or run it again, `follow_moves` applies the renames confirmed since launch. Cargo targets keep their reported names.
   For Rust, [`check_rust_tests`](../crates/ui/src/test_signs/rust.rs) asks rust-analyzer for `experimental/runnables` after the save.
   The language server's [`answer`](../crates/lsp/src/answer.rs) keeps only exact tests in this file. The window selects the ones inside the syntax
   node and sends their names and target. A module sign uses the exact cases inside the module, including tests made by macros.
   A function beside the module can have the same name and its own result. An external module or `include!` prevents a pass
   based on only one file. Stop cancels a pending launch. For a whole workspace, rust-analyzer only matches signs to results.
   A late answer can still fill a stopped report. `RustTests::Waiting` records which run asked, so a newer report never gets the old answer.
   For a file in conflict, `launch` records the stamp last seen on disk. The tests read that version even if the edits began with an older one.
2. The debugger's thread in the backend calls `Run::start_tests` in its own [`test_run`](../crates/backend/src/test_run.rs). `find_runner` looks for Cargo or Node in
   the user's `tools.json` and then on `PATH`, and asks `environment` for the Python. The answer is the command, or what is missing.
   `selection` turns the scope into one argument for pytest, such as `./tests/test_prices.py::test_total`. It refuses paths outside
   the open folder and paths containing `[` or `::`, since pytest would read those as part of a test selection.
   For Node, `TestSelection::for_runner` joins names with spaces only at the suite boundaries that the syntax tree or the reporter gave.
   `node_selection` trims the full name as JavaScript does and escapes it for a pattern. Node takes the path for a pattern too, so its signs are escaped.
3. The tests are a `Group`, like a commit, so that all they start can be ended with them. One thread passes on what they print, and another waits for their end or for Stop.
   After the tests end, `wait_for_output` allows a second for the pipe to close and at most one more mebibyte of text. Unless stopped, it discounts
   up to ten seconds spent sending output to a slow window. It keeps draining a detached child’s pipe after the cutoff without sending more to the window.
   It tells `DebugEnded` only after everything else, so nothing about these tests comes later.
   News goes to the window as for a program: `DebugStarted`, `Output`, `DebugEnded`. The backend adds a hint naming Python
   only if its entire output fits in 8 KiB and is the single line reporting that pytest is missing.
4. For pytest, `TestReport` in [`test_report`](../crates/backend/src/test_report.rs) first makes a private folder outside the project, with an empty file and our plugin
   [`superedit_pytest.py`](../crates/backend/src/superedit_pytest.py). A small `LOADER` runs its text, so that coverage does not take it for a
   file of the project. The command gets `-p superedit_pytest`, and the folder in `PYTHONPATH`. The plugin
   writes one line of JSON into that file for each test, and a thread reads along, every 60 ms, and sends `Event::Tests`. So nothing that a test prints can pass for a result.
   Stop keeps the results already sent. The reader ignores anything pytest or Node reports while shutting down.
   The [report reader](../crates/backend/src/test_report/reader.rs) keeps partial lines between reads and counts names and messages
   across batches. A malformed record stops the reader. If a message does not fit, a short notice takes its place.
   All that tells of tests in the plugin goes through `unnoticed`, so a mistake of ours ends the report and not the tests.
   If only a part of the tests was asked for, `pytest_collection` drops the paths that the project adds, for example in `addopts`. pytest would run these too.
   `End` is the last line. If it is missing, or something in the file is not from the plugin, the window never takes the results for all of them. `NoRoom` says that
   there were too many.
5. For Cargo, the thread that passes on the output is `read_cargo`, and [`cargo_tests`](../crates/backend/src/cargo_tests.rs) reads the results out of it. Cargo prints
   its own messages as text and names the programs in JSON. `read` matches these names to the headings above the tests. When the tests of a program agree with its
   summary, they are sent as `Event::Tests`, with a `Found` for just these. `panic_place` uses the package manifest to find the file in the open folder, before shortening the message. `tell_the_end` gives each program that could not be counted a line of its own. `End` comes
   only if every program was counted and the exit code agrees, and `NoRoom` as for pytest.
   For a selection, [`cargo_selection`](../crates/backend/src/test_run.rs) checks target and test names and builds the exact filters. The window keeps the chosen tests’ Cargo features from rust-analyzer for the run and any reruns. With features, Cargo selects that package alone. The root manifest tells which features need a package prefix with resolver 1. Only then may libtest report filtered tests. `selected` checks the whole
   exit status before keeping the chosen target's results and `test_run` tells how many of the requested names went missing.
   “All of it” for a harness that gave no names reruns the target. For a partial group with names, the window sends just those names.
6. Node shares the private folder, results file, limits and reader of pytest. `node_reporter` in [`environment`](../crates/backend/src/environment.rs)
   checks the configured command’s version. Node 21 and later expand patterns, so only those versions get escaped file names. When two active files could have registered a test, rerunning it repeats the original selection. If supported, `TestReport` adds
   [`node_tests.cjs`](../crates/backend/src/node_tests.cjs) beside the usual reporter. It follows starts and results in declaration order to put
   the parents' names before each test. When the name needs shortening, the reporter keeps every parent whose full name fits in
   1000 UTF-16 units. `around` gives their ends in bytes, because a name can contain ` > ` itself. If the reporter replaces an
   unpaired surrogate in the name, `name_repaired` tells the panel to offer the file instead of running the display name.
   Node tells about its files one after the other,
   so a test that a helper has made is listed under the first file that is not over. When no calling file is known, as with `--test-isolation=none`,
   the reporter sends `UnknownCaller` before the result. The panel then repeats the original selection for any row.
   A file that ends itself early can stay the first one until the next has its end. The final summary also counts files passed without tests. These get their own rows.
   A failed TODO suite is an expected failure. `is_suite` keeps it distinct from a test with the same outcome. Node counts only
   test cases in its summaries, and the panel looks for a repaired suite's results in its children.
   A file pass cannot confirm a case that started but never finished. The results must agree with the final summary and, when Node
   uses workers, the file summaries too, before the reporter writes `End`.
7. [`test_results`](../crates/ui/src/test_results.rs) sorts them by file, or by program, and counts them, and [`test_panel`](../crates/ui/src/test_panel.rs) draws the lines that are in view.
   `add_test_results` keeps the chosen line where it is on the screen.
   `Debugger::is_testing` says whether the tests or a program were started last. The results stay when a program is debugged after them.
8. `TestRun::end` puts the counts, or else the exit code, and the time into words, and `has_passed` alone decides about the tick. `look_at_tests` hears of each
   changed file, during the run and later. If it is neither as it was at the start nor something that the tools write themselves, the result is out of date.
   `look_at_edit` does the same for each edit, except in a file that was left out, and `watcher_has_stopped` if changes are not noticed any more. `TestRun::notes`
   puts what the user has to know in order, with that reason first.
   A directory named `htmlcov` can hold source files too. A change to `src/htmlcov/mod.rs` counts, while the generated
   pages, styles and scripts of a coverage.py 7 report do not make the result out of date.
9. [`test_signs`](../crates/ui/src/test_signs.rs) draws the signs beside the text. In each frame, `likely_tests` finds the tests in view in the tree that colours the text, and
   `rust_result` looks up each function by the exact names rust-analyzer gave it. A module also shows failures that only Cargo found
   below its path. When Cargo reports failures, a pass needs a known function in each target to identify the module's path.
   A function with the exact name of the module is a sibling and does not count.
   A Python name longer than 1000 characters including the classes has no sign, because a shortened name could run a different test.
   If a different file takes the old name, `TestPanel::still_here` keeps the old result out of the new file, even before the watcher reports the move.
   For Python and Node, `TestRun::became` looks each up by its file and name. `became` knows nothing about a file in `changed`. It calls
   a single test good at once, and a class, a suite or a test with several cases only if all of it was asked for and the tool came to its end. `can_be` compares the lines that the tool tells, because a file can have several tests of one name. A single test of Node must have run in its own place.
   `test_tool` decides by the name of a file for Python, and by `node:test` in its text for JavaScript and TypeScript.
   [`plain_text`](../crates/ui/src/test_signs/node_name.rs) reads a literal Node test name from the syntax tree. If it cannot tell the name,
   `offer_file` asks about running the whole file. The same goes for a suite whose full name exceeds 1000 UTF-16 units,
   including the separators, and for everything inside it. Calls that give a variable its value can also register a test.
   `tests_around` finds the test at the caret. If several share the line, `show_tests` fills the same box that also finds files.
   Node chooses by name. `TestSelection` keeps the file and line. `Buffer::line_between` follows the first and last nonblank characters
   from the earlier run to the current text, or back to the saved version when the user leaves edits out. Both must still be on one line.
   The window remembers the editor and its undo state when the user chooses a test. After the last save,
   `go_on_starting` follows confirmed renames and finds the line in the saved copy. If the tab closed, the window keeps
   the latest known stamp across runs. A first read after launch cannot rule out a change that the watcher has yet to report.
   Opening a tab, saving, reading for a breakpoint or receiving a watcher notice updates the stamp. If the watcher misses
   changes, the window forgets the stamps and fades the results. A rerun needs the editor's history to trace the line.
   If the line is lost, another test with the same name cannot earn its tick.
   There is a timing limit for a file first opened after the run. If another program changed it before that first read,
   a second write, a rename or a rerun before the notice arrives can hide the earlier change. Two tests with the same
   name at the same line in those versions can then be mistaken for one another.
   A suite reports itself only when its setup or cleanup fails. Until the report is complete, a missing parent could also
   be a test that has yet to finish. In that case Run again offers the file. When the parent has a result,
   the panel checks whether the child's line belongs to the reported suite or test.
   Only calls in a suite's callback inherit its name. A test or suite passed as an argument is registered alongside the caller.
   If another call on that line could have registered the child, or a call or name is unknown,
   the panel offers to rerun the file.
   `TestRun::others` says if other tests ran too.
10. One test can run under the debugger. `debug_test` and "Debug" in the panel take the same way with `TestSelection::is_debugged`, and `launch` sends `DebugRequest::DebugTest` with the breakpoints.
    `Debugger::uses_debugger` says that everything about breakpoints and pauses counts, as for a program, while `is_testing` keeps the results.
    In the backend, [`debugged_test`](../crates/backend/src/debugged_test.rs) takes the same command from `find_runner`, with the same `TestReport`, and gives it to `Session::launch`. So debugpy starts
    pytest. The thread `pass_on` lets all news of the session through, and tells what became of the test right before `DebugEnded`.
    `SUPEREDIT_DEBUGS` makes the plugin turn off what other plugins would do against the debugger, and show it the errors that pytest catches. If there are several tests, the plugin runs none and tells each as `NotRun`.
    Then `offer_found_tests` shows them in the panel, with the one in `TestRun::failed_before` chosen. `offer_known_tests` does so before a start, if the last run has told of them.

## Inside the backend

1. [`run`](../crates/backend/src/lib.rs) reads one message after the other. The `Dispatcher` gives each to the thread that does that kind
   of work and never waits for it. So the backend always notices when the interface goes away.
2. Requests to language servers, Git, the debugger, the tests and the local history can run code from the opened folder. The dispatcher refuses them until the user trusts it.
   When another folder is opened, or the same one without trust, the language servers and the debugged program or the tests are stopped, and their open
   questions are answered with that reason. Git still finishes what it was asked before. The answer to `OpenFolder` waits for none of this.
3. All answers go through one queue to the writer thread, which puts them on the pipe.
4. When the pipe from the interface ends, every thread finishes its work. After three seconds the backend stops waiting for them. Then `run_backend`
   ends what is left.

## Starting a terminal

`terminal_panel` in [`terminal_panel`](../crates/ui/src/terminal_panel.rs) opens the panel. If it has no tab yet, `new_terminal` asks for trust in the folder
and then for a shell. Nothing else does, so no shell starts by itself. The answer, `TerminalStarted`, gives the tab its name.

`StartTerminal` asks for the user's shell in the open folder. `Dispatcher::tool_request` refuses it without trust. Otherwise
[`Terminals::start`](../crates/backend/src/terminal/control.rs) gives it a worker, a thread of its own, and the number of the request names the terminal from then on.
`check_place` makes sure that no link to another folder has taken the place of the one that the user trusts.

`for_terminal` in [`environment`](../crates/backend/src/environment.rs) says what the shell gets: the folders of the project's Python and of the user's own Zig at
the start of `PATH`. A Zig chosen for the folder or in `tools.json` keeps its place even if it was already first when superedit started.
If the shell cannot find that Zig as `zig`, for example because its name includes a version, or if the Python environment is broken,
`TerminalStarted` says why. The user may need this very shell to repair it.
The Rust of the project is left to rustup, which looks at its pin at each call. A choice in `RUSTUP_TOOLCHAIN` would also count after a change of the pin.

The user's own settings, such as `.bashrc`, run when the shell starts and often put other folders in front: pyenv and conda do, and so does
every login shell on a Mac. On Linux and macOS, [`keep_first`](../crates/backend/src/terminal/order.rs) has the shell put the project's folders first again
after those settings, each of them once. `VIRTUAL_ENV` or conda's `CONDA_PREFIX` names the project's environment again too, if the settings
chose another one: the Python that is found first and the environment that `uv pip install` writes into must be the same. A prompt that still
shows the other name is left alone, and so is all else that conda sets. It adds no prompt, hook, alias or history.

- bash starts with `--rcfile` and a file of ours, which reads `~/.bashrc` and then orders the folders. On a Mac the shell of a terminal is a
  login shell, and a login bash reads no file of ours. So it starts as a plain one, and our file reads `/etc/profile` and the first of
  `~/.bash_profile`, `~/.bash_login` and `~/.profile`. Three things differ: `shopt login_shell` says `off`, `logout` answers
  ``not login shell: use `exit'``, and `~/.bash_logout` is not read at the end.
- zsh finds our `.zshenv` through `ZDOTDIR`. That file gives `ZDOTDIR` back at once and reads the user's `.zshenv`. zsh reads all later files
  itself, so its history and completion files stay where they were. `sched` orders the folders once, just before the first prompt and
  after its hooks. So at that prompt our order also wins over a hook such as direnv's, and at the later ones the hook's order does.
  If `/etc/zshenv` or `/etc/zsh/zshenv` names `ZDOTDIR` outside a whole-line comment, the system may choose the folder of the user's
  settings there, and zsh starts as it always did. A file that one of them reads in turn is not looked at.
- fish gets the same as a command, with `-C`.

Our files lie in the folder `superedit-` with the user's number, in `XDG_RUNTIME_DIR` or else where temporary files go. Nobody else may be
able to change that folder, or another user could put commands for the shell there. If it is not so, or a file cannot be written, the shell
starts without our part. Any other shell, such as nu or tcsh, starts as it always did, and then the user's settings decide the order.
They also decide it in a shell that is started inside the first one or in its place, and when a tool sets `PATH` before each prompt, as direnv does.
If the settings make `PATH` or one of the two names read-only, all of them stay as they are. A project without tools of its own changes nothing in how the shell starts.

### On Unix

[superedit](../crates/app/src/main.rs) is also the [starter](../crates/backend/src/terminal.rs), with `--terminal-child`.

1. `start` checks that the folder is inside the project and holds it open. The child enters it, checks its name and
   file number, turns off echo and says it is ready. The worker gives the session number to `register`.
2. [`Control::register`](../crates/backend/src/terminal/control.rs) sends `TerminalSession`. Both processes check that
   the starter is a child of this backend and leads its own session. They keep its start time and, on Linux, a handle
   to the process. The interface's reading thread sends `Registered` before handing the message to the window.
   Stop, another folder and less trust set a flag and close the worker's socket. `start` looks at the flag last, so the shell never runs then.
3. Only after registration may the child go on. It restores the terminal settings and checks the folder again.
   It then becomes the shell or another program, keeping its process number. The arguments stay separate.
4. [`Terminal::wait`](../crates/backend/src/terminal/unix.rs) waits for commands, input space, output and the end of
   the program. It can still read the last output after exit.
   Once every program has closed the terminal, that is the end: what one of them prints after opening it again is lost.
   The system keeps the process number reserved until the worker lets go of the terminal. `Running` compares the
   leader's name with the shell that was requested and with other shells, so it notices another program there even
   before the first key. The user's first key records the numbers and start times of the prompt's helpers. Later helpers and
   direct launches count as work.
5. On Stop or shell exit, [`end_sessions`](../crates/backend/src/terminal/session.rs) finds all jobs in the session,
   even those in other groups. It sends HUP and CONT so a suspended editor can save. After a second it kills what
   remains, looks again for new children and reports any survivors by name. `TerminalEnded` removes the record.
   If either process dies first, the other does this for all recorded sessions together. A program that starts a
   session of its own with `setsid` stays alive.

### On Windows

1. [`start`](../crates/backend/src/terminal/windows.rs) starts [superedit](../crates/app/src/main.rs) as
   `--terminal-host` in the installation folder. The host waits on a private pipe. The backend puts it in a new
   Windows job inside its own job. The interface need not register a session. Stop can cancel the start before the launch
   message goes out and while the backend waits for the answer.
2. The backend holds the approved folder and any separate working folder open through launch. If a link redirects either
   path, the message names the real folder to open. A mounted disk keeps its folder and a mapped drive keeps its letter.
   The host starts Windows PowerShell from the system directory or runs the requested program directly.
   Only that program gets the project settings. Alacritty quotes its arguments.
3. `Terminal::wait` can request one read and one write at a time. A thread wakes the host for these requests and
   for changes of size. During startup the last resize takes effect when the shell is ready. Early keys are ignored.
   The host sleeps between requests, console activity and exit. A zero read can mean more is coming,
   so after exit the host waits for 250 ms of quiet. Time with reads paused does not count.
4. `programs` checks only this job. The first input records the prompt's helpers by number and start time.
   A program that has already ended can lose its name during the check and is left out.
5. On Stop the host leaves first, so console programs get up to a second to save before the backend closes
   the job. If the backend dies, Windows closes the job immediately. If the interface dies, Windows ends the outer job too.
6. When the shell exits, `Running` still answers while the worker reads the last output. After each second of
   reading, excluding pauses for the window, it checks for programs in the job. If any remain, it names them and
   stops as above. Closing the console to let them save also ends reading, so the message warns of possible lost output.

## Typing into a terminal and reading from it

While a program takes the keys, `takes_keys` gives the whole window the name `Terminal` in place of `Workspace`, so [`keys`](../crates/ui/src/keys.rs) finds only the few
shortcuts that work there. All other keys go to [`typing`](../crates/ui/src/terminal_panel/typing.rs). `bytes_of` turns those with a name, and those with Ctrl or Alt, into what xterm
sends for them. A program can ask for other bytes. The thread that keeps the rows reads that, and `Terminal::mode` says it.
Text comes from the system through `replace_text_in_range`, as in the editor. Until an input method commits it, `composing` holds it and
[`drawing`](../crates/ui/src/terminal_panel/drawing.rs) shows it at the cursor. The input method knows nothing of tabs, so it stays there when another tab comes to the front.
`paste_in_terminal` in [`pasting`](../crates/ui/src/terminal_panel/pasting.rs) puts the marks around a text if the program has asked for them, and otherwise asks the user about line breaks.
The program may have asked in output that is not read yet, so `Terminal::newest_mode` waits until it is. Nothing else on the window's thread waits for that of a terminal. It usually takes
about a millisecond, because the backend sends only 256 KiB ahead, and never more than `LONGEST_WAIT`. After that nothing is pasted, and a question says so, which also catches an Enter that was meant for the text. A key that comes meanwhile waits in the queue of the system.
All of them end in `type_in_terminal`, which sends one `Input` for each key or paste.
`type_in_terminal` also scrolls to the end. On a press or drag, [`mouse`](../crates/ui/src/terminal_panel/mouse.rs) sends the cell
and the picture the user saw to the terminal thread. `painted_point` follows the row into history, even when the history is full,
and checks for a row that stayed put. A press on replaced or ambiguous text selects nothing. If the program printed more
before a drag reached the thread, `check_span` checks the visible rows between the two ends too. A word or line may have
grown below the old picture. Only text already selected there can stay, because `watch_selection` has checked it.
The thread supplies the selected text.
A new copy or cut cancels the pending clipboard task, even across views.
The Linux primary selection has its own task. While the button is down, `Drag` scrolls again and again if the mouse is beyond the edge.
Switching or closing the active terminal ends the drag. The thumb of its scrollbar is in [`scrollbar`](../crates/ui/src/scrollbar.rs). One that fills its strip stays still.
At each drawing, `note_terminal_focus` tells every terminal whether it has the keyboard. A program that has asked hears of a change in an `Answer`.

`Control::serve` in [`control`](../crates/backend/src/terminal/control.rs) is the whole life of the worker, and `step` is one round of it: do what the window asked for,
then wait for the next thing. The dispatcher queues commands and wakes the worker through a Unix socket or a Windows channel.
One wakeup is enough for all waiting commands. Closing the connection cancels the start or wakes a running terminal.

1. `Input` holds the bytes of a key or a paste, and `Answer` what the terminal itself tells a program that asks. They go to the end of one queue, and the program gets them in that order. If it does not read, at most 1 MiB waits.
   What does not fit is refused as a whole, and for `Input`, `InputRefused` says so. Stop goes before all input that still waits.
2. `TerminalOutput` holds what the program printed, up to 32 KiB. The bytes cross the pipe as a list of numbers in the JSON. A second thread sends them, so the worker
   never waits for a slow window.
3. The window says with `Parsed` how far it has got. [`Flow`](../crates/backend/src/terminal/flow.rs) counts what it has not confirmed. At 256 KiB or 16 messages the
   worker stops reading, and the program has to wait. Nothing is lost. Input, a new size and Stop still work.
4. What still waits in the backend when it sees the end of the shell is never written. On Windows the worker reads until quiet unless it has to stop a program as above.
   On Unix it reads while ending the session, since a program that saves its work may need to print. After Stop that output is discarded.
   After a normal exit on Unix, the worker keeps up to 1 MiB of final output while the window catches up. On Windows it pauses reading at the usual limit.
   On a Mac the system takes the terminal away from such jobs when the shell ends, so they still get their time but cannot print.
5. `TerminalEnded` comes last, with the exit code of the shell. If a program with a Unix session of its own still holds the terminal open, the output ends once it
   has been quiet for a quarter of a second. Time in which the window was behind does not count.
   If the worker reaches the 1 MiB shutdown limit before it sees the end of the output, the reason says so.
   It reports lost output only when it discarded bytes. It also names a signal that has ended the shell.
   On Unix, when the window has no room, `send_tail` calls `Terminal::wait` with empty buffers so only a command or the timeout wakes it.
6. A size or a position that cannot be right ends its own terminal and no other.

## Closing a tab or the window while a program runs in a terminal

1. "×" on a tab calls `end` in [`ending`](../crates/ui/src/terminal_panel/ending.rs) with `Ending::Tab`. When the window should close, `may_close` in
   [`workspace`](../crates/ui/src/workspace.rs) first asks about a commit, a switch, a pull or a push that still runs, then `may_end` with `Ending::Window`. `may_lose_texts` comes last.
   If a new check starts while the question is open, "Discard" leaves the text alone until the window can ask again.
   If a shell starts while a question is open, `has_new_shell` makes "Save", "Discard", "End" and "End anyway" check again before closing.
2. `may_end` lets both close at once if no shell runs there. Otherwise it sends `Running` and waits for two seconds at most. The backend looks for programs in the session of each shell, without
   those that the prompt had started before the first key. A save that finishes while the check is under way cannot close the window.
3. `ask_to_end` closes if there are none, or if the shells are gone by now, as they are after the end of the backend. Otherwise it asks. `end_now` removes the tab,
   or asks about the texts before `leave` removes the window or opens the next folder. After "End" it does not wait for a save that is under way.
4. "Cancel" also ends a check that has begun under the question. An edit in the meantime ends the wish to close, as for saves, in `stop_closing`.
   Starting a shell, composing text or sending input calls `keep_terminal`. This cancels a check for that tab or the window. Another tab may still close.
   Checking whether a terminal tab can close cancels a window close that was waiting for a save.

## From the output of a program to a picture of it

This part is in the window's process.

1. Each [`Terminal`](../crates/ui/src/terminal.rs) has a thread. `Terminal::print` hands it the bytes of a `TerminalOutput` and returns at once, so the window
   never waits, however much is printed. The thread confirms each piece with `Parsed` when it is done with it, also if nobody looks at the terminal.
2. [`Screen`](../crates/ui/src/terminal/screen.rs) turns the bytes into rows. `decode` keeps the start of an unfinished character for the next piece, and puts a sign
   in place of each invalid part. `advance` leaves out titles and the like above 4 KiB. It passes commands to alacritty_terminal one at a time,
   so the parser sees the end of one update before it reads the command that starts the next.
3. `Limited` stands between its parser and its rows. A character gets at most eight signs such as accents, and links and the clipboard are left out. Both screens and
   the history have at most a million cells together. How many rows of history that leaves is worked out again for each size.
4. If a program asks something, such as where the cursor is or which colour the background has, the thread sends an `Answer` before it confirms the output.
   A selection moves with its rows. `Screen::watch_selection` compares its text before and after each piece, and drops it if that is another one.
5. After each piece, `Worker::show` makes a `Picture` of the rows that the user looks at, but only if something has changed and the window has taken the last one with
   `Terminal::picture`. So there is at most one for each time that the window draws, and none while the terminal is hidden. After that, the window first gets
   an old picture, and a signal once the new one is there. If a program says that it is in the middle of an update, the rows stay as they were, for at most 150 ms.
6. `Terminal::resize` only notes the size. The thread takes the newest one before it goes on, changes the rows and sends it to the backend.
   It says each size only once, so the backend keeps one that comes while the shell still starts, in the queue of the worker. `Screen::resize` halves the width at most, again and
   again, because alacritty_terminal splits all rows before it drops the oldest.
7. `Terminal::finish` notes whether the shell has exited or the backend is gone. The last picture stays, and it still follows the size and the theme.
8. A signal has the window draw again. `draw_terminal` in [`drawing`](../crates/ui/src/terminal_panel/drawing.rs) paints first what is behind the
   characters, then the characters, and the cursor last. Plain text is drawn a run at a time. Any other character is drawn alone in its own cell, since another font may have other widths.
   `paint_shape` draws lines, blocks and the arrows of some prompts itself. `LINES` says for each sign what line goes to each side. While drawing, `fit_terminal` sees how many cells fit and tells `Terminal::resize`.
9. `show_terminal` takes the old picture of a terminal that was hidden, so that a new one is made before the window is drawn. On a very busy computer the old one
   can still show for a moment, until the thread has made the new one.

## Saving a file

1. `Workspace::save` sends `Save` with the whole text and the stamp of the file as it last saw it. If a save of this document is under way,
   `Document::start_save` keeps the text as it is now, to be sent after that one's answer. A new document first gets a place, which the user
   chooses in the dialog that `ask_for_path` in [`workspace`](../crates/ui/src/workspace.rs) opens. While that is open, no second one opens for the
   same document, and it is not saved. If the backend has not answered after a second, a line in the window says that saving takes long.
2. The backend saves on a thread of its own, so a save waits only for other saves, and not until a large folder was read.
   [`save`](../crates/backend/src/save.rs) follows links to the real file, once: `RealPlace::of` finds it, and all that follows works there.
   If that file already holds the text, there is nothing to do. This happens when the interface repeats a save because the backend
   died before it answered.
3. If the stamp of the file is not the expected one, another program changed it. Then the answer is `Conflict` and nothing is written.
   A file that has grown too large is an error, because its stamp covers only the start. `Stamp::of_file` in
   [`stamp`](../crates/protocol/src/stamp.rs) makes the stamp, here and wherever else a file is read: from its content, and from its real
   place too if the file is a link or a folder on the way to it is one. So a file that became a link to another file with the same
   text has changed. The window hears of it, and a save that did not know it is a conflict and not a change to that other file.
   Every reader finds the real place first, reads there and makes the stamp of that place, and the save does the same with what it
   writes. Nobody looks up the path a second time, so a link that turns in that moment cannot give a file the stamp of another one:
   the next save finds another place than its stamp names, and is a conflict.
   The real place can itself get a link while the save runs: where the file was, or where a folder above it was. So each look ends
   by finding the place of the real file again, and a place that is another one by now is a `Conflict` too. Otherwise the swap
   would take the link away, or go through it to another file.
4. Otherwise it writes the text to a temporary file beside the real one, with the same group and permissions.
   [`temporary_save_name`](../crates/protocol/src/lib.rs) gives it a name such as `.main.rs.superedit-0`. The tree, file picker,
   local history and test results use `is_temporary_save` to recognise that name, looking only at the last part of the path.
5. It looks at the file once more, as in steps 2 and 3. Then the temporary file takes the real one's name in one step. Whoever looks sees the old file or the
   new one, never a mix.
6. If anything goes wrong, all of this is repeated from step 2 for about a second. Another program may block a file for a moment, and may
   change it meanwhile.
7. The interface notes in `Document::end_save` which version is on disk. If more was typed since, the document stays unsaved and its journal starts again
   from the new file. Otherwise the journal is deleted. If another text was to be saved meanwhile, that is sent now, and there is a journal until
   it is answered too. If the first save did not work, the other text is not sent.
   From the moment a save is sent until the file is saved or read, no version counts as saved, because nobody knows what the file holds.
   If it did not work, `save_error` in the `Document` keeps the reason, and a line in the window shows it with two buttons. "Retry" saves the text as it is now.
   "Save as" opens the dialog of step 1, also for a document that has a file. Once the user has chosen, `forget_place` makes it a new document,
   so what is known about the old file stays there, also its breakpoints, and then it is saved like any other new one. The dialog does not open during a save. While it is open, the text is not saved, the line says so, and no program starts. The text stays unsaved, with its journal, until a save works.
8. After a `Conflict`, the interface reads the file again and lets the user choose between the two texts, or [compare them](#comparing-with-the-file-on-disk). "Save mine" is a new save that expects
   what the file holds now, so a third version is not overwritten either. If the user cancels, a new document loses its place, and the next save asks for another one.
9. If a tab or the window waits for the save before it closes, `go_on_closing` closes it now. Any edit, any failure, any other answer
   of the user and a new question about closing end that in `stop_closing`.

## Noticing changes by other programs

1. `OpenFolder` starts [`watch`](../crates/backend/src/watch.rs) on a thread of its own. A `Tool` event for the "file watcher"
   says whether changes will be noticed, and then the answer `Done` means that the start is over.
2. The system only says where something happened. After a short pause, `look_at` finds out what is there now. Everything inside a new
   folder counts as new.
3. The interface gets `DirChanged` for each folder with other entries, and `FileChanged` with a new stamp, or with none if the path is gone.
   If a whole folder is gone, or something else took its place, only the folder may be named. What is there now is reported after that.
4. If the system had more changes to report than it can keep, `start_again` watches everything anew and sends `ChangesMissed`. Then `look_at_everything` in
   [`workspace`](../crates/ui/src/workspace.rs) has all open files read and all open folders listed again. The same happens each time the window gets the
   keyboard, because nobody reports what another computer changes on a disk in the network.
   If changes cannot be seen, a `Tool` event for the "file watcher" says so. It also does when the open folder is gone.
   If the folder comes back, it is watched only after the interface opens it again.
5. The interface does not believe the news. `file_changed` in [`workspace`](../crates/ui/src/workspace.rs) only has the file read again, after the answer to
   a save if there is one under way. If a save was sent while the file was being read, it is read once more, because the answer may be the text from
   before the save. So it does not matter if news is late or repeated, or says for a moment that a file is gone.
6. `Document::file_was_read` compares. A text without unsaved edits follows the file as a single edit, which Undo takes back. Otherwise there is a
   conflict, and the user chooses. From then on the text never follows by itself, even if Undo makes it the saved one again, because Redo would lose the rest.

## Comparing with the file on disk

1. "Compare", in the line about a conflict and in its question, calls `compare` in [`two_texts`](../crates/ui/src/two_texts.rs). It shows the same tab
   as for [what Git says](#staging-part-of-a-file). Its `Source` tells the two apart, and there is one such tab for both.
2. `look_at_compared` has the file read again when that tab comes to the front, and after each edit and each save. News of the file does the same as always.
   So each answer passes through `Document::file_was_read` first, which ends the conflict once both texts are the same.
3. The answer then goes to `compare_with`. On another thread, `compare` finds the lines that differ. It makes hunks of them, as if they came from Git, and for each
   one the edit that brings the text of the file into the document.
4. The view says which button was pressed, and `wished_of_disk` does it. "Take theirs" makes the edit, as typing would, so Undo works. "Use all of theirs" and
   "Save mine" do what the answers of the question do. If the text has changed since it was compared, or `has_file` says that the file has, nothing happens,
   because the view is about to show something else. A save names the file that was shown, so one that nobody has heard of yet is not overwritten either.
   Ctrl+S does the same as in the document, under the same condition for the file.
5. The tab goes when its document is closed or loses its place, in `leave_file`. It also goes when the file is too large or no text any more, because then
   there is no whole text to take, and a save would be refused. Each time its document comes to the front, and a line about the file says why.

## Asking a language server

A language server is a separate program that knows one programming language. The backend runs one for each language in use,
and two for Python: ty is asked questions, and Ruff finds problems, offers fixes for them and reformats. [`language_servers`](../crates/protocol/src/servers.rs) lists them.
As an example, someone renames a function in a Rust file.

1. The interface sends each text it opens or changes as `Sync`. [`Language`](../crates/backend/src/language.rs) sees by the ending of the name
   that the file is Rust, and puts the text into the `Inbox` of `rust-analyzer`. If older text of the same document is still there, this replaces it.
   A Python text goes into two.
2. Each server has a thread, which runs [`Server`](../crates/backend/src/language/server.rs). It takes everything out of its inbox at once.
   The first text in a folder that the user trusts makes it look for `rust-analyzer` and call [`Client::start`](../crates/lsp/src/lib.rs).
   If the program is not there, the user is told once how to install it.
3. The question arrives as `Request::Language`. If the server has ended meanwhile, `start_if_needed` starts another one first, unless three in a row ended
   without answering or reporting anything. Before a rename, `prepare_rename` looks through the whole folder and tells the server what changed on disk,
   because the watcher needs a moment for that. C, C++ and Zig also get a new server, because theirs lose track of files.
   Then `Client::request` passes on the question: this place, this new name.
4. The rest happens in the thread of a [`Session`](../crates/lsp/src/session.rs). [`Process`](../crates/lsp/src/process.rs) moves the bytes, on threads of its own.
   The session puts the question in `waiting`. A server that is asked for a rename too early misses files without a word, so
   [`Server`](../crates/lsp/src/server.rs) decides when this one is ready. That is the part where the servers differ most.
5. When it is time, the question moves to `calls` and goes to the server. Whatever happens now, it gets exactly one answer:
   the server's, or the reason why there is none.
6. The server answers with a list of places. [`answer::read`](../crates/lsp/src/answer.rs) checks that each exists in the current text of its file,
   and refuses the whole answer otherwise. The session also refuses it if one of those files has changed since the question.
7. `pass_on` in `Server` sends the answer to the interface: the edits of each file, together with the version of the text they belong to.
   If one of the files is no longer as it was when `prepare_rename` looked, the answer is `Stale` instead.
   If the server could not see the whole project, a warning says so. The note that other parts of the open folder may have been missed
   comes only the first time.

The user can give up while they wait. `ask_patiently` in [`tools`](../crates/ui/src/tools.rs) notes each question as `Awaited`, and after two seconds
`slow_questions` gives it a line with "Cancel" and "Start rust-analyzer again". `forget_question` drops it in the interface at once, because some
servers answer all the same, and sends `Cancel`. The session tells the server, or never asks if the question still waits. The same happens when the task
that waits is dropped, and in `forget_unwanted_questions` before each drawing when the user has gone on from where they asked.
"Start again" sends `RestartTool`. `Language::restart` has the server stopped, forgets how often it has ended, and starts it with the newest texts, which the
backend keeps. If that one ends too often as well, it stays stopped.

Before starting a server, [`environment`](../crates/backend/src/environment.rs) checks the tools in the open folder.
`tool_version` takes the first word after the expected prefix if it starts with an ASCII digit. Python can add a distribution
name after the version. Zig and ZLS give no prefix and their version numbers are then checked by `semver`.
For [Rust](../crates/backend/src/environment/rust.rs) it asks rustup which toolchain is active there. The server and the Cargo it runs
get that choice in `RUSTUP_TOOLCHAIN`, with automatic installation turned off. If rust-analyzer is a link to rustup, it checks the
component before starting the server. An explicit `rustup run` keeps the toolchain the user chose.
A standalone server works without rustup. If a toolchain file in the open folder or above it cannot be followed, a notice names the file.
A pin above the open folder is outside the watch, so reopen the folder after changing it.
For [Zig](../crates/backend/src/environment/zig.rs) it compares the releases of Zig and ZLS and checks the minimum in `build.zig.zon`.
ZLS keeps its own settings for `zig`. If the executable has another name, the first message to ZLS gives its path.
A version warning leaves ZLS available.
Each check gets ten seconds and reports its process group for cleanup. It stops if the folder changes or loses trust.
One failed start answers all questions that waited for it.

What the user chose for a language comes before all of that. [`environments`](../crates/ui/src/environments.rs) in the interface keeps it
for each folder in `environments.json` of the state folder, and sends it with every `OpenFolder`, so a backend that was started again never
starts a server with other tools. The bar asks with `Environment` what the language of the file in front uses. `offers` in `environment`
answers on a thread of its own: what is used, or why it cannot be, and what else there is. The box is the `Picker` of "Going to a file".
`take_offer` writes the choice down and sends `ChooseEnvironment`. The `Dispatcher` puts it into `Chosen`, the map shared by
tool searches and new terminals. Each folder opening gets a fresh map so a search or shell still starting keeps the old folder's
choices. The dispatcher sends a snapshot of those choices with each folder opening or choice change to the language servers,
so a queued start uses the choices of its folder. It sends the folder and its Python choice together to the debugger, so a queued
program or test keeps the choice even if another folder opens. `Language::chose` starts the server of that language again, even if it
failed too often or is still starting. `Inbox::wants_another_start` gives up a start that nobody wants any more. Only the newest
`Environment` is answered. An older one ends as outdated, because it may not know the newest choice, and the interface asks again.
The backend looks at the disk only when asked, so the interface asks again when a file changes that decides it, such as
`rust-toolchain.toml`, `.venv` or the chosen program itself. If what was chosen is gone, the failure says so and how to choose again.
The debugger's thread cannot ask a chosen Python before a start, which would hold up Stop. So `launch` in
[`starting`](../crates/ui/src/starting.rs) asks `unusable_python` what the bar knows, starts nothing if that is a reason, and has it asked again.

The servers must also hear what happens on the disk. The watcher and our own saves report it to `Language::changed_on_disk`. If a whole folder went away,
only its name is known, so [`KnownFiles`](../crates/backend/src/language/known_files.rs) says which files were in it, and how each one was. After changes that were missed, the servers are started again.
A change to `rust-toolchain` or `rust-toolchain.toml` in the open folder restarts rust-analyzer, and one to `build.zig.zon` restarts ZLS.
A change of Python environment restarts ty. While one is being made or deleted, it is broken for a moment, so `handle` waits with that for the next change, text or question.

Problems in the code take a shorter way: the server sends them, or the session asks for them after each change, and the interface gets the new list.
It also hears which version of the text the server has reported on, even if there is no problem.

A `Tool` event says when a server starts or loads the project, is ready, stops or is missing. [`tools`](../crates/ui/src/tools.rs) shows that in the status bar, or as a line
that the user has to dismiss only once.
