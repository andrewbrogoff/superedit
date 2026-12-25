# Look and feel

superedit should feel familiar to people who come from another IDE, above all from JetBrains' tools: everything is where they expect it, and the shortcuts are the ones they know.
But it looks like itself. The colours, the icons, the shape of the tabs and the names are our own, and no part of them is taken from another IDE.
All three council members approved this plan. [design.md](design.md) says how everything else is built.

## The window
From top to bottom:
- **Bar**: the project and the branch at the left, the debugger at the right. It appears once a panel has something to put there, so not in the first version.
  The system draws the title bar above it. GNOME on Wayland draws none for us, so there we draw a row with the title and the buttons.
- **Stripe** at the left edge: one icon for each panel, `Files` and `Changes` above, `Debug` and `Problems` below. The open ones have a filled shape behind them. An icon comes with its panel.
- **Files** beside the stripe: a title with "+" for a new file, the tree, and an edge to drag. One click selects, two open.
- **Tabs and text.** A tab shows its ×, a mark for unsaved text and the words about a conflict, as it does now.
- **Problems** and **Debug** below the text.
- **Status bar**: the path, the caret and the line ending, then the theme and the mode. If there is little room, the path is cut first.

Rules for all of it:
- What the user has to act on stays a line with buttons in the window. The status bar only informs, except for its two buttons.
- Every command on a key that a desktop may keep for itself also has a button.
- We draw our icons as lines on a canvas, in the code. There are no image files. A bar with a triangle means "resume" everywhere, so we use it only for that. Starting the debugger is a triangle with a dot, like a breakpoint.
- Beside the text, each mark has a place of its own: a breakpoint on the line number, where a click sets or removes it, changes since the last commit as a thin bar at the edge of the text, and problems under the code.
  Between the line number and that bar comes one narrow column. From phase 2, a test has a triangle there that runs it, and its last result.
  In phase 3, marks that say how well code was checked join them. A file without either has no such column.
- A triangle that points to the right starts or resumes something. One that points up means that something is wrong.
- A message says in plain words what happened, and then the technical name.
- Not planned: a settings screen with many pages, choosing a keymap, colours made by the user, bold code, panels that are still empty.

## Shortcuts

