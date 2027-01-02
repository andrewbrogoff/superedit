# Look and feel

superedit should feel familiar to people who come from another IDE, above all from JetBrains' tools: everything is where they expect it, and the shortcuts are the ones they know.
But it looks like itself. The colours, the icons, the shape of the tabs and the names are our own, and no part of them is taken from another IDE.
All three council members approved this plan. [design.md](design.md) says how everything else is built.

## The window
From top to bottom:
- **Bar**: the button for all commands, the project and the branch at the left, the debugger at the right: the program, what it does, and the buttons to start and stop it.
  A click on the program's name chooses another one. Without a branch, the bar names the commit.
  A click on the branch opens the list of branches, in a box as for going to a file: the current one and those used last come first, and the remote ones last.
  Typing filters, the exact name comes first, and Enter switches. "New branch…" asks for a name and makes a branch from the current commit. It is the first line of the whole list,
  and the last one behind what fits. A branch that another folder has checked out says where, and cannot be taken. Taking a remote one makes the local branch that follows it.
  If Git refuses, a panel at the bottom shows its reason and the files, and nothing is put away or overwritten. If text is not saved, the window asks before it switches: the text stays
  in its tab, and saving it over a file that is another one by now asks as always. What is saved, made, renamed or deleted during a switch waits until it is over. A switch that takes more than a second has a line with "Stop".
  Branches are not deleted, renamed or merged here. Fetch, Pull and Push are in the panel Changes.
  Beside the program, the bar names the tools that the language of the file in front uses in this folder, such as "Python · .venv",
  "Python · no environment" or "Rust · 1.95.0". A click on that opens a box as for going to a file: "Automatic" first, then what was
  found, each with its version. Below the list stand the whole path of the chosen line and why it would be taken. Typing filters by
  name and version, and the line with exactly the typed name comes first. A path can be typed or pasted instead: a whole one, one
  from the open folder, or one that begins with `~`. A choice counts at once, also for the next tests, program and terminal, and is
  kept for the folder, outside the project. Rust is the exception: Cargo's tests and the terminal get the toolchain that rustup
  finds for the folder, because a name given to a shell would go with it into the next project, and a Cargo that is not rustup's
  would ignore it without a word. Taking the one that is used already changes nothing. If a choice cannot be used later, the bar
  says so with a mark and the box says why. Nothing else is taken in its place. While the bar says that of a chosen Python, neither
  the tests nor a Python program start: the message gives the reason, and the Python is asked again for the next try. A start
  that comes before the answer is not held up. Without trust nothing is looked for, and the box says that. If the file of the choices
  cannot be read, a line above the bar says so.
  The system draws the title bar above it. GNOME on Wayland draws none for us, so there we draw a row with the title and the buttons.
- **Stripe** at the left edge: one icon for each panel, `Files`, `Changes` and `History` above, `Search`, `Tests`, `Debug`, `Problems` and `Terminal` below. The open ones have a filled shape behind them. An icon comes with its panel.
- **Files** beside the stripe: a title with "+" for a new file, the tree, and an edge to drag. One click selects, two open.
  The file in front is chosen here whenever another one comes to the front, and the folders around it open. While the keyboard is in Files, nothing moves by itself.
  Typing goes to the next name that begins with these letters. What "go to file" leaves out, such as what Git ignores and `.git`, is faint.
  Right-click a row for its commands. New files go in the selected folder or beside the selected file. Enter a path like `src/main.rs`
  to make missing folders too, or end with `/` for a folder alone. A new file opens. Rename selects up to the last dot and can move
  the entry into another existing folder. The field above the list says which name or folder is meant. Enter confirms and Escape cancels.
  If the system refuses a name, it stays in the field for correction unless the user has gone on.
  Moving to the trash asks first, with the whole path. Only tabs for files moved to the trash close, and any with unsaved text stay open.
  On Linux the trash must be private to the user and on the same disk as the file. A folder such as `.Trash-1000` can show in Files
  if the project is the whole disk. Some removable drives give every folder public permissions, so the trash cannot be used there.
  If there is no usable trash, the file stays in place and a line says why.
  "Leave out of the history…" asks as the panel History does, for any file or folder here. If that panel is not shown, a line says when it is done.
- **Changes** in the same place: what is staged, what else has changed, and the message for the next commit at the bottom. Each file has a letter: A is new, M is
  changed, D is gone, and ! is in conflict. A file can be in both groups. Two clicks show what has changed in it, as a tab behind all documents.
  A change is a run of lines that were removed or added together. One unchanged line is enough to make two changes, and each has its own button.
  The arrow on the chosen line, if its file is changed or deleted, or Ctrl+Alt+Z, undoes all its changes that are not staged: the file goes back to what is staged of it, or else to the last
  commit. Before the one question, the local history records the file. The question says that the panel History has the text for up to 30 days, or why it cannot be found again, and it
  names text that is not saved, which one Undo in the tab brings back. Another window that clears the history while Git still works out the old text is not noticed. If the file has changed since the question, nothing happens. A new file has no arrow, because Git has nothing
  to go back to, nor has one in conflict. Of a renamed file, the old name comes back and the new one stays. Links, submodules and files over 8 MiB are refused, with the reason.
  In that tab, "Stage" and "Stage file" stage what it shows, or nothing if the file has changed since. In the list, which shows only names, staging a file means the
  file as it is now. If lines are marked in that tab, the button says "Stage 3 lines", at the top and on each change with marked lines, and Space does the same.
  Any part of a line is enough, and Shift+Down and then Shift+Up mark a single one. Old and new lines between the marks count alike, and unchanged ones do no harm. A change without marks keeps its "Stage".
  If a change has as many new as old lines, the first takes the place of the first, and so on, and both go together. Otherwise only marked lines go, and the
  old ones that are left stay above the new ones. But whoever marks all new lines of a change also takes the old ones that they replace. A bar at the left shows each line that goes.
  Files that could not be staged are named, also those that would drop what is staged of another file. A file in conflict asks first if it
  still has the marks in it, or cannot be read.
  If a file came into conflict and the list did not show that yet, nothing is staged or unstaged, and the window says why.
  A commit takes what the panel shows, or is not made: if the branch or what is staged has changed, the window says so and keeps the message.
  It does the same if the tab in front still shows something older than the list. While files are
  being staged, the panel says "Changing what is staged…" and does not commit. "Stage all" is above its text, so that a second click never hits "Commit", which comes below it.
  A click counts only if the list, or the content of the tab, is still the one that was there when the button went down.
  A click on "Commit" counts as long as the branch and what is staged are the same. After a commit, the status bar shows the first line of its message.
  While Git works, the panel says for how long. After a second it also has the button "Stop", because a hook can hang. The hook gets five seconds to end, as after
  Ctrl+C in a terminal. Then the window says whether the commit was made, or that nobody knows, and shows what was printed. What a hook has set free on purpose, such as with
  `setsid`, goes on. Managers of hooks, such as pre-commit and lint-staged, put away the changes that are not staged while the hooks run, and bring them back when they are stopped,
  also when the window is closed during a commit. On Windows, or if they need more than five seconds, or three when the window is closed, they are ended before that. A stop can
  also come in the very moment in which they put the changes back. Then these are in the patch or the stash of the manager, which mostly prints where.
  Beside the title are Fetch, Pull and Push. The line below says how far the branch is from the remote one that it follows, as of the last fetch: "2 ahead, 3 behind origin/main",
  "Not fetched: origin/main", or "No remote branch". Nothing is fetched, pulled or pushed without a press. All three run beside everything else, also beside a commit or a switch.
  The status bar says what runs and for how long, and after a second there is a line with "Stop".
  Pull fetches and then goes on to the new commits. It never merges: if both sides have commits, nothing changes, and the window gives the numbers and says that this needs a terminal
  or an agent for now. If a file would be lost, Git refuses and names it. Only while Git writes files does a save wait.
  Push sends the branch to the one that it follows, and never by force. If it follows none, or one with another name, the window asks once, with the name of the remote and the branch.
  Tags stay here. If Git is set up to push something else than the branch, it points to the terminal. If the remote has commits that are not here, it says to pull first. What the server prints, such as the address for a pull request, is shown.
  Nobody is asked for a password here. SSH agents and credential helpers work, also with windows of their own. Without them, Git ends at once, and the window says what to do. Only an SSH program of their own can still wait, because nobody knows its options.
  The message wraps at the edge of its field, and the field grows with it, from five rows up to two fifths of the window. No line break is added to the commit.
- **History** in the same place: the earlier versions of the file in front that superedit has kept, the newest first, each with its age, such as "5 min ago".
  A version that holds the text as it is in the window is not listed. Enter or two clicks compare a version with that text, saved or not, in the tab behind
  all documents. There "Put back" takes one change from the version and "Put back all" takes all of them. Both edit the document, so Undo takes them back
  and the file changes only with a save. Without a list, a sentence says why and what to do.
  A link has no list: the panel names the file that it leads to, which is the one to open. A comparison closes when its file becomes a link.
  "This file" and "Deleted files" at the top choose the list. The second names the files that are gone from the folder, the last one first,
  each with when it went. Enter or two clicks show the last text of one, and "Put back file" writes it to its place, also if it is no text.
  Each line shows the name of the file first, and its folder after it if all of it or a useful part fits there. A dot or two of it
  would say nothing, so then it is left out. The whole path appears when the mouse rests there. The list of changed files does the same.
  When the file went stands at the right. In a short line it gives way before the folder does, because files with the same name
  differ only in their folders. Then the mouse shows it with the path: "tools/measure.sh, deleted 2 h ago".
  Nothing is written over: if something has the name by now, a line in the window says so, and the tab keeps the text.
  The file opens when it is back, unless the user went on to something else meanwhile: then nothing moves. A line in the window says
  that it is back. A file comes back for the user alone, with its right to be run, because who else could read it before is not kept.
  On Unix the line says that too: "notes.txt is back in its place. Only you can read it, because it may have been private."
  The line of the file before goes when the next one is back.
  A file that only got another name is not listed. If superedit ends while it writes a file back, the file is still in the list.
  A file that went to the trash is listed like one that was deleted, and comes back from here without the trash being touched.
  The foot says in one or two lines that the copies are kept on this computer for 30 days, and how much room they take. They take at most 1 GB: then the
  oldest go first. What Git ignores and files over 8 MiB are not copied, but everything else is, also a file with a secret in it. The foot says that too when
  the mouse rests on it.
  Below that, the foot names each file and folder that the user has left out, with "Take in again" beside it, and has "Leave out…" for the file in
  front and "Clear history…". "Leave out…" asks first, and offers clearing with it, because what was
  recorded before stays, also a secret in it. From then on nothing new of it is recorded, as long as it and its folders keep their names.
  A link is refused, and a line names the file to leave out instead.
  "Clear history…" asks too, with "Cancel" first because it cannot be taken back: all earlier versions and deleted files of the folder go, in every
  window, and what is left out stays left out. A tab that compares with an earlier version closes. Until either is done, the foot says "Leaving out target…" or "Clearing the local history…", or the
  status bar does while the panel is not shown. If it fails, a line says what was not done, and why.
  A folder that is too large to be recorded gets the line "No room for the local history of …", with the button "Show history" that shows this panel.
