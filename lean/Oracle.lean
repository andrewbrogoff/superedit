import Superedit

/-!
# The oracle: gives the right answer for any case

This program runs the definitions that the theorems are about. The Rust test in `tests/oracle.rs` sends it random cases and
compares its answers with those of the Rust code. It reads one case from each line, and answers each with one line, at once.

Everything is a decimal number. Numbers are separated by spaces, lists of numbers by `,`, and the parts of a case by `|`.
A part may be empty, and extra spaces do no harm. There are three kinds of case:

**`edits | text | operation | operation ...`** opens a text and does things to it. An operation is `undo`, `redo`, `cancel`, or
the edits of one change. Each edit is a start, an end, and then the bytes to insert. The answer is the version, the text, and
one part for each change that was made, which is what the journal holds:

    edits | 97 98 99 | 0 1 120 121, 2 3 | undo
    2 | 97 98 99 | 0 1 120 121,2 3 | 0 2 97,3 3 99

**`selections | selections`** tidies selections. Each is an anchor and a head. The answer has the first and last place of each:

    selections | 7 7, 4 2, 3 5, 7 7
    2 5,7 7

**`stage | file | chosen | hunk | hunk ...`** cuts the hunks between their edits, and stages the chosen lines. These are three lists:
1 if the added lines of an edit come first, or else 0, then the numbers of the chosen old lines, and of the new ones. A hunk has a list with its old and new start, and one with its lines, each as two numbers: 0 for a line that is in both files,
1 for a removed one or 2 for an added one, and then the line. The answer has the old and new start and the old and new number
of lines of each piece, the corrected new start of each hunk with a chosen line, and the resulting file. It is `not a diff` if the hunks do
not fit the file, because `stage_exact` promises nothing then:

    stage | 1 2 3 4 | 0, 2, 4 | 0 0, 2 24 2 25 0 1 0 2 1 3 2 26 0 4
    0 0 2 4,2 4 2 2 | 0 | 1 2 26 4

A line that cannot be read stops the program with an error.
-/

open Superedit

def readNumbers (list : String) : Option (List Nat) :=
  ((list.splitOn " ").filter (· ≠ "")).mapM String.toNat?

/-- Reads lists of numbers. If there is nothing at all, there are no lists, rather than one empty list. -/
def readLists (part : String) : Option (List (List Nat)) :=
  if part.all (· = ' ') then some [] else (part.splitOn ",").mapM readNumbers

def readEdit : List Nat → Option Edit
  | start :: stop :: insert => some { start, stop, insert }
  | _ => none

def readOp (part : String) : Option Op :=
  match part.trimAscii.toString with
  | "undo" => some .undo
  | "redo" => some .redo
  | "cancel" => some .cancel
  | edits => do some (.edit (← (← readLists edits).mapM readEdit))

def readSelection : List Nat → Option Sel
  | [anchor, head] => some { anchor, head }
  | _ => none

def readLines : List Nat → Option (List Line)
  | [] => some []
  | 0 :: line :: rest => (.same line :: ·) <$> readLines rest
  | 1 :: line :: rest => (.removed line :: ·) <$> readLines rest
  | 2 :: line :: rest => (.added line :: ·) <$> readLines rest
  | _ => none

def readHunk (part : String) : Option GitHunk := do
  match ← (part.splitOn ",").mapM readNumbers with
  | [[oldStart, newStart], lines] => some { oldStart, newStart, lines := ← readLines lines }
  | _ => none

def writeNumbers (numbers : List Nat) : String :=
  " ".intercalate (numbers.map toString)

def writeEdits (edits : List Edit) : String :=
  ",".intercalate (edits.map fun e => writeNumbers (e.start :: e.stop :: e.insert))

def answerEdits (text : Text) (ops : List Op) : String :=
  let final := run (start text) ops
  let made := (journal text ops).lines
  " | ".intercalate (toString final.version :: writeNumbers final.text :: made.map writeEdits)

def answerSelections (selections : List Sel) : String :=
  ",".intercalate ((normalize selections).map fun s => writeNumbers [s.first, s.last])

def readChoice (part : String) : Option (Bool × Choice) := do
  match ← readLists part with
  | [[first], removed, added] => some (first = 1, { removed := removed.contains, added := added.contains })
  | _ => none

def answerStage (file : File) (addedFirst : Bool) (choice : Choice) (hunks : List GitHunk) : String :=
  let pieces := hunks.flatMap GitHunk.cut
  let selected := select choice addedFirst hunks
  let cuts := pieces.map fun h => writeNumbers [h.oldStart, h.newStart, h.old.length, h.new.length]
  match decide (Hunks file (hunks.map GitHunk.whole)), gitApply file selected with
  | true, some result =>
    s!"{",".intercalate cuts} | {writeNumbers (selected.map (·.newStart))} | {writeNumbers result}"
  | _, _ => "not a diff"

/-- Answers one case, or gives `none` if it cannot be read. -/
def answer (case : String) : Option String := do
  match case.splitOn "|" with
  | kind :: first :: rest =>
    match kind.trimAscii.toString, rest with
    | "edits", ops => some (answerEdits (← readNumbers first) (← ops.mapM readOp))
    | "selections", [] => some (answerSelections (← (← readLists first).mapM readSelection))
    | "stage", chosen :: hunks => do
      let (addedFirst, choice) ← readChoice chosen
      some (answerStage (← readNumbers first) addedFirst choice (← hunks.mapM readHunk))
    | _, _ => none
  | _ => none

-- The examples from the top of this file.
#guard answer "edits | 97 98 99 | 0 1 120 121, 2 3 | undo" = some "2 | 97 98 99 | 0 1 120 121,2 3 | 0 2 97,3 3 99"
#guard answer "selections | 7 7, 4 2, 3 5, 7 7" = some "2 5,7 7"
#guard answer "stage | 1 2 3 4 | 0, 2, 4 | 0 0, 2 24 2 25 0 1 0 2 1 3 2 26 0 4" = some "0 0 2 4,2 4 2 2 | 0 | 1 2 26 4"

partial def main : IO Unit := do
  let line ← (← IO.getStdin).getLine
  if line = "" then return -- The end of the input. An empty line would still have its line ending.
  match answer line.trimAscii.toString with
  | some text => IO.println text
  | none => throw (IO.userError s!"cannot read this case: {line}")
  (← IO.getStdout).flush
  main