| What | Linux and Windows | macOS | Comes with |
| --- | --- | --- | --- |
| Close the tab | Ctrl+F4, Ctrl+4 | Cmd+W | keys |
| Next, previous tab | Alt+Right, Alt+Left, or Ctrl+Tab, Ctrl+Shift+Tab | Cmd+Shift+], Cmd+Shift+[, or Ctrl+Tab, Ctrl+Shift+Tab | keys |
| Files | Alt+1 | Cmd+1 | keys |
| Hide the panel that has the focus | Shift+Escape | Shift+Escape | keys |
| Redo | Ctrl+Shift+Z | Cmd+Shift+Z | keys |
| New file | Alt+Insert | Cmd+N | keys |
| Caret above, below | Ctrl twice and hold, then Up or Down | Option twice and hold, then Up or Down | keys |
| Caret at the mouse | Alt+Shift+click, Alt+click | Option+Shift+click, Option+click | keys |
| Changes, Debug, Problems | Alt+0, Alt+5, Alt+6 | Cmd+0, Cmd+5, Cmd+6 | panels |
| Complete, go to definition | Ctrl+Space, Ctrl+B or Ctrl+click | Ctrl+Space, Cmd+B or Cmd+click | panels |
| Go back | Ctrl+Alt+Left | Cmd+[ | panels |
| Rename | Shift+F6 | Shift+F6 | panels |
| Next, previous problem | F2, Shift+F2 | F2, Shift+F2 | panels |
| What is wrong at the caret | Ctrl+F1 | Cmd+F1 | panels |
| Write a commit message | Ctrl+K | Cmd+K | panels |
| Debug, stop | Shift+F9, Ctrl+F2 or Ctrl+2 | Ctrl+D, Cmd+F2 | panels |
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
| Go to a file | Ctrl+Shift+N, or Shift twice | Cmd+Shift+O, or Shift twice | go to file |

- KDE uses Ctrl+F2 and Ctrl+F4 to switch desktops. So Ctrl+2, 4 and 8 do the same as Ctrl+F2, F4 and F8, everywhere, and we need not know the desktop.
  It uses Ctrl+F1 too. There, resting the mouse on a problem shows the same message, and so does the panel.
- A command on lines takes the lines that hold a caret or a part of a selection. Lines next to each other move and are copied as one block.
- Ctrl+D copies what is selected behind itself, and selects the copy. Without a selection, it copies the line.
- Tab indents the lines if anything is selected, and types one level of indentation otherwise. Shift+Tab unindents, also without a selection.
  So Shift+Tab does not leave the editor. One level is what the lines around have, or else what is usual for the language.
  In a `Makefile` it is always a tab, because `make` takes nothing else.
- Enter goes one level deeper after an opening bracket, and after `:` in Python. Between two brackets, or between the tags of an element, the closing one goes to
  a line of its own. A closing bracket that is typed as the first thing in its line goes back to the indentation of the line with its opening one, except in Python,
  where the indentation says what belongs to a block. Brackets in strings and comments do not count. Shift+Enter does what Enter does at the end of the line.
- In code, an opening bracket or quote brings its closing one, if there is nothing right behind the caret but a blank, a closing bracket, `,`, `;`, `:`, `<` or `>`.
  A quote does so only as the first thing of a text: not behind a letter or digit, except behind letters that belong to the text, as in `f""`. Three quotes
  bring three in Python. In Rust, `'` is most often a lifetime and stays alone. With a selection, both signs go around it, and it stays selected.
  A bracket whose other one is there already gets none, as when the `{` of `if a {` is typed again above its lines.
- Nothing is closed in strings, comments and macros, nor behind `\`. In HTML only the values of attributes are closed, and in the text between the tags
  of JavaScript only `{`. A missing sign is better than a wrong one.
- A closing sign that is typed in front of the same sign steps over it, if none is missing around it: `foo(1|)` needs no other one, but
  `foo(bar(1|)` does. It does not matter who typed it or when. Stepping over changes no text, so there is nothing to undo.
  A closing bracket as the first thing in its line also steps over blanks before the one that is there.
- Backspace between two signs with nothing in them takes both. With only spaces before the caret, it goes back to the level before.
- Known limits of typing:
  - Code that no language allows can end up with closing signs too many, as in `f(a b "c")`, where a comma is missing.
  - After `{`, `(` or `[`, Enter and a line of code, the closing sign typed in a new line comes on top of the one that is there already. Typed in the line of that one, it does not.
  - In scripts and styles of a page, and in files without colours, nothing is closed.
  - 20,000 characters before and behind the caret are searched for the other bracket, or with several carets, each its part of them.
    If it is farther away, an opening one gets a new one.
  - A quote or accent that a dead key makes closes nothing.
  - Some very large files, such as a list of 100,000 lines, take a fraction of a second to read again after each bracket, quote or Enter. Until then
    only the code near the caret is known as it is now. With several carets, a text over several lines that was begun a moment ago is only known at the first one.
  - With many carets, a bracket, a quote or Enter takes longer: about a frame or two with 900 in a very large file, and up to a quarter of a second with 3,000.
- If the caret is beside a bracket, that bracket and its other one get a thin box. If there is one on each side of the caret, the one behind it counts.
  With several carets, the newest decides. A bracket without another one gets no box, and neither do brackets in strings and comments.
- Home goes to the first letter of the line, and from there to the start of the line. Pressed again, it goes back to the first letter. Shift+Home selects as far.
- Ctrl+/ without a selection moves the caret one line down, so pressing it several times comments several lines. In Rust and Zig, a line that starts
  with `///` or `//!` counts as code: it becomes `// ///`, and comes back whole. In the other languages with `//`, only `///` does.
- HTML and CSS have no comment that ends with the line, so there each line gets a sign on both sides. If a line holds such a sign already, or is inside
  a longer comment, nothing happens: these comments cannot be inside each other. Lines in a script or a style of a page get the comments of its own
  language. If its start tag is chosen too, the whole block is a part of the page and gets those of HTML. If the chosen lines need different signs, nothing
  happens either.
  Some files have no colours, but their comments are known to begin with `#`: `.toml`, `.yaml`, `.yml`, `.sh`, `.bash`, `.zsh`, `Makefile`, `Dockerfile`
  and `.gitignore`. In all other files, Ctrl+/ does nothing.
- Known limits: inside the tags of a `.jsx` file, and in a script of a page that holds no JavaScript, Ctrl+/ writes `//`, which is not a comment there.
  In CSS and HTML, it does nothing behind a text or a script with the start of a comment in it, such as `"image/*"`, up to the next comment.
- A panel key shows the panel and moves the focus there. If the focus is there already, it hides the panel and goes back to the editor.
  Escape goes back without hiding it. If there is no document and no panel, the workspace itself has the focus.
- Ctrl twice: the second press is held, and then each Up or Down adds a caret. It ends when Ctrl is let go or the editor loses the focus.
  Otherwise the keys keep their normal meaning. Its bindings are added last, because the last one wins.
  Known limits: the first Up or Down must come within a second after the first press is let go, because GPUI waits no longer.
  Ctrl+click and then Ctrl+Up within a second adds a caret too. So does pressing Ctrl, going to another window and back, and then Ctrl+Up,
  all within a second. Two Shift+clicks within a second open the list of files.
- On a Mac, a shifted sign arrives as that sign: Cmd+Shift+] is `cmd-}`. The tests press what the system really sends.
- Known limits of other keyboards: where a digit needs Shift, as on a French one, Alt+1, Ctrl+4 and Cmd+1 need it too.
  A German Mac has no key for Cmd+Shift+] and Cmd+Shift+[, but Ctrl+Tab and Ctrl+Shift+Tab work there.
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
- Two buttons at the right end of the status bar name the theme and the mode: `System`, `Light` or `Dark`. A click goes to the next one, for the whole window at once. The keyboard stays on the button.
- `System` is the default. It follows the desktop, also while the program runs. If a Linux desktop does not say what it wants, that is light.
- Both choices are in one small file in the state folder. If it is missing or damaged, they are Slate and System. Other open windows take a change over when they start again.
- A test computes the contrast of every pair of text and background that is really drawn. Each must be at least 4.5, which is what the accessibility guidelines (WCAG AA) ask for.
- The highlighter keeps what kind of code each piece is, not its colour. Otherwise a change of theme would leave the old colours in place.
- Known limit: on Linux and Windows the title bar of the system keeps the colours of the desktop, also if the user chose another mode.

Code is shown in Geist Mono Regular, which is part of the program under its own licence (OFL 1.1). That licence is in the repository and in every release package. Size 13, lines 22 high. Its ligatures are switched off (`calt` and `liga`): they draw `!=` as one sign,
so that columns do not line up and the caret has no place inside. Characters that it lacks, such as most of Greek, come from a font of the system.
On Linux, emoji and signs that the font of the text lacks, such as `⚠` and `❄`, come from Noto Emoji first, which is also part of the program. That holds for the whole window. They have
one colour, that of the text. The coloured emoji font of some systems, such as Fedora, cannot be drawn by GPUI, which then leaves a gap.

## Pull requests

| PR | Needs | Passes when |
| --- | --- | --- |
| keys | app | Each shortcut marked `keys` above does what it says on each system. Focus goes to the right place after opening, hiding, closing the last tab and answering a question |
| title-bar | app | With the decorations left to us, the row appears, and its close button asks like every other way to close: Save, Discard, Cancel. When the system draws them again, it is gone |
| look: Slate in dark and light, following the system; the font; the stripe with `Files`; the title, "+" and edge of the panel; tabs, the line of the caret, the status bar. One click in the tree selects, two open | keys | A coloured document goes from dark to light and back without an edit. All pairs have enough contrast. `a -> b` is as wide as six digits on each system |
| themes: Paper and Dusk, the two buttons, remembering the choice | look | Each click changes the whole window. Dark stays dark when the desktop changes, and going back to System follows it at once. The choice is there after a restart, and a damaged file does no harm |
| the three panels | look | As in [design.md](design.md). Language comes first and brings the place for panels at the bottom. Git also brings the name of the branch, and marks the lines that changed since the last commit. It compares the file with that commit directly, and hides the marks while the text differs from the file |
| commands: those above, Tab and Shift+Tab indent the chosen lines | keys | Each command is one step to undo, with several carets and in every line ending |
| find: in the open file, plain text | look | Replacing everything is one step to undo |
| go to file | look | The list has the files that Git would list, also in a folder without Git or without trust. Saving works while a large folder is read |

The last three can be built beside the panels. "Go to file" walks the folder with the `ignore` crate, the one that ripgrep uses, on a thread of its own, because the file
worker also saves. One walk runs at a time, links to folders are not followed, and it stops at 100,000 files and says so.
A file that Git tracks although a rule ignores it is missing from the list, but not from the tree.
Searching the contents of files comes after it, see [plan.md](plan.md).