- **Changed lines**: a thin bar beside the text, between it and the line numbers. A click on a line number is for breakpoints, not for this. The bar has one colour for
  new lines and one for changed ones, and a short line stands where lines are gone. It is hidden while the text differs from the file.
  A click on a bar, or Ctrl+Alt+Z with the caret at or near a change, shows it in the tab that also shows what Git says: "-" is the last commit, "+" the own text.
  "Undo this change" or Space puts the old lines back into the text. That is an edit: nothing is saved, one Undo takes it back, and there is no question. What is
  staged stays staged. The line endings are not compared where Git takes both kinds for the same.
- **Scrollbar** at the right of a text, if not all of it is in view, also beside the output of programs. The thumb says which part that is.
  A press or a drag goes elsewhere, and leaves the keyboard and the caret where they are. Marks show what is out of view: changed lines on the left,
  errors and warnings at the right edge, and in the middle the matches as long as the bar for finding is open. A click on a mark goes to its line.
  In the mark of many changed lines, the place counts. An error is wider than a warning and hides it where both are.
  All of it counts lines. So a wrapped line of a thousand rows moves the thumb no further than a short one.
- **Comparing with the disk**: if another program has changed a file while the text here was not saved, "Compare" shows both in the tab that also shows what Git says.
  It is in the line about that and in the question. "-" is the file on disk, and "+" the own text. "Take theirs" takes a single change from the file,
  "Use all of theirs" the whole file, and "Save mine" writes the own text. Ctrl+S does what it does in the document.
  The tab follows both texts. It stays when they are the same, so that no key that was meant for it reaches the text.
- **Copying from the differences**: a drag with the mouse marks text from letter to letter, Shift+click marks up to there, Shift+Up and Shift+Down mark
  whole lines, and Ctrl+A marks all lines that are shown. A drag past an edge scrolls, faster the further away the mouse is. Ctrl+C copies what is marked,
  without signs and numbers. Each line ends as in its file, with LF or CRLF; a text whose lines end with CR alone is copied with CRLF when it is compared
  with the disk. Only one version is marked: the old lines if the marks begin in an old line, or begin in an unchanged one and end in an old one, and the
  new lines otherwise. For Ctrl+A that is the old version if the chosen row is an old line. Without marks, Ctrl+C copies the chosen line, and a text
  takes it in above the line of the caret, like a line that was copied there without a selection. When the file on disk
  is compared, the buttons and Space are about the chosen change, whatever is marked. When the view shows something new, nothing is marked any more.
- **Tabs and text.** A tab shows its ×, a mark for unsaved text and the words about a conflict, as it does now.
- **Search**, **Tests**, **Debug**, **Problems** and **Terminal** below the text. They share one place, so opening one hides the others. What a hook says when it stops a commit is shown there too,
  until it is closed or one of the five is opened. It does not take the place of the terminal while the keyboard is there, and is seen once that leaves.
  So the shortcut of another panel first shows what waits there, and the next press shows the panel.
  In a trusted folder, Problems says when TypeScript did not check the types of the JavaScript file in front. Those of a TypeScript file are checked unless the project turns that off with `noCheck`.
  If a project file is in the way, the line names it and the setting to change. Otherwise "Check types…" shows a new `jsconfig.json` and asks before
  adding it. It goes beside the nearest `tsconfig.json`, else beside the nearest `package.json`, else into the open folder, and opens in a tab behind
  the source. Shift+Tab goes from the list to the button. A file that the new one would leave out gets no button but the advice to start with `// @ts-check`, such as one in `dist` or `build`, a hidden or a minified one, or `a.js` beside `a.ts`. A file of an installed package gets neither.
  The list can then also show what is no mistake: a package without type declarations (`npm i --save-dev @types/node` brings those of Node), and names that only the HTML page supplies, such as those of a library that it loads.
  Debug opens by itself when a program starts. It has the buttons for stepping on top, then the functions, their variables and the output side by side.
  While a program is paused, the field above the variables works out an expression in the chosen function, and its answer can be opened like a variable.
  In a narrow window, a button changes between the variables and the output.
  A program can also run without the debugger. No breakpoint stops it, and the same panel is called "Run" then and has only its output and "Stop".
  Without the debugger, a program that is ended by a signal says so in its last line. A program gets no input either way, so one that waits for a key, such as a pager, waits until "Stop".
  Tests opens by itself when tests start. "Run all tests" is there and not in the bar, because the panel is where its result is. "Stop" is in both, like for a program.
  Beside them is how many tests failed, passed or were skipped, and the time. With pytest it also says how many there are while they run and after Stop.
  A list shows each test with its state, and with pytest and Node its time from 1 ms. Files with a failure come first, and in each
  file its failed tests. Beside a file is how many of its tests ended in which way. The first line, "All tests", shows the command and the whole output beside the list, and each other line only what that test says.
  "Run again" beside "Run all tests" runs what is chosen in the list: a test, a file, or on the first line the same as last time. A test that has got cases since then runs with all of them. After a run of only a part, the first line has the name of that part,
  which also stands behind the result, here and in the bar. The list then holds only what this run told. A Cargo target chosen after a full run runs the whole target again. After a selection, it repeats the listed names. Node cannot run a test alone that is inside of another test, so the outer one runs.
  "Debug" beside it starts the chosen test under the debugger. It is dimmed if the line stands for a file or for all tests, and for Cargo and Node.
  Enter or two clicks go to the test in its file. The list fills while the tests run. The chosen line stays the chosen one and keeps its place in view, also if a failure
  comes above it. If the user has scrolled away from it, the list does not go back. Long names lose their start, because they differ at the end, and give way to the counts. In a window that is
  narrower than 700 px, the list shows only names and signs.
  Cargo tells less than pytest. A program of tests stands where a file would, such as "shop · lib shop", and its tests come together when it has ended. So there is no
  number of tests to come and no time per test. Enter on a failed test goes to its panic if it names a file in the open folder. Otherwise Enter says that its place is not known. A program that does not report as Rust's own tests
  do gets a line of its own, "not counted".
  Node lists each test with its parents under the file that ran it. A helper can register tests for another file.
  With `--test-isolation=none`, Node can report a test without identifying its calling file. Once that happens,
  "Run again" repeats the original selection for every row. A run of empty files alone can still rerun one file.
  A test can also appear under a helper that Node starts later, as it does with every file in a folder `test`.
  If the helper reports no tests of its own, its rows repeat the original selection too.
  If a file with a failed test ends itself early, Node does not say so, and a helper's tests for the next file can
  stand under it. Such a run gets no tick. Suites do not count, unless one is broken itself. If Node passes a file without reporting any tests,
  the file gets its own line and a separate count. It may be a helper. It may also have ended early and hidden tests that never ran.
  Such a file still allows a tick if another test passed. A test that Node says began and never finished rules out a tick.
  A file that cannot run gets a failure of its own. Node runs only its own tests. If it is too old for TypeScript and the folder has such tests, they get one line, "not counted", and the run gets no tick.
  If a tool gives no report, such as when pytest is missing or a build has failed, there is only the output and exit code.
  A tick means that every test the tool reported was counted once, at least one passed, none failed, and the exit code is 0. With a failure the sign is a cross, with tests that were only found for the debugger a line, and in every other case a warning. So a run in which all tests were skipped, or that ended in the middle, gets no tick. These have words of their own: skipped,
  failed as expected, failed in setup, failed in cleanup, a file that could not be read, no tests found, not counted, and tests without a result.
  A tick, a cross or a line stands before each test too, so nobody depends on the colours. The results stay while a program is debugged.
  If a file of the project changes during the run or after it, also by an edit that is not saved, the result is called out of date, here and in the bar,
  and gets fainter, and the first line says why.
  An edit in a file that was left out of the run counts only once it is saved.
  If the file watcher may miss changes, every result is out of date, also if only one folder cannot be watched, or if the backend has ended.
  What tests write themselves, such as reports of coverage, does not count.
  In a narrow window, the names in the bar give way to the result.
- **The next program** has its name in the bar, before the buttons "Run" and "Debug". A click on it asks which program they start next, and starts none. The same box has
  "Arguments of main.py…", which opens a field for them. They are typed as in a shell, `--name "two words" -v`, but variables, `~` and `*` stand for themselves, and on Windows a
  backslash does too. While a quote is open, Enter only says so. Both buttons use them, and tests get none. The bar says "· 3 arguments" and never what they are, because one of
  them can be a password. They are kept for each program of a folder, outside the project. A program renamed in superedit keeps its own, and so does one that is gone, for when it is built again.
- **Terminal**, which is not offered on Windows yet, starts the user's shell in the open folder when it is opened for the first time, and asks for trust in the folder before that. Nothing else starts one:
  not a restart of superedit, and not one of its second process. Each shell has a tab, `bash`, `bash 2` and so on, at most eight, and "+" opens another one.
  The folder is at the right. While a shell starts, there is "Stop". If it cannot, the panel says why, with "Retry". When it has ended, the last picture stays, with the exit code and "Start again",
  and its tab says `bash (ended)`.
  Closing the last tab closes the panel.
  If closing a tab or superedit would end a program there, the user is asked once, with each program and its tab: "End cargo and rustc in bash and node in bash 2?" Cancel is chosen.
  "End" applies to everything running in the checked shells, including programs started since the question appeared.
  If a new shell has started, superedit checks again before closing the window.
  A shell that waits for a command closes at once, also with the helpers of its prompt. Unsaved files are asked about last, once nothing else keeps the window open,
  and once more if another one is unsaved by the time of "Discard".
  Starting a shell or typing in a terminal while superedit checks what is running or waits for a save keeps that terminal and the window open.
  If the window is waiting for a save, checking whether a terminal tab can close cancels the window close.
  If it is not known within two seconds what runs, the question says why, with "Retry" and "End anyway". Known limit: what has cut itself off from the shell, as `setsid` or a tmux server does, is not
  named and goes on running.
  A helper of the prompt is named like a program of the user if it starts after the first key, or if it keeps starting programs itself.
- **Status bar**: the path, the caret and the line ending, then soft wrap, the theme and the mode. If there is little room, the path is cut first.

What the next start finds again:
- `superedit` with no argument opens the last folder. Home appears instead at the very first start, after "Close project", if that folder is gone, which a line says, and if another window has it.
  If the last folder has not answered after 0.3 s, Home says that it is still opening and can be used already. Any key, click or scrolling there ends the wait, so the folder never takes the place of what the user has begun.
  A folder that the user chooses on Home opens as soon as it answers. Home says so until then, whatever is typed meanwhile, or until another one is chosen.
- Home is what a window without a folder shows: the button "Open…" for any folder of the computer, "New project…" and "Clone…" beside it, and below them the list of the last folders that Alt+Shift+O (Ctrl+Shift+O on macOS) opens, with the same lines and keys
  and with the keyboard in its field. It has no lines for "Open folder…", "New project…", "Clone…" and "Close project". Escape leaves it as it is, Shift+Tab goes to the buttons, and Tab never goes into a folder. A folder that
  cannot be opened leaves Home as it was. Without such folders there is one sentence. In a low window, the line about the keys gives its room to the folders, and notices always leave room for the buttons, the field and a folder. With Tab, a notice that is out of sight comes into view.
- `superedit src/main.rs:12` opens line 12. Add `:5` for column 5. Lines and UTF-16 columns start at one.
  A final colon as in `src/main.rs:12:5:` is optional. The longest existing name wins. Use `superedit -- -notes` for a name starting with a dash.
  A new file gets an empty tab and stays off disk until you save it. When a new window opens, the shell waits until it closes.
- If a window already has the folder open, it takes the file. A folder argument alone brings that window forward.
  The command prints “opened in the running window” and ends at once. Some desktops only mark the window in the taskbar.
  If two commands start before either window is ready, each may open its own window.
  While the window is trying to quit, the command can still open its own window. Other questions keep the file waiting for your answer.
  While you type, the file opens in the background at the requested line and column. Your active caret stays put. Pressing Enter in the terminal or switching to another program ends this pause.
- Of each of the last 30 folders: its tabs in their order, up to 100, the caret of each and how far it is scrolled, the tab in front, and which panels
  are open. If no file was in front, it is the first one. Unsaved texts come first. A file that is gone, or that cannot be read as text any more, is left out, and nothing is said. If the backend
  ends meanwhile, the next one reads the tabs that are missing.
- The size and the place of the window, whether it was maximized, the sizes of the panels, and the size of the letters. If its screen is gone or smaller now, the window moves
  to where it can be seen as a whole, and gets smaller if it must. Wayland chooses the place by itself. Until the user moves the window or changes its size, it opens in the middle.
- This is written when the folder opens, every two seconds if it has changed, and when the window closes. If that fails, one line says so, and everything else works.
- If superedit ended while it opened a folder or read the texts for their colours, the next start leaves its tabs closed and says why. "Go to file" lists them first.
- With two windows on the same folder, the one that wrote last counts. The same is true for the size and the place of all windows.
  Of the size of the letters, the window counts that changed it last. One that was only moved leaves it alone, and so does one that writes later what was changed earlier.
- A click on the name of the folder in the bar, or Alt+Shift+O (Ctrl+Shift+O on macOS), opens a box as for going to a file: "Open folder…" first, "New project…", "Clone…", "Close project", then those folders, the newest first. An arrow beside the name says that there is a list.
  Working copies of one repository stand together under its name, each with its branch, or the start of the commit it is on. Git's own files say that, and Git does not run for it.
  Typing leaves what has the text in its name, branch or path, names first and the commands last. Enter or a click opens the folder in this window, and with Shift in a new one, also for "Open folder…". Delete, or Cmd+Backspace on a Mac, takes it off the list and deletes nothing on the disk,
  which the line below the list says. With text in the field, the key is for the text, and the line says so. A folder that is gone is faint and says "not found", and Enter says why it cannot be opened. If there is too little room, the start of a path is cut and not its end. Of a long branch the line has the first 30 characters, and the line below the list has the rest, as far as there is room. One in the network that does not answer holds up nothing else.
  The open folder is in the list too, and these keys leave it as it is. A folder that another window has is not opened twice: that window comes to the front, and a line here says so.
- Another folder in the same window first asks what closing the window asks: about a commit that runs, programs in terminals and unsaved text. Cancel leaves everything as it was.
  Then the open folder ends as it does with its window, and a question about it that is still open goes away. The window does not wait for the disk meanwhile: it says
  "Opening…" until the last folder has written where it was, but not longer than five seconds, so that no key can answer a question that is not on the screen yet. A window that is closed then still waits
  for what the last folder had to write. The panels stay as wide as they were. While the list is open again, no question about trust comes: the button "Trust…" is there for it. Choosing a folder in the dialog of the system does the same.
  A folder that has gone by then, or whose name cannot be used, is said so before anything is asked, and the open one stays. One that answers only after the user has gone on is not opened.
- "Close project" asks the same and ends the folder in the same way, and then the window shows Home. The next start without a folder shows Home too, until a folder is opened in any window.
- For a working copy of a repository, the question of trust has a box, off at first: "Also trust the other worktrees of this repository, and later ones". It counts with "Trust" only. Tab goes from the last answer to the box and on to the first, and Space or Enter ticks it.
  After that, no worktree of the repository asks any more, also not an agent's. A "no" for one of them still counts there. A folder that only says that it belongs to the repository asks without the box, and so do a submodule and a worktree that was moved by hand.
- While the open folder is trusted, the list ends with "Stop trusting this folder". It asks once and says what ends: terminals, language servers, a debugged program, tests and the work of Git.
  If all worktrees of the repository are trusted, the question says so, and the answers are "Only this folder" and "All worktrees". The second also counts for those that the user has trusted one by one, and a later one asks again.
  Then the folder is as if it had never been trusted, with the line that has "Trust…", and the next start does not ask. Unsaved text and the local history stay, and a save that has begun is finished.
  It counts in every window with the folder and for agents within about two seconds. A yes in one window starts nothing in another.
  If the answer is not on the disk when the window closes, superedit tries once more, for five seconds. If that fails, it says that the next start, other windows and agents may still trust the folder, and asks whether to close anyway. Unsaved text is asked about after that.
  If the keyboard was in something that goes, such as the commit message, the next keys go nowhere and change no file. Shortcuts work.
- "New project…" opens a box that asks for the kind (Empty, Python, JavaScript or Rust), the name, the folder around it, and whether to create a Git repository. The line below says the whole path, or what is wrong with the name.
  For Python there are two more ticks, both on: "Create a virtual environment", and below it "Add pytest (downloads it from PyPI)". Without the first, the second is off and says what it needs.
  The place is beside the folder that was opened last, or `Projects` in the home folder, which is made if it is missing. Enter in the name or "Create" makes the project, Escape closes the box, and Tab stays inside. After a second there is "Stop", and until it is done the form cannot be changed. While this window switches a branch, none is made.
  The project opens with its main file in front, after the questions of another folder in the same window. Whoever cancels those stays, and a line says where the project is. It asks about trust like any other folder, also if there was a
  trusted one of that name before. Python and JavaScript get a program for the key that debugs, and all three a test. Only pytest is ever downloaded.
  While they are made, the box says "Creating the environment…" and "Downloading pytest…". The new `.venv` is then the chosen one for this folder. Stop keeps the project and opens it. If the environment fails or is stopped, nothing of it is
  left. If only pytest fails, the environment stays without it. Either way a line says what is missing, why, and how to add it in the terminal.
  "Stop waiting" comes a second after Stop, so that a double click does not give up.
  Nothing that exists is replaced: if there is a folder already, the box offers to open it. Without Git, the project opens all the same and a line says why it has no repository. If a file cannot be written, the box names it and offers to open what is there.
- "Clone…" opens the same box with an address in place of the kind and the ticks. The address begins with `https://` or `ssh://`, or is one like `user@host:path`. The line below says what is wrong with another one, and a password in it is refused before Git hears of it.
  The name comes from the address until the user changes it, and again once the field is empty. The box says how far Git is, such as "Receiving objects: 45%". A screen reader says only the step.
  Until all is there, it lies in a folder beside the place whose name begins with `.superedit-clone`. If it fails or is stopped, that is removed, the box says what Git said and what helps, and what was typed stays. Git asks nobody for a password or about an unknown server.
  Settings that Git takes only for some folders, such as the SSH key for work, go by the place. A rule for the name of the new folder itself does not count.
  If something has taken the name meanwhile, the clone is kept and the box says where. The next try only moves it, and "Open it" opens it there. Closing the window asks while a repository is cloned.
  Then the folder opens like a new project, and the question about trust comes. Nothing of the repository has run until then. Its submodules are not fetched: a line says so, and which command gets them.
- Not kept: tabs with changes from Git, folders that are open in the tree, more than one caret, and full screen.

Rules for all of it:
- What the user has to act on stays a line with buttons in the window. The status bar only informs, except for its three buttons.
- Every command on a key that a desktop may keep for itself also has a button.
- Ctrl+Shift+P (Cmd+Shift+P on a Mac) or the three lines at the left of the bar open the list of all commands, each with its key. Typing leaves those with all typed words in their names, and Enter or a click runs one.
  A name that is typed in full comes first. A command does what its key does where the keyboard was before: a field for a name or a marked part of the documentation waits for it. So the line has no key if that does something else there, as in a terminal.
  A command that cannot be done now is faint, comes after the others, and says below the list what it needs: if it was missing, a user would think that it does not exist.
  The list opens above Home and above a terminal too, but the key does not open it above a question or another box, which would be gone afterwards. The button closes another box first, like any click beside it. Keys that only type, move or choose are not in it.
- On a Mac, the same commands fill the menu bar. Linux and Windows have none. Nobody has seen that bar yet.
- Enter on "Dismiss" moves the keyboard to the next notice that can be dismissed. After the last one it goes back to the text.
- A list or a notice can change while a mouse button is down. A click then does nothing, unless what was under the mouse is still in the same place.
- We draw our icons as lines on a canvas, in the code. There are no image files. A bar with a triangle means "resume" everywhere, so we use it only for that. Starting the debugger is a triangle with a dot, like a breakpoint. Running a program without it is a triangle alone. Running all tests is a triangle in front of a list, and running a part of them is a triangle alone too, but in their panel or beside the text.
- Beside the text, each mark has a place of its own: a breakpoint on the line number, where a click sets or removes it, changes since the last commit as a thin bar at the edge of the text, and problems under the code.
  Between the line number and that bar comes one narrow column. In Rust, tests and their inline modules have triangles there. In a Python file that pytest looks for, and in a JavaScript or TypeScript file that imports `node:test`,
  each test and each class of tests or suite has one too. A click runs it. After a run it is a tick, a cross or a line instead, and a click runs it again. The tooltip has the words. For a test with several
  cases, a class or a suite, it is a cross as soon as one has failed, and it is a tick only when all have run that the project's own settings choose, for example with `addopts = -m "not slow"`.
  If a file has several tests of one name, such as in the branches of an `if`, only the one that ran has a result. A click on one that a later one replaces runs nothing and says so. Out of date, it gets fainter. If the file itself has changed, the triangles are back.
  In phase 3, marks that say how well code was checked join them. A file without either has no such column.
- The line at which a program is paused has a colour of its own over the whole width, stronger than the line of the caret. No line has it while the program runs.
- A breakpoint is a filled dot. If the debugger has no place for it, or none yet, it is only an outline. Undo brings back the breakpoints that an edit has taken away.
- A triangle that points to the right starts or resumes something. One that points up means that something is wrong.
- A message says in plain words what happened, and then the technical name.
- A file that is not text in UTF-8 gets no tab, and a line says why. Of one larger than 8 MiB, the first 8 MiB are shown. A line says so as long as its tab is in
  front. Keys that change text do nothing there and say why at the caret.
- What is known about a name is in one small window, for Ctrl+Q and for a mouse that rests on the name for half a second: first the value, if a program is paused, then what is wrong there and what the
  language server says. The keyboard stays in the text. The window can be scrolled, selected and copied, except for the value, which the panel Debug can copy. It goes away on Escape, on typing and when the text is scrolled.
  One that the mouse has opened also goes when the mouse leaves the program, or on a Mac when another program comes to the front, unless something is selected in it. The window opens where there is more room for the documentation,
  so it stays on that side when the answer comes. After half a second without one, Ctrl+Q shows "Asking ty…".
  Only the mouse scrolls it, because Up, Down, Page Up and Page Down stay with the text.
  Marks such as `**` stay as the server writes them, but not the lines around code, nor signs like `&lt;` for `<`. Code and plain text stay as the user wrote them. A link is text like the rest. If there is nothing
  to say, Ctrl+Q says so in one line, and the mouse says nothing.
- Alt+Enter lists what the tools can do about the problem at the caret, such as adding an import: first what a tool recommends, then the other fixes, then other changes that are possible there.
  Each line names its tool, and also the place if two have the same title. All tools of the file are asked. After half a second the list opens with what is there, and what a slow tool adds later comes below. The rows that are there keep their place.
  Enter before the list is there waits for it and does not go into the text. Ctrl+B does the same for a list of definitions.
  "Fix…" does the same in the title of Problems and in the small window that says what is wrong. Enter makes the chosen fix, as one step for Undo. One that changes several files gets the same line as a rename, with "Undo in 2 files" and "Save all".
  A fix only changes texts. One that would run a command of the tool, make or move a file, or reach outside the open folder is not listed.
  Nor is what a tool can always do with the whole file, such as adding all missing imports. Sorting the imports is listed where Ruff reports that as a problem.
  If there is nothing, a line says so or gives the reason. What rustc suggests is listed only while the text is as it was saved, because it is about that text. If that was all, a line says to save the file first.
- If a language server takes longer than two seconds for something that the user waits for, a line says what it does, such as "ty is still looking for the uses of total".
  It has "Cancel" and "Start ty again". Escape in the text cancels too, and does nothing else then. An open list of suggestions takes Escape first. Without such a line, Escape does what it always does. After "Cancel", "Start ty again" or this Escape, a late answer changes nothing.
  Going on, for example by typing, also ends the wait for a definition or for documentation, but not for uses, for a rename, for reformatting or for the tests of a Rust file. The list of fixes waits for its tools until it is closed. The mouse and suggestions get no line.
  "Start ty again" is also in the title of the Problems panel, for each tool of the file in front. Shift+Tab goes there from the list, after "Check types…" if that is there.
- Not planned: a settings screen with many pages, choosing a keymap, colours made by the user, bold code, panels that are still empty.

## Shortcuts

| What | Linux and Windows | macOS | Comes with |
| --- | --- | --- | --- |
| All commands | Ctrl+Shift+P | Cmd+Shift+P | all commands |
| Quit, hide superedit | the key of the desktop, such as Alt+F4 | Cmd+Q, Cmd+H | all commands |
| Save, undo, cut, copy, paste, select all | Ctrl+S, Ctrl+Z, Ctrl+X, Ctrl+C, Ctrl+V, Ctrl+A | Cmd+S, Cmd+Z, Cmd+X, Cmd+C, Cmd+V, Cmd+A | keys |
| Close the tab | Ctrl+F4, Ctrl+4 | Cmd+W | keys |
| Next, previous tab | Alt+Right, Alt+Left, or Ctrl+Tab, Ctrl+Shift+Tab | Cmd+Shift+], Cmd+Shift+[, or Ctrl+Tab, Ctrl+Shift+Tab | keys |
| Files | Alt+1 | Cmd+1 | keys |
| Hide the panel that has the focus | Shift+Escape | Shift+Escape | keys |
| Redo | Ctrl+Shift+Z | Cmd+Shift+Z | keys |
| New file or folder in Files, untitled tab elsewhere | Alt+Insert | Cmd+N | names |
| Rename or move in Files | Shift+F6 | Shift+F6 | names |
| Move to the trash in Files | Delete | Cmd+Backspace | names |
| Leave out of the local history in Files | Ctrl+Shift+H | Cmd+Shift+H | history |
| Go to the next name in Files that begins so | letters | letters | names |
| Copy the full path | Ctrl+Shift+C | Cmd+Shift+C | names |
| Copy the path from the project, with the line if open | Ctrl+Alt+Shift+C | Cmd+Option+Shift+C | names |
| Caret above, below: press Ctrl (Option) twice, hold it, then Up or Down | Ctrl Ctrl+Up, Ctrl Ctrl+Down | Option Option+Up, Option Option+Down | keys |
| Caret at the mouse | Alt+Shift+click, Alt+click | Option+Shift+click, Option+click | keys |
| Changes, History, Tests, Debug, Problems, Terminal | Alt+0, Alt+9, Alt+4, Alt+5, Alt+6, Alt+7 | Cmd+0, Cmd+9, Cmd+4, Cmd+5, Cmd+6, Cmd+7 | panels |
| Search in all files; the Search panel | Ctrl+Shift+F; Alt+3 | Cmd+Shift+F; Cmd+3 | search |
| New terminal, while the terminal has the focus | Ctrl+Shift+T | Ctrl+Shift+T | terminal |
| Close the terminal, while it has the focus | Ctrl+Shift+W | Cmd+W | terminal |
| Paste into the terminal | Ctrl+Shift+V or Shift+Insert | Cmd+V | terminal |
| Copy what is selected in the terminal | Ctrl+Shift+C | Cmd+C | terminal |
| Scroll in the terminal by a page, to the oldest and to the newest row | Shift+PageUp, Shift+PageDown, Shift+Home, Shift+End | the same | terminal |
| Complete, go to definition | Ctrl+Space, Ctrl+B or Ctrl+click | Ctrl+Space, Cmd+B or Cmd+click | panels |
| Next, previous found line of the panel Search | Ctrl+Alt+Down, Ctrl+Alt+Up, or Ctrl+Alt+PageDown, Ctrl+Alt+PageUp | Cmd+Option+Down, Cmd+Option+Up | search |
| Where the name at the caret is used | Alt+F7 | Option+F7 | search |
| Go back | Ctrl+Alt+Left | Cmd+[ | panels |
| Rename | Shift+F6 | Shift+F6 | panels |
| Reformat the whole file, as its project wants it | Ctrl+Alt+L, Ctrl+Alt+Shift+L | Cmd+Option+L | panels |
| Next, previous problem | F2, Shift+F2 | F2, Shift+F2 | panels |
| What is wrong at the caret | Ctrl+F1 | Cmd+F1 | panels |
| What the tools can do about the problem at the caret, or about the chosen one in Problems | Alt+Enter | Option+Enter | fixes |
| Documentation at the caret, and what is wrong there | Ctrl+Q | F1 | documentation |
| Switch to another branch, or make one | Ctrl+Shift+\` | Ctrl+Shift+\` | branches |
| Write a commit message | Ctrl+K | Cmd+K | panels |
| Pull, push | Ctrl+T, Ctrl+Shift+K | Cmd+T, Cmd+Shift+K | remote |
| Commit, in the message or in the list of changes | Ctrl+Enter | Cmd+Enter | panels |
| Stage or unstage the marked lines, or the chosen file, group or change | Space | Space | panels |
| Show what has changed in the chosen file | Enter | Enter | panels |
| Show the change at the caret, to undo it; in the list, undo all changes of the chosen file | Ctrl+Alt+Z | Cmd+Option+Z | undo |
| Take the chosen change from the file on disk, while it is compared | Space | Space | compare |
| Take back, do again what was taken there | Ctrl+Z, Ctrl+Shift+Z | Cmd+Z, Cmd+Shift+Z | compare |
| Mark whole lines of the shown changes, mark all of them, copy what is marked | Shift+Up, Shift+Down, Ctrl+A, Ctrl+C | Shift+Up, Shift+Down, Cmd+A, Cmd+C | compare |
| Next, previous change, while they are shown | F7, Shift+F7 | F7, Shift+F7 | panels |
| Go from a shown change to its line in the file | Enter | Enter | panels |
| Debug, stop | Shift+F9, Ctrl+F2 or Ctrl+2 | Ctrl+D, Cmd+F2 | panels |
| Run without the debugger | Shift+F10 | Ctrl+R | panels |
| Run all tests | Alt+Shift+F10 | Option+Shift+F10 | tests |
| Run the test at the caret, or in the panel what is chosen there | Ctrl+Shift+F10 | Ctrl+Shift+R | tests |
| Debug the test at the caret, or in the panel the one that is chosen there | Ctrl+Shift+F9 | Ctrl+Shift+D | tests |
| Go to the chosen test in its file | Enter | Enter | tests |
| Breakpoint | Ctrl+F8, Ctrl+8 | Cmd+F8 | panels |
| Step over, into, out | F8, F7, Shift+F8 | F8, F7, Shift+F8 | panels |
| Resume | F9 | F9, Cmd+Option+R | panels |
| Duplicate, delete the line | Ctrl+D, Ctrl+Y | Cmd+D, Cmd+Backspace | commands |
| Move the lines | Alt+Shift+Up, Alt+Shift+Down | Option+Shift+Up, Option+Shift+Down | commands |
| Comment the lines | Ctrl+/ | Cmd+/ | commands |
| Add, drop the next occurrence | Alt+J, Alt+Shift+J | Ctrl+G, Ctrl+Shift+G | commands |
| Extend, shrink the selection | Ctrl+W, Ctrl+Shift+W | Option+Up, Option+Down | commands |
| Start a line below | Shift+Enter | Shift+Enter | commands |
| Find, replace | Ctrl+F, Ctrl+R | Cmd+F, Cmd+R | find |
| Next, previous match | F3, Shift+F3 | Cmd+G, Cmd+Shift+G | find |
| In the bar that finds: match case, whole words, regular expression | Alt+C, Alt+W, Alt+X | Cmd+Option+C, Cmd+Option+W, Cmd+Option+X | find |
| Go to a file | Ctrl+Shift+N, or Shift twice | Cmd+Shift+O, or Shift twice | go to file |
| Recent files (go to a file, with an empty box) | Ctrl+E | Cmd+E | go to file |
| Go to a line | Ctrl+G | Cmd+L | go to file |
| Choose the tools of the language in front | Ctrl+Alt+S | Cmd+, | environments |
| Recent folders, to open one here or in a new window, or to close the open one | Alt+Shift+O | Ctrl+Shift+O | recent folders |
| Larger, smaller letters | Alt+., Alt+, (also with Shift) or Ctrl and the wheel | Ctrl+., Ctrl+, (also with Shift) or Ctrl and the wheel | text size |
| Letters of the normal size | Alt+Shift+/ or Alt+/ | Ctrl+Shift+/ or Ctrl+/ | text size |

- A program in a terminal gets every key while it has the focus, also Ctrl+C, Ctrl+W, Ctrl+Space, Ctrl+[ and Escape. Only the keys of the list of all commands, of the panels, of the tabs (Ctrl+Tab), of a new and a closed terminal,
  of copying, pasting and scrolling, Shift+Escape and, while a debugged program is paused, those of the debugger stay with superedit. The keys of the tabs go to the next terminal there.
  On a Mac, no program gets a key with Cmd, so Cmd+S and Cmd+E are still about the document.
  Keys send what xterm sends, with Shift, Ctrl and Alt too. On a Mac, Option types its usual characters, and Option+Left and Option+Right go by a word.
  What an input method has not committed yet stands at the cursor, with a line below it. A click sends it as it is.
- What is pasted into a terminal goes to the program as text: line breaks become Enter, and other control characters, such as Escape, are left out. If the program can tell a paste from typing,
  as bash and zsh can, nothing runs before Enter. Otherwise a text with a line break is shown first, in "Paste 3 lines into bash?", with Cancel chosen.
  The lines are in the font of the code there. While an input method composes, such a text is refused, because the question would take the keyboard from it.
  More than a megabyte is refused as a whole, and so is any text if a busy terminal does not say within 0.2 seconds what the program has asked for. Then a question with only "Dismiss" says so, because Enter would run what stands there without the text.
  While an input method composes, or without a running shell, a line says that nothing was pasted.
- A terminal keeps older rows, at most 10,000. The wheel, the scrollbar and the keys above show them, and new output does not move what somebody reads there. "Latest" at the lower right,
  typing and pasting go back to the end. A program that fills the panel, such as less, has no older rows. It gets the wheel as Up and Down unless it has asked for the mouse, and the keys above itself.
- In a terminal, a drag selects, two clicks a word, three a line, and Shift+click goes on from there. Beyond the edge, a drag scrolls. A line that is wrapped only because the panel is narrow is copied as one,
  and empty cells at the end of a row are left out. The selection stays with its text and goes when that changes. On Linux, the middle button pastes what was selected last, in any program,
  with the same question as any other paste.
- Known limits of the terminal: no program there gets the mouse yet. The keys of the number pad send what the same keys elsewhere do. If a program asks for others, xterm sends
  those while NumLock is off, but superedit does not know whether it is.
  Ctrl with a sign that needs Option on a Mac sends nothing, and neither does Ctrl with a dead key, such as `^` on a German keyboard on Linux, or with the first letter after one: Ctrl+C then works the second time.
  A tab that begins in the last cell of a row, or right after it, is not copied.
  A selection that begins more than 100 rows above the screen can go when the panel gets another width, or when a program erases text after the selection.
- F9, F8, F7 and Shift+F8 work wherever the focus is, but only while a program is paused.
- In the field of the panel Debug, Enter works out an expression, and Up and Down bring back earlier ones. It can change the program, as the user wants it to. An error is shown as the debugger says it.
  An expression that does not end holds up the program. After 20 seconds the panel gives up waiting, and Stop ends both. lldb gives up by itself after half a second.
  Known limits: `pair.0` of Rust works alone, but inside a longer expression lldb wants `pair.__0`. debugpy never answers `sys.exit(4)`, so there the panel also says that it takes longer than 20 seconds.
- The mouse and Ctrl+Q show the value of a name such as `self.items` while a program is paused. They never ask for a call or an index, a string or a comment, nor for a name in another function than the
  paused line or in a text that was changed since the start, where it could mean something else. Known limit: a property in Python and a getter in JavaScript are code, and looking at one runs it, as does `__repr__`.
- When a program pauses, its file comes to the front with the caret in the line. But not if the user has edited something in the last two seconds, or if
  the box for a new name, a file or a line is open. Then only the bar and the panel say it. The keyboard goes along only from a text or its differences. In a panel it
  stays where it is.
- An error that the program does not handle pauses it too. Known limits: a program cannot ask for input yet, it only hears that there is none.
  In Rust, a panic that the program catches pauses it as well, and in JavaScript an error in a promise that the program handles only later.
- One test of pytest can be debugged. It stops at the breakpoints, also in fixtures and in `conftest.py`, and the panel Debug opens and works as for a program. At the end the test
  has its sign, as after a run without the debugger. After Stop it has none, and what it has started ends with it. All files must be saved first, because breakpoints
  would be at other lines otherwise. If the user types something while they are being saved, nothing starts.
  If the name at the caret stands for several tests, such as the cases of one or a class, none starts. The panel Tests lists them, with the first failed one chosen, and the user debugs one from there.
  If superedit does not know all of them yet, or their file has changed, the first press only finds them. The list says "not run" then, the title says for example "Choose one of 3 to debug", and the one that failed before is chosen.
  A failed assertion, or another error that fails the test, pauses it in its line. An error that the test expects does not, nor one while pytest reads the files: that is only shown as the result.
  Under the debugger, pytest-xdist and pytest-forked start no other processes, pytest-cov measures nothing, and pytest-timeout and pytest's own `faulthandler_timeout`, `--pdb` and `--trace` do not count, whatever the project's settings say.
  Known limits: with a debugpy older than 1.8.22, a failed assertion does not pause the test. With pytest-rerunfailures, it pauses in each attempt. pytest keeps what a test prints until the end, and only shows it if the test fails, unless the project
  has `-s` in its `addopts`. Among the variables are some of pytest's own, such as `@py_assert1`. What a test that ends by itself leaves running goes on, as with a program.
- What is directly in the open folder says which tool runs the tests: `Cargo.toml` means Cargo, `package.json` means `node --test`, and a Python file, `pyproject.toml`, `pytest.ini`,
  `setup.cfg` or `tox.ini` means pytest. If several of them fit, or none, the user picks one. With unsaved files, the user can save them all, run what is saved, or cancel.
  What is not saved then stays named beside the result. Cargo needs its `Cargo.toml` directly in the open folder, or it would run the tests of a project around it.
  The key takes the smallest test around the caret, or else the class, module or suite, or else the file. A right click in Files offers "Run its tests".
  For Rust, the file itself must be saved. Indentation belongs to the test on its right. A module and a test of the same name on different lines have separate signs.
  On the same line, the sign and the chooser label the module.
  The signs use test attributes such as `#[test]` and `#[tokio::test]`. rust-analyzer supplies the exact names in that file.
  For a module with a child in another file or an `include!`, run the files separately. The module gets no sign, since this file alone cannot confirm it. Tests made by a macro can have no sign. Nor has a file with more than 20,000 declarations, which only a program writes.
  In a doc comment or `#[doc]` above a test, the key runs that test. In other Rust documentation it starts nothing. Run all tests to include documentation tests.
  When rust-analyzer requests features, the command selects that package and enables those features. Otherwise it keeps `--workspace`. Tests with the same names in other packages can run too. Only the chosen target counts,
  but failures elsewhere still affect the exit code. A missing test never makes a run pass.
  Until pytest has run, names decide what a test is, as in pytest without settings: files such as `test_prices.py`, `prices_test.py` and `tests.py`, functions that begin with `test`,
  and classes that begin with `Test` or are a `TestCase`. Known limits: settings such as `python_functions` are not read, so pytest may find no test where there is a sign. For a part
  of the tests, files and folders that a project names in its `addopts` or adds in its `conftest.py` do not count, but its options do. With `-m "not slow"`, a slow test does not run, and the panel says that no tests ran. A case whose name has more than 1000 characters cannot be run alone. And pytest misreads a `[` in a path: some versions run the
  tests of the folder `tests` instead of those in `tests[one]`. So superedit does not start pytest for a part with such a path, nor for all tests if the path of the open folder has one, and says why.
  That is so even if the project names its `testpaths`. If a class is defined twice in a file and its first test comes from a class above it there, both definitions show the result.
  For Node, `test`, `it`, `describe` and `suite` count, also with `.only`, `.skip` and `.todo`, if `node:test` is within the first 10,000 characters of the file. The tests of
  other runners look the same, so without it there are no signs, and the key says that superedit runs only Node's own. Node finds a test by its name and the names of the suites around it.
  If one of these is not a plain text in the code, such as `` `takes ${count}` ``, a question offers to run the whole file instead.
  A suite name longer than 1000 UTF-16 units, counting the suites around it and each ` > `, gets the same offer for itself and its tests.
  All tests in the file that Node calls the same run
  together: those of one name in one suite, which then have no sign of their own result, and for a name at the top also one like it in a suite. The panel says if others ran too. If the test itself has not passed, the run gets no tick.
  Tests that share a line share its sign too: it is a cross as soon as one has failed, and a tick only when all have a result. A click opens a list to choose one from. So does the key, unless the caret is inside of one of them.
  If a function with another name has made the test, that has a result in the panel, but no sign. If the panel cannot tell which test a subtest belongs to, Run again offers the whole file.
  If edits leave the test's line uncertain, the panel withholds the tick and suggests running the test from the file.
  Node reports the line to the panel. Two declarations with the same name on that line can share a tick.
  One test alone needs Node 22.15, 23.9 or newer, because older ones do not tell enough to check the result. A path with a `{` is refused, because Node would
  read it as a choice between several files.
  Known limits: if Cargo updates a `Cargo.lock` that is there already, the result of that run is out of date, and in a member of a workspace the whole workspace is tested.
  Results come from pytest 7 or newer, also with pytest-xdist and pytest-rerunfailures, from `cargo test` and from `node --test`.
  Node needs 22.15 or later in the 22 series, or 23.9 or newer. Older versions, a reporter of the user's own and Node options from a config or env file
  keep their output without counts. Without process isolation, only the final summary confirms the counts.
  With pytest and Node there is room for more than
  100,000 tests and for 16 MB of messages. If there are more messages, the output can still have them. With Cargo, there is room for 50,000 tests and 16 MB of output.
  If there are more tests, the panel says that there are too many. If a full disk interrupts the report from Node or pytest, the tests still run and the panel
  cannot give a tick.
  Only one program, or the tests, can run at a time. Stop ends everything that the tests have started. On Linux and macOS it gets five seconds to tidy up, as after Ctrl+C.
  Until all of it is gone, the bar says "Stopping…", also for a program.
  When the tests end by themselves, what they have left running ends too. In both cases, what was set free on purpose on Linux or macOS, such as with `setsid`, goes on.
- KDE uses Ctrl+F2 and Ctrl+F4 to switch desktops. So Ctrl+2, 4 and 8 do the same as Ctrl+F2, F4 and F8, everywhere, and we need not know the desktop.
  It uses Ctrl+F1 too. There, resting the mouse on a problem shows the same message, and so do Ctrl+Q and the panel.
- "Go to a file" opens a box at the top of the window. A file fits if its path has the typed letters in that order. It comes first if they follow each
  other, start words or are in its name. A path that is typed as it is comes before all others, and then a whole name, with or without its ending.
  The list has at most 100 files.
  An empty box lists the last files, so Ctrl+E and Enter switch between two. If Enter comes before the list does, the box waits for it.
  If folders could not be read, the line below the list says how many, even when the list is full or no file fits.
  A line of a compiler such as `panicked at src/main.rs:12:5` can be pasted there, and leads to that place. `:12` alone means the document in front.
  `\` counts as `/`. Shift twice does not count if the mouse was used with it, and does nothing in the open box.
  Up and Down choose, Enter or Tab opens, and Escape or a click elsewhere closes the box. `Go back` leads back from the file or the line.
  Known limits: an accent that is a character of its own in the name of a file is not found by a letter that has it, and the other way round.
  Other worktrees of a repository are left out. So a folder that has only a bare repository and its worktrees lists no source files.
- F7 means "step into" everywhere else. Only where changes are shown, and nobody steps through a program, does it go to the next one. The two signs above the
  changes do the same.
- Shift+Escape in the commit message hides the panel, as in its list. Escape only goes back to the text.
- In the view of changes, Space and Enter work on the chosen line. On a button that has the keyboard, they press the button.
- Enter on a staged change goes to that line in the file as it is now, also if there are newer changes above it.
- In the commit message, Tab goes on to the button, because there is no other way to it with the keyboard.
- A command on lines takes the lines that hold a caret or a part of a selection. Lines next to each other move and are copied as one block.
- Ctrl+D copies what is selected behind itself, and selects the copy. Without a selection, it copies the line.
- Tab indents the lines if anything is selected, and types one level of indentation otherwise. Shift+Tab unindents, also without a selection.
  So Shift+Tab does not leave the editor. One level is what the project says in its `.editorconfig`, or else what the lines around have, or else what is usual for the language.
  A `Makefile` always gets tabs, because `make` takes nothing else.
- Of an `.editorconfig`, superedit follows `indent_style`, `indent_size` and `tab_width`, also in a folder that is not trusted, and as soon as the file changes. It looks for
  such files up to the first with `root = true`, also above the open folder, but there it notices a change only when the user comes back to the window or to another tab. What they say counts for Tab, Shift+Tab, Enter, Backspace, "Reformat" with TypeScript, and how wide a tab is drawn.
  Nothing that is already in the text changes. Line endings, blanks at the end of lines, the last line ending and the encoding stay as they are, also when saving, whatever the file says about them.
  Known limits: with tabs, one level is always one tab, even if `indent_size` is smaller than `tab_width`. Widths above 16 do not count.
- Enter goes one level deeper after an opening bracket, and after `:` in Python. Between two brackets, or between the tags of an element, the closing one goes to
  a line of its own. A closing bracket that is typed as the first thing in its line goes back to the indentation of the line with its opening one, except in Python,
  where the indentation says what belongs to a block. Brackets in strings and comments do not count. Shift+Enter does what Enter does at the end of the line.
- In code, an opening bracket or quote brings its closing one, if there is nothing right behind the caret but a blank, a closing bracket, `,`, `;`, `:`, `<` or `>`.
  A quote does so only as the first thing of a text: not behind a letter or digit, except behind letters that belong to the text, as in `f""`. Three quotes
  bring three in Python. In Rust, `'` is most often a lifetime and stays alone, and JSON has no such quotes. With a selection, both signs go around it, and it stays selected.
  A bracket whose other one is there already gets none, as when the `{` of `if a {` is typed again above its lines.
- Nothing is closed in strings, comments and macros, nor behind `\`. In HTML only the values of attributes are closed, and in the text between the tags
  of JavaScript or TypeScript only `{`. A missing sign is better than a wrong one.
  In Markdown and YAML, text needs no quotes, so nobody can tell whether a sign is code. Nothing is closed there, and Enter keeps the indentation.
  Nothing is closed in the here-documents of a shell script either.
- A closing sign that is typed in front of the same sign steps over it, if none is missing around it: `foo(1|)` needs no other one, but
  `foo(bar(1|)` does. It does not matter who typed it or when. Stepping over changes no text, so there is nothing to undo.
  A closing bracket as the first thing in its line also steps over blanks before the one that is there.
- Backspace between two signs with nothing in them takes both. With only spaces before the caret, it goes back to the level before.
- Known limits of typing:
  - Code that no language allows can end up with closing signs too many, as in `f(a b "c")`, where a comma is missing.
  - After `{`, `(` or `[`, Enter and a line of code, the closing sign typed in a new line comes on top of the one that is there already. Typed in the line of that one, it does not.
  - In scripts and styles of a page, and in files without colours, nothing is closed.
  - 20,000 characters before and behind the caret are searched for the other bracket, or with several carets, each its part of them.
    If it is farther away, an opening one gets a new one. In a very long piece of code that cannot be read because of a mistake, a closing one
    near the caret counts as free, although it can belong to one far above.
  - A quote or accent that a dead key makes closes nothing.
  - Some very large files, such as a list of 100,000 lines, take a fraction of a second to read again after each bracket, quote or Enter. Until then
    only the code near the caret is known as it is now. With several carets, a text over several lines that was begun a moment ago is only known at the first one.
  - With many carets, a bracket, a quote or Enter takes longer: about a frame or two with 900 in a very large file, and up to a quarter of a second with 3,000.
    This holds for code that is sound or not finished yet. In code that is broken in thousands of places, it can take many seconds.
  - In a JSX element of more than 20,000 bytes, a `}` can be left over if `{`, code and `}` are typed faster than the other thread reads.
- If the caret is beside a bracket, that bracket and its other one get a thin box. If there is one on each side of the caret, the one behind it counts.
  With several carets, the newest decides. A bracket without another one gets no box, and neither do brackets in strings and comments. Scripts and styles of a page have them too.
- Home goes to the first letter of the line, and from there to the start of the line. Pressed again, it goes back to the first letter. Shift+Home selects as far.
- "Wrap" or "No wrap" in the status bar says whether a line that is too long for the window goes on in the next row. A click changes that for all files with the same
  ending, now and after the next start. At first, only Markdown is wrapped. Files without an ending count as one kind, and new documents belong to them.
  - It has no key: Tab reaches the button, and Enter presses it. Differences are never wrapped and have no such button. Nor do fields, except for the message of a commit.
  - The line at the top stays there when this changes, or the width of the window.
  - Up, Down, PageUp and PageDown go by rows. Home and End go to the edge of the row first, and pressed again to that of the line. Adding a caret above or below still goes by lines.
  - Only the first row has a line number and the sign of a breakpoint, and the bar of a change goes along all rows. The other rows start at the left, without the indentation of the line.
  - Known limit: in a line of more than 16 KB, such as one long word or a text that repeats itself, a row about 150 rows below the last caret can be shorter than the others after an edit.
    Another width of the window takes about 20 ms for each megabyte of a wrapped line.
- Ctrl+/ without a selection moves the caret one line down, so pressing it several times comments several lines. In Rust and Zig, a line that starts
  with `///` or `//!` counts as code: it becomes `// ///`, and comes back whole. In the other languages with `//`, only `///` does.
- HTML and CSS have no comment that ends with the line, so there each line gets a sign on both sides. If a line holds such a sign already, or is inside
  a longer comment, nothing happens: these comments cannot be inside each other. Lines in a script or a style of a page, or in a block of Markdown, get the comments of its own
  language. If its start tag or its opening signs are chosen too, the whole block is a part of what is around it and gets those of HTML. If the chosen lines need different signs, nothing
  happens either. In Markdown, neither do lines of two blocks at once get comments, nor the closing signs of a block alone.
  TOML, YAML and shell scripts get `#`, Markdown gets the comment of HTML, and JSON gets `//`, which only some readers of JSON accept.
  Some files have no colours, but their comments are known to begin with `#`: `Makefile`, `Dockerfile` and `.gitignore`. In all other files, Ctrl+/ does nothing.
- The ending of a file's name says which language it is: `.json` and `.jsonc`, `.toml`, `.yaml` and `.yml`, `.md` and `.markdown`, and `.sh`, `.bash` and `.zsh` have
  colours beside the languages with a server. So have a few well known names, such as `Cargo.lock`, `Pipfile` and `.bashrc`. Capitals do not matter, as in `README.MD`. A file whose name has no ending gets
  its language from a first line such as `#!/bin/sh` or `#!/usr/bin/env python3`, as it was when the file was opened.
  Keys in JSON, TOML and YAML are plain and their values have colours, and the name of a table in TOML has one. In Markdown, titles, the signs of
  titles, lists and quotes, code, comments and the addresses of links have colours. Nothing is bold.
- In a page, what is in `<script>` and `<style>` has the colours of JavaScript and CSS, also in comparisons. The `type` of a script counts: `application/json`, `importmap` and the like are JSON,
  `text/typescript` or `lang="ts"` is TypeScript, shaders are read as C, and what else a browser would not run, such as `text/template`, stays plain. So does the code in attributes such as `onclick`.
  A style is CSS whatever its `type` is, because Less, SCSS and Tailwind look almost the same.
  In Markdown, a block that names a language with colours has them too, as behind ```` ```rust ````.
  Known limits: in a quote of Markdown, such a block has one colour, and its lines get the comments of HTML. Behind the first 20,000 scripts, styles and blocks of a file, the rest of
  the scripts and styles is plain, and the rest of the blocks has one colour. After a `<` right before its end tag, a script seems to go on to the next end tag.
  A word that only begins like the end tag, such as `</scripture>` in a string, already ends the colours.
- Known limit: code inside of more than 50,000 other pieces of code is plain, such as the start of a sum of so many numbers.
- Known limits: a YAML file of more than 32,768 lines has no colours, because its grammar counts lines no further, and neither has one with more than
  120 levels inside of each other, or with as many pairs such as `a: 1` in one line, or with a line of more than 32,767 letters. A paragraph of Markdown with more than 10,000 bytes, or with more than 500 of the signs `*`, `_`, `~` and `[`,
  has no colours inside. A script that only its first line makes one has colours, but no tools, and none where changes are shown.
- TypeScript can do what JavaScript can: `.ts`, `.mts` and `.cts` files have types, and `.tsx` files have tags such as `<p>` too. Node runs the first three by leaving out
  the types, and does not check them. A Node older than 22.18 or 23.6 cannot, and no Node runs `.jsx` and `.tsx` files. superedit says so instead of starting one.
  Known limits: an `enum` is more than a type, and Node ends with an error that names it. Node does not follow the `paths` of a `tsconfig.json` either.
  Translations for Qt also end in `.ts`. They open as TypeScript, full of errors.
  For a file that no `tsconfig.json` covers, and for JavaScript, TypeScript's server fetches the type descriptions of the packages in use through `npm`, into its own cache. It
  runs none of their code, and it does so only in a trusted folder.
- Known limits: inside the tags of a `.jsx` or `.tsx` file, Ctrl+/ writes `//`, which is not a comment there. In a script of a page whose type superedit does not know,
  it writes the comment of HTML, because most of them are templates.
  In CSS and HTML, it does nothing behind a text or a script with the start of a comment in it, such as `"image/*"`, up to the next comment.
- Ctrl+F opens a bar above the text, and Ctrl+R the same with a second field for what takes the place of a match. If a part of one line is selected, it is what the
  user looks for, unless it is the match that was just found, or longer than 1,000 bytes. Otherwise the bar still has the last text. Matches are marked while the user types,
  and the nearest one behind the caret is selected. While the user corrects the text, that counts from where the caret was at first.
- Enter and F3 go on to the next match, Shift+Enter and Shift+F3 back, and around the end with a note. Tab goes from the first field to the second and then to the buttons.
  Escape closes the bar, in the text too if there is only one caret. After that F3 still goes on, and says at the caret if there is nothing more to find.
- Enter in the second field replaces the selected match and goes to the next one. If no match is selected, it only goes there. "Replace all" is one step to undo, and gives the
  keyboard to the document, so Ctrl+Z takes it back.
  If the text would get larger than 8 MiB, nothing is changed.
- Each line is searched by itself, so a match never goes over the end of a line, and a field has only one line. With a regular expression, `$1` in the second field
  stands for what the first group has matched, and `$0` for the whole match. `\n` is a new line, `\t` a tab, `$$` one `$` and `\\` one `\`. Any other of these signs is
  just that sign.
- Only the first 10,000 matches are marked and counted. Going from match to match and "Replace all" have no limit.
- What a program has printed is searched in the same way, if the keyboard is there. It cannot be changed, so it has no second field. The view of changes cannot be searched.
- Ctrl+Shift+F opens the **Search** panel below the text, with the selection or the word at the caret in its field, and searches all files of the folder.
  With the keyboard on a folder in the tree, it searches only in that folder: "Only in" gets its path with `/` at both ends, such as `/app/[id]/`.
  The button "In all files" of the bar does the same with the text and the switches of the bar, because some input methods keep the key,
  and so does the key while the keyboard is in the bar. An empty bar brings nothing along, by the button or by the key. Alt+3 and the icon show the panel as it was, and take the word at the caret only into an empty field.
- It searches a quarter of a second after the last letter, and at once on Enter or when a switch is turned. The switches and their keys are those of the bar.
  The second field, "Only in", takes names and paths with commas between them: `*.rs` is every file with that ending, `crates/ui` that folder from the open one on,
  `ui` every folder or file of that name, and `!target` leaves a folder out wherever it is typed. `*.{ts,tsx}` is both endings, `./src` is `src` in the open folder,
  and a `\` counts as `/`. What starts with `/` and is there is meant letter for letter, so `/app/[id]/` is that folder and no pattern.
  A path with a comma in a name can only stand alone. As with `rg -g`, a `*` in the last part names files only: `*.rs` does not search a folder `lit.rs`,
  and `*.rs/` means such folders alone. That is for what is searched: `!build-*` leaves out such folders with all that is in them. What is wrong with a field is said under it, also that it names a link to a folder, behind which nothing is searched.
- The list has a row for each file and below it one for each line, with the number of the line and the first match marked. Files come in the order of their names,
  folder by folder, so new rows only come at the end and the chosen row stays where it is. A line shows at most 250 characters around the match,
  and in a narrow window it starts shortly before the match. Down goes from a field to the first line of the list and Up at its top goes back. Enter or a click opens the file
  with the caret at the match. Escape goes back to the text and leaves the panel open.
- The head says "Searching… 12 lines in 3 files", then "214 lines in 37 files" or "No matches in the files searched. Ignored files are not searched."
  The list ends at 10,000 lines or 4 MiB of lines and paths, and the head says to narrow the search as soon as it is full. Files that are larger than 8 MiB,
  are not text in UTF-8 or cannot be read are left out and counted: "3 files were not searched", with the reasons when the mouse rests there.
  Folders that may not be opened, or whose rules for Git are too long, are counted by themselves, unless "Only in" leaves them out: "2 folders were not read".
  The files are those that "go to file" lists, so it works without Git and in a folder that is not trusted.
- A document with unsaved text is searched as it is in the window when the search begins, not as it is on disk. When a file of the list or a folder above it changes after that,
  also before its lines are there, or a tab is closed without saving its text, the lines stay as they are, and the head says "Some of these files have changed"
  with a button "Search again". In a narrow window the words of the head are cut short, and the button stays in sight.
- Ctrl+Alt+Down and Ctrl+Alt+Up go to the next and the previous line of the list from wherever the keyboard is, also while the panel is hidden. But a terminal has these keys for its program, except on a Mac.
  A chosen line to which the user has not gone yet is the first one in either direction. After the last line comes the first one, as with F2 and F3. The text gets the keyboard, and the status bar says "3 of 41"
  until the next key or click. A screen reader also hears the file and the line. While a search runs, a step past the end stays where it is, and the status bar says "Still searching".
  A file that cannot be opened says so in a line, and the next step goes on behind it. Uses are stepped through in the same way, and "Go back" leads to where the user was before the steps.
  GNOME switches workspaces with these keys, and some graphics drivers on Windows turn the screen. So Ctrl+Alt+PageDown and Ctrl+Alt+PageUp do the same, and so do the two buttons in the head of the panel.
  On a Mac, it is Cmd and not Ctrl, because VoiceOver keeps Ctrl+Option.
- A step, Enter or a click looks for the line in the text as it is then, and goes to the one with the same words. So it does not matter what was added above it, by whom, or whether that was undone.
  If several lines have the same words, it counts them from the side to which the user has not been yet, so that each is reached once, also by somebody who deletes or copies them on the way.
  Known limits: if the line itself was changed, the caret goes to its old number, or to another line with the same words. If the list does not have all lines with these words, such as a list of uses or one that was cut short,
  a step after a change can lead to one that is not in the list, or twice to the same one. There is no replacing in all files. "Only in" still walks the whole folder.
  A document whose file is gone or ignored is not searched, and a change by another program to a file of the list is not noticed in a folder that cannot be watched.
  A pattern without `/` at its start, such as `link/lib.rs`, finds nothing behind a link to a folder and does not say why. And with `src/*.rs`,
  a folder beside `src` that cannot be read is counted too.
- Alt+F7 lists where the name at the caret is used, in the same panel under the title "Uses of area". So does its button "Find uses", because GNOME keeps the key.
  The list is what the language server knows: another thing with the same name is not in it. The definition is, and also the names in imports if the server counts them.
  The rows, their keys and their limits are those of a search. Files outside the open folder come last, with their whole path. Going to a use notes the way back.
  The head says "Asking ty…", then "5 lines in 3 files" or "No uses were found". The list gets the keyboard, unless the user has gone on meanwhile.
  What is known at once, such as that there is no name or that the folder is not trusted, is said at the caret, and no panel opens.
- While uses are shown, the panel has no fields. "Back to the search" and Ctrl+Shift+F show them again and search, and Alt+3 shows the uses as they were.
  Lines under the head say why some uses may be missing: the server is still loading the project, for which it gets ten seconds, or it sees only a part of it.
  "Search again" asks about the same place, which moves with its text, as long as that tab is open. Another search or other uses end the question that is under way.
  If the document was edited before the answer came, the panel says so and shows no lines. Other files that have changed since are left out and counted.
- A panel key shows the panel and moves the focus there. If the focus is there already, it hides the panel and goes back to the editor.
  Escape goes back without hiding it. If there is no document and no panel, the workspace itself has the focus.
- Ctrl twice: the second press is held, and then each Up or Down adds a caret. It ends when Ctrl is let go or the editor loses the focus.
  Otherwise the keys keep their normal meaning. Its bindings are added last, because the last one wins.
  Known limits: the first Up or Down must come within a second after the first press is let go, because GPUI waits no longer.
  Ctrl+click and then Ctrl+Up within a second adds a caret too. So does pressing Ctrl, going to another window and back, and then Ctrl+Up,
  all within a second.
- On a Mac, a shifted sign arrives as that sign: Cmd+Shift+] is `cmd-}`. The tests press what the system really sends.
- Known limits of other keyboards: where a digit needs Shift, as on a French one, Alt+1, Ctrl+4 and Cmd+1 need it too.
  A German Mac has no key for Cmd+Shift+] and Cmd+Shift+[, but Ctrl+Tab and Ctrl+Shift+Tab work there.
  Ctrl+Shift+\` needs a key with both `` ` `` and `~`, as on a US keyboard. On others, the button in the bar opens the branches.
  On Windows, both keys to reformat write `ł` and `Ł` with a Polish keyboard, and nothing is reformatted. That comes from reading GPUI and was not tried.
  Ctrl+Alt+S writes `ś` there in the same way. The button in the bar chooses the tools on every keyboard. Ctrl+Alt+Z writes `ż`, and there a click on the bar or the arrow does it.
- The keys for the size of the letters go by the sign, and every keyboard has `.` and `,`. With Shift, a German or Swiss one sends `:` and `;`, which count as well.
  The normal size is on `/` and `?`, wherever they are. Known limits: where Shift makes `?` of the comma, as on a French, Czech or Hungarian keyboard, Alt+Shift+, sets the normal size.
  On Linux, GPUI takes Shift+. and Shift+, for each other with a Russian keyboard and others whose letters are not Latin. Without Shift, all of them do what they should.
- Alt codes on Windows, such as Alt+130 for `é`, are no shortcuts. Known limit: while Num Lock is off, a code fails if 4, 6 or 0 is its first
  digit, or follows a 5 at the start. GPUI does not say that these keys are on the number pad.
  And after Alt+Up, Down, Home, End, PageUp or PageDown, the shortcuts Alt+Left, Alt+Right and Alt+Insert wait until Alt is let go.

## Themes and font
There are three themes, each dark and light:

| Theme | Colours | Tab in front |
| --- | --- | --- |
| Slate, the default | Cool grey with an indigo accent | A rounded shape |
| Paper | Black, white and thin lines | Bold, with a thin line under it |
| Dusk | Blue with a coral accent | Joined to the text |

- A theme is one struct of named colours and the shape of its tabs. Everything else is drawn in the same way for all three. A pull request that needs a new colour adds all six values.
- The last two buttons of the status bar name the theme and the mode: `System`, `Light` or `Dark`. A click goes to the next one, for the whole window at once. The keyboard stays on the button.
- `System` is the default. It follows the desktop, also while the program runs. If a Linux desktop does not say what it wants, that is light.
- Both choices are in one small file in the state folder. If it is missing or damaged, they are Slate and System. Other open windows take a change over when they start again.
- A test computes the contrast of every pair of text and background that is really drawn. Each must be at least 4.5, which is what the accessibility guidelines (WCAG AA) ask for.
- The highlighter keeps what kind of code each piece is, not its colour. Otherwise a change of theme would leave the old colours in place.
- Known limit: on Linux and Windows the title bar of the system keeps the colours of the desktop, also if the user chose another mode.

**The terminal** has these colours in each theme:

| Number | Colour |
| --- | --- |
| 0 to 7 | Faint text a quarter of the way to the colour of the caret, error, added, warning, modified, magenta, cyan, text. Only magenta and cyan are there for the terminal alone |
| 8 | Faint text. Shells use it for what they suggest |
| 9 to 15 | As 1 to 7, a quarter of the way to the colour of the caret, so they stand out more |
| 0 behind letters | The background of the panels. All the colours can be read on it |
| 16 to 255 | The usual cube of colours and the greys, the same in every theme |

- Letters and background without a colour of their own have those of the text.
- If a program puts letters on a colour and the theme has chosen one of the two, the contrast is at least 4.5 or the letters change: to the background of the theme
  or the colour of its caret, whichever can be read better. On a few colours from 16 on, the better one has only about 4.
  The first 16 are about equally bright, so on each other the letters always change: there, all of them have one colour. Only black behind letters is another one, see above.
- Colours from 16 on and exact ones stay as the program wants them, on each other and on the background of the theme. If that is reversed, the background becomes the letters, and these change if they cannot be read.
- Lines, blocks and the arrows of some prompts are shapes and not letters, so they keep the colour that the program wants and have the same as the background beside them.
  superedit draws them itself, up to the edge of their cell, because the lines of the font would leave gaps between rows that are this high.
- Dim letters go up to a third of the way to what is behind them, and those of the theme only as far as they are easy to read. Reverse swaps the two colours.
- Bold letters have the same colour in Geist Mono Bold, because on plain text a stronger colour could not be seen. Code is never bold.

Code is shown in Geist Mono Regular, which is part of the program under its own licence (OFL 1.1). That licence is in the repository and in every release package. Size 13, lines 22 high, unless the user wants it larger or smaller. Its ligatures are switched off (`calt` and `liga`): they draw `!=` as one sign,
so that columns do not line up and the caret has no place inside. Characters that it lacks, such as most of Greek, come from a font of the system.
On Linux, emoji and signs that the font of the text lacks, such as `⚠` and `❄`, come from Noto Emoji first, which is also part of the program. That holds for the whole window. They have
one colour, that of the text. A character that no font has is shown as a box, which is a sign of Geist Mono. The coloured emoji font of some systems, such as Fedora,
cannot be drawn by GPUI, which leaves a gap for the few newest emoji that only this font has. Code, differences and what a program prints show a box in the faint colour there, as wide as the emoji.
A keycap such as `1️⃣` can overlap what follows it in notices, questions, tooltips and the messages of problems. Names of files, folders and branches show it whole.

The size of the letters goes from 8 to 32, for all code, differences, terminals and what programs print. Their lines grow with them. Panels, tabs and fields stay as they are, also the message of a commit.
The status bar shows the new size for two seconds. For the keys, the line at the top stays there, and for the wheel the line under the mouse does. The caret stays in view if it was.
One notch of the wheel is one size. On a touchpad it is 66 pixels, and slow movements add up. A swipe stays what it began as: one that scrolls does not change the size if Ctrl is pressed before it has come to rest.
On a Mac, only the fingers count for the size, and not how far a swipe rolls on without them. Known limit: Windows does not say when the fingers are gone, so a fast flick there goes further.
While the mouse selects something, another size changes nothing about that until the mouse or its wheel moves.
Known limit: if Windows is set to scroll one or two lines for each notch, a size takes three or two notches.
A long line in the output of a hook that is wrapped can move a little. In a terminal, the wheel changes the size but the three keys go to its program, because editors that run there use them.
That program hears how many rows and columns there are 0.2 seconds after the last change. A smaller or larger number in the file counts as 8 or 32.

## Pull requests

| PR | Needs | Passes when |
| --- | --- | --- |
| keys | app | Each shortcut marked `keys` above does what it says on each system. Focus goes to the right place after opening, hiding, closing the last tab and answering a question |
| title-bar | app | With the decorations left to us, the row appears, and its close button asks like every other way to close: Save, Discard, Cancel. When the system draws them again, it is gone |
| look: Slate in dark and light, following the system; the font; the stripe with `Files`; the title, "+" and edge of the panel; tabs, the line of the caret, the status bar. One click in the tree selects, two open | keys | A coloured document goes from dark to light and back without an edit. All pairs have enough contrast. `a -> b` is as wide as six digits on each system |
| themes: Paper and Dusk, the two buttons, remembering the choice | look | Each click changes the whole window. Dark stays dark when the desktop changes, and going back to System follows it at once. The choice is there after a restart, and a damaged file does no harm |
| the three panels | look | As in [design.md](design.md). Language comes first and brings the place for panels at the bottom. Git also brings the name of the branch, and marks the lines that changed since the last commit. It compares the file with that commit directly, and hides the marks while the text differs from the file |
| commands: those above, Tab and Shift+Tab indent the chosen lines | keys | Each command is one step to undo, with several carets and in every line ending |
| find: in the open file and in what a program has printed | look | It finds what `git grep` finds. Replacing everything is one step to undo. No key waits for a search, also in the largest file |
| go to file | look | The list has the files that Git would list, also in a folder without Git or without trust. Saving works while a large folder is read |
| search in all files | find, go to file | It finds the lines that `git grep` finds, in the files that "go to file" lists and in unsaved text. A new search ends the one before, and saving never waits for one |
| recent folders | go to file | The list comes without waiting for any folder. After ten other folders in the same window, no backend and no view of an earlier one is left |
| environments | go to file | The bar names what the language in front uses. A choice reaches the server and the next debugging at once, holds after a restart, and is never replaced when it is gone |

The last three can be built beside the panels. "Go to file" walks the folder with the `ignore` crate, the one that ripgrep uses, on a thread of its own, because the file
worker also reads the files that are opened. One walk runs at a time, links to folders are not followed, and it stops at 100,000 files or 32 MiB of paths and says so.
Another copy of the repository below the open folder, as `git worktree add` makes it, is left out. Otherwise each file would be there once for each copy.
A file that Git tracks although a rule ignores it is missing from the list, but not from the tree.
The search in all files uses the same walk, in the order of the names, and reads the files on four threads.
