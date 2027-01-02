import Superedit.Slice

/-!
# Staging some of the changed lines of a file

This file proves one promise, `stage_exact`: when the user stages some lines of a diff, Git's copy of the file gets
exactly those and nothing else changes. To stage a whole change is to stage all of its lines.

It models `select_lines` in the Rust crate `git`, and what `git apply` does with the result. The user sees the hunks that
`RawHunk::cut` makes, by cutting those of Git between two edits. `cut_hunks` proves that the pieces are a correct diff too, so
the line numbers in them, which say what was chosen, are the right ones.

A small example. The old file has the lines `a b c d`. The diff has two hunks: `x y` goes in before `a`, and `c` becomes `z`.

    hunk 0: old line 0, new line 0, puts in x y
    hunk 1: old line 2, new line 4, turns c into z

Git puts a hunk at its *new* line, which counts on all hunks above it being there. If the user stages only hunk 1, there
is no `c` at line 4. So `select` corrects the new line to 2, and the result is `a b z d`.

If the user stages only the line `y`, hunk 0 has only that one. If they stage only that `c` is gone, hunk 1 puts in nothing. And if they
stage only `z`, then `c` becomes an unchanged line of hunk 1, with `z` below it.

Unstaging is the same thing: Git makes the diff that leads back, and the user chooses lines from that one. There the added lines
are the ones of the last commit, so they come first if only some are chosen.

Where the model is simpler than the real thing:

- A line is a number. Only whether two lines are equal matters here.
- Lines count from 0 everywhere. A Git diff counts from 1, except that a side without lines has the line before it.
- When the old lines of a hunk are not at its new line, real Git looks for them nearby. The model gives `none` instead.
  `stage_exact` proves that this never happens, so Git has no reason to look elsewhere.
- Real Git also refuses a hunk that it takes for the top or the end of the file, if the file has other lines there. For the top it
  goes by an old start of 0 or 1, and for the end by there being no unchanged lines below the last edit. The model has neither rule. Our
  hunks fit both, because they begin and end where those of Git do. A test in `git` stages each change of every small file with the real Git.
- The last line of a real file can be without a line ending. If a line follows it in the result, `select_lines` gives it one.
-/

namespace Superedit

/-- A file, as its lines. -/
abbrev File := List Nat

/-- One changed part of a file: the lines `old` became the lines `new`. Lines of context are in both.
`newStart` is where it starts in the new file, which has all hunks. -/
structure Hunk where
  oldStart : Nat
  newStart : Nat
  old : List Nat
  new : List Nat
  deriving DecidableEq

/-- The first line of the old file that comes after a hunk. -/
def Hunk.oldEnd (h : Hunk) : Nat := h.oldStart + h.old.length

/-- What is true of the hunks after `line`, when the hunks before it took out `removed` lines and put in `added`. -/
def HunksFrom (file : File) (line removed added : Nat) : List Hunk → Prop
  | [] => True
  | h :: hs =>
    line ≤ h.oldStart ∧ h.oldEnd ≤ file.length ∧ slice file h.oldStart h.oldEnd = h.old ∧
    h.newStart + removed = h.oldStart + added ∧
    HunksFrom file h.oldEnd (removed + h.old.length) (added + h.new.length) hs

/-- `hs` is a correct diff of `file`. Its hunks are in order and do not overlap, their old lines are the ones in the file,
and each new start is the old start, moved by the lines that the hunks before it put in and took out. -/
def Hunks (file : File) (hs : List Hunk) : Prop := HunksFrom file 0 0 0 hs

instance decideHunksFrom (file : File) : (line removed added : Nat) → (hs : List Hunk) →
    Decidable (HunksFrom file line removed added hs)
  | _, _, _, [] => isTrue trivial
  | _, removed, added, h :: hs =>
    have := decideHunksFrom file h.oldEnd (removed + h.old.length) (added + h.new.length) hs
    inferInstanceAs (Decidable (_ ∧ _ ∧ _ ∧ _ ∧ _))

instance (file : File) (hs : List Hunk) : Decidable (Hunks file hs) :=
  decideHunksFrom file 0 0 0 hs

/-- A line of a hunk as Git prints it: in both files, only in the old one, or only in the new one. -/
inductive Line where
  | same (line : Nat)
  | removed (line : Nat)
  | added (line : Nat)
  deriving DecidableEq

def oldLines : List Line → List Nat
  | [] => []
  | .same line :: rest | .removed line :: rest => line :: oldLines rest
  | .added _ :: rest => oldLines rest

def newLines : List Line → List Nat
  | [] => []
  | .same line :: rest | .added line :: rest => line :: newLines rest
  | .removed _ :: rest => newLines rest

/-- Cuts the lines of a hunk above each edit but the first, so that a piece has one edit and the unchanged lines below it.
`piece` is what the current one has so far. `edited` says whether that has an edit, and `passed` whether it is over. -/
def cutLines (piece : List Line) (edited passed : Bool) : List Line → List (List Line)
  | [] => [piece]
  | .same line :: rest => cutLines (piece ++ [.same line]) edited edited rest
  | line :: rest =>
    if passed then piece :: cutLines [line] true false rest else cutLines (piece ++ [line]) true false rest

/-- Makes hunks of pieces that follow each other. -/
def hunksOf (oldStart newStart : Nat) : List (List Line) → List Hunk
  | [] => []
  | piece :: rest =>
    ⟨oldStart, newStart, oldLines piece, newLines piece⟩ ::
      hunksOf (oldStart + (oldLines piece).length) (newStart + (newLines piece).length) rest

/-- A hunk as Git prints it. It can have several edits. -/
structure GitHunk where
  oldStart : Nat
  newStart : Nat
  lines : List Line

def GitHunk.whole (g : GitHunk) : Hunk := ⟨g.oldStart, g.newStart, oldLines g.lines, newLines g.lines⟩

/-- Cuts a hunk between its edits. -/
def GitHunk.cut (g : GitHunk) : List Hunk := hunksOf g.oldStart g.newStart (cutLines [] false false g.lines)

/-- Which changed lines are chosen, by their number in the old or in the new file. -/
structure Choice where
  removed : Nat → Bool
  added : Nat → Bool

/-- One edit with each new line beside the old one that it replaces. -/
def pairs (addedFirst : Bool) : List Nat → List Nat → List Line
  | old :: olds, new :: news =>
    (if addedFirst then [.added new, .removed old] else [.removed old, .added new]) ++ pairs addedFirst olds news
  | _, _ => []

/-- The lines of one edit, in the order in which they stand if only some of them are chosen. -/
def orderedEdit (addedFirst : Bool) (olds news : List Nat) : List Line :=
  if olds.length = news.length then pairs addedFirst olds news
  else if addedFirst then news.map .added ++ olds.map .removed
  else olds.map .removed ++ news.map .added

/-- Puts the lines of each edit in that order. `olds` and `news` are those of the current edit so far. -/
def ordered (addedFirst : Bool) (olds news : List Nat) : List Line → List Line
  | [] => orderedEdit addedFirst olds news
  | .same line :: rest => orderedEdit addedFirst olds news ++ .same line :: ordered addedFirst [] [] rest
  | .removed line :: rest => ordered addedFirst (olds ++ [line]) news rest
  | .added line :: rest => ordered addedFirst olds (news ++ [line]) rest

/-- Only the chosen lines still change something. `old` and `new` are the numbers of the first line in the two files. -/
def chooseLines (choice : Choice) (old new : Nat) : List Line → List Line
  | [] => []
  | .same line :: rest => .same line :: chooseLines choice (old + 1) (new + 1) rest
  | .removed line :: rest =>
    (if choice.removed old then .removed line else .same line) :: chooseLines choice (old + 1) new rest
  | .added line :: rest =>
    if choice.added new then .added line :: chooseLines choice old (new + 1) rest else chooseLines choice old (new + 1) rest

def Line.isSame : Line → Bool
  | .same _ => true
  | _ => false

/-- `select`, when the hunks above have taken out and put in so many lines. -/
def selectFrom (choice : Choice) (addedFirst : Bool) (takenOut putIn : Nat) : List GitHunk → List Hunk
  | [] => []
  | g :: gs =>
    let lines := chooseLines choice g.oldStart g.newStart (ordered addedFirst [] [] g.lines)
    if lines.all Line.isSame then selectFrom choice addedFirst takenOut putIn gs
    else
      ⟨g.oldStart, g.oldStart + putIn - takenOut, oldLines lines, newLines lines⟩ ::
        selectFrom choice addedFirst (takenOut + (oldLines lines).length) (putIn + (newLines lines).length) gs

/-- Makes hunks with only the chosen lines, and corrects where they start in the new file. -/
def select (choice : Choice) (addedFirst : Bool) (gs : List GitHunk) : List Hunk :=
  selectFrom choice addedFirst 0 0 gs

/-- Applies hunks the way `git apply` does: one after the other, each at its new line in the file as it is by then. -/
def gitApply (file : File) : List Hunk → Option File
  | [] => some file
  | h :: hs =>
    if slice file h.newStart (h.newStart + h.old.length) = h.old then
      gitApply (file.take h.newStart ++ h.new ++ file.drop (h.newStart + h.old.length)) hs
    else none

/-- What is there of some lines once the chosen ones have changed: the old lines that stay and the new ones that come. -/
def linesAfter (choice : Choice) (old new : Nat) : List Line → List Nat
  | [] => []
  | .same line :: rest => line :: linesAfter choice (old + 1) (new + 1) rest
  | .removed line :: rest => (if choice.removed old then [] else [line]) ++ linesAfter choice (old + 1) new rest
  | .added line :: rest => (if choice.added new then [line] else []) ++ linesAfter choice old (new + 1) rest

/-- `rebuild`, from the old line `line` on. -/
def rebuildFrom (file : File) (choice : Choice) (addedFirst : Bool) (line : Nat) : List GitHunk → File
  | [] => file.drop line
  | g :: gs =>
    slice file line g.oldStart ++ linesAfter choice g.oldStart g.newStart (ordered addedFirst [] [] g.lines) ++
      rebuildFrom file choice addedFirst g.whole.oldEnd gs

/-- What staging should give. This walks down the old file and changes the chosen lines. It knows nothing about hunks with fewer
lines or other starts, so it cannot share a mistake with `select`. -/
def rebuild (file : File) (choice : Choice) (addedFirst : Bool) (gs : List GitHunk) : File :=
  rebuildFrom file choice addedFirst 0 gs

/-- Two edits with one unchanged line between them, which goes to the upper piece. -/
example : GitHunk.cut ⟨0, 0, [.same 1, .removed 2, .added 3, .same 4, .added 5, .same 6]⟩ =
    [⟨0, 0, [1, 2, 4], [1, 3, 4]⟩, ⟨3, 3, [6], [5, 6]⟩] := by
  decide

theorem oldLines_append (above below : List Line) : oldLines (above ++ below) = oldLines above ++ oldLines below := by
  induction above with
  | nil => rfl
  | cons line _ ih => cases line <;> simp [oldLines, ih]

theorem newLines_append (above below : List Line) : newLines (above ++ below) = newLines above ++ newLines below := by
  induction above with
  | nil => rfl
  | cons line _ ih => cases line <;> simp [newLines, ih]

/-- Cutting loses no line and changes no order. -/
theorem flatten_cutLines (piece : List Line) (edited passed : Bool) (lines : List Line) :
    (cutLines piece edited passed lines).flatten = piece ++ lines := by
  induction lines generalizing piece edited passed with
  | nil => simp [cutLines]
  | cons line _ ih => cases line <;> cases passed <;> simp [cutLines, ih]

theorem cutLines_ne_nil (piece : List Line) (edited passed : Bool) (lines : List Line) :
    cutLines piece edited passed lines ≠ [] := by
  induction lines generalizing piece edited passed with
  | nil => simp [cutLines]
  | cons line _ ih => cases line <;> cases passed <;> simp [cutLines, ih]

/-- One hunk is as good as two that follow each other. -/
theorem split_hunk {file : File} {line removed added oldStart newStart : Nat} {hs : List Hunk} (above below : List Line)
    (whole : HunksFrom file line removed added
      (⟨oldStart, newStart, oldLines (above ++ below), newLines (above ++ below)⟩ :: hs)) :
    HunksFrom file line removed added (⟨oldStart, newStart, oldLines above, newLines above⟩ ::
      ⟨oldStart + (oldLines above).length, newStart + (newLines above).length, oldLines below, newLines below⟩ :: hs) := by
  simp only [HunksFrom, Hunk.oldEnd, oldLines_append, newLines_append, List.length_append, ← Nat.add_assoc] at whole ⊢
  obtain ⟨ahead, fits, matching, newStart, rest⟩ := whole
  obtain ⟨first, second⟩ := slice_of_append matching
  exact ⟨ahead, by omega, first, newStart, Nat.le_refl _, fits, second, by omega, rest⟩

/-- Pieces that follow each other are as good as one hunk with all their lines. -/
theorem split_hunks {file : File} {line removed added oldStart newStart : Nat} {hs : List Hunk} (pieces : List (List Line))
    (some : pieces ≠ []) (whole : HunksFrom file line removed added
      (⟨oldStart, newStart, oldLines pieces.flatten, newLines pieces.flatten⟩ :: hs)) :
    HunksFrom file line removed added (hunksOf oldStart newStart pieces ++ hs) := by
  induction pieces generalizing line removed added oldStart newStart with
  | nil => contradiction
  | cons piece rest ih =>
    cases rest with
    | nil => simpa [hunksOf] using whole
    | cons next rest =>
      obtain ⟨ahead, fits, matching, newStart, below⟩ := split_hunk piece (next :: rest).flatten whole
      exact ⟨ahead, fits, matching, newStart, ih (by simp) below⟩

theorem cut_hunks_from {file : File} {gs : List GitHunk} (line removed added : Nat)
    (whole : HunksFrom file line removed added (gs.map GitHunk.whole)) :
    HunksFrom file line removed added (gs.flatMap GitHunk.cut) := by
  induction gs generalizing line removed added with
  | nil => trivial
  | cons g gs ih =>
    obtain ⟨ahead, fits, matching, newStart, below⟩ := whole
    refine split_hunks _ (cutLines_ne_nil _ _ _ _) ?_
    rw [flatten_cutLines]
    exact ⟨ahead, fits, matching, newStart, ih _ _ _ below⟩

/-- If Git's diff is correct, so is the one with all its hunks cut, which is what the user sees. -/
theorem cut_hunks {file : File} {gs : List GitHunk} (whole : Hunks file (gs.map GitHunk.whole)) :
    Hunks file (gs.flatMap GitHunk.cut) :=
  cut_hunks_from 0 0 0 whole

/-- The example from the top of this file, with 1 for `a`. It also shows a real diff that `Hunks` allows. -/
example :
    let file := [1, 2, 3, 4]
    let gs : List GitHunk := [⟨0, 0, [.added 24, .added 25]⟩, ⟨2, 4, [.removed 3, .added 26]⟩]
    let choice : Choice := ⟨(· == 2), (· == 4)⟩
    Hunks file (gs.map GitHunk.whole) ∧ select choice false gs = [⟨2, 2, [3], [26]⟩] ∧
      gitApply file (select choice false gs) = some [1, 2, 26, 4] ∧ rebuild file choice false gs = [1, 2, 26, 4] := by
  decide

/-- The second of two replaced lines, and the second of three that took the place of one. -/
example :
    chooseLines ⟨(· == 1), (· == 1)⟩ 0 0 (ordered false [] [] [.removed 1, .removed 2, .added 3, .added 4]) =
      [.same 1, .removed 2, .added 4] ∧
    chooseLines ⟨fun _ => false, (· == 1)⟩ 0 0 (ordered false [] [] [.removed 1, .added 2, .added 3, .added 4]) =
      [.same 1, .added 3] := by
  decide

theorem sides_of_removed (lines : List Nat) :
    oldLines (lines.map .removed) = lines ∧ newLines (lines.map .removed) = [] := by
  induction lines <;> simp_all [oldLines, newLines]

theorem sides_of_added (lines : List Nat) : oldLines (lines.map .added) = [] ∧ newLines (lines.map .added) = lines := by
  induction lines <;> simp_all [oldLines, newLines]

theorem sides_of_pairs (addedFirst : Bool) (olds news : List Nat) (same : olds.length = news.length) :
    oldLines (pairs addedFirst olds news) = olds ∧ newLines (pairs addedFirst olds news) = news := by
  induction olds generalizing news with
  | nil => cases news <;> simp_all [pairs, oldLines, newLines]
  | cons old olds ih =>
    cases news with
    | nil => simp at same
    | cons new news => cases addedFirst <;> simp_all [pairs, oldLines, newLines]

theorem sides_of_edit (addedFirst : Bool) (olds news : List Nat) :
    oldLines (orderedEdit addedFirst olds news) = olds ∧ newLines (orderedEdit addedFirst olds news) = news := by
  unfold orderedEdit
  split
  · exact sides_of_pairs addedFirst olds news ‹_›
  · split <;> simp [oldLines_append, newLines_append, sides_of_removed, sides_of_added]

/-- The order changes neither the old file nor the new one. -/
theorem sides_of_ordered (addedFirst : Bool) (olds news : List Nat) (lines : List Line) :
    oldLines (ordered addedFirst olds news lines) = olds ++ oldLines lines ∧
      newLines (ordered addedFirst olds news lines) = news ++ newLines lines := by
  induction lines generalizing olds news with
  | nil => simp [ordered, sides_of_edit, oldLines, newLines]
  | cons line _ ih =>
    cases line <;> simp [ordered, oldLines_append, newLines_append, sides_of_edit, oldLines, newLines, ih]

/-- Whatever is chosen, the hunk still begins with the same old lines. -/
theorem oldLines_chooseLines (choice : Choice) (old new : Nat) (lines : List Line) :
    oldLines (chooseLines choice old new lines) = oldLines lines := by
  induction lines generalizing old new with
  | nil => rfl
  | cons line _ ih => cases line <;> simp only [chooseLines] <;> (try split) <;> simp [oldLines, ih]

theorem newLines_chooseLines (choice : Choice) (old new : Nat) (lines : List Line) :
    newLines (chooseLines choice old new lines) = linesAfter choice old new lines := by
  induction lines generalizing old new with
  | nil => rfl
  | cons line _ ih => cases line <;> simp only [chooseLines, linesAfter] <;> (try split) <;> simp [newLines, ih]

theorem nothing_changes {lines : List Line} (same : lines.all Line.isSame) : newLines lines = oldLines lines := by
  induction lines with
  | nil => rfl
  | cons line _ ih => cases line <;> simp_all [Line.isSame, oldLines, newLines]

/-- The proof walks down the file. The part before `line` is already `done`, and the rest is still as in the old file.
`moved` says how far the two have drifted apart. -/
theorem gitApply_selectFrom {file : File} {choice : Choice} {addedFirst : Bool} {gs : List GitHunk}
    (line removed added takenOut putIn : Nat) (done : File)
    (hunks : HunksFrom file line removed added (gs.map GitHunk.whole)) (inside : line ≤ file.length)
    (moved : done.length + takenOut = line + putIn) :
    gitApply (done ++ file.drop line) (selectFrom choice addedFirst takenOut putIn gs)
      = some (done ++ rebuildFrom file choice addedFirst line gs) := by
  induction gs generalizing line removed added takenOut putIn done with
  | nil => simp [selectFrom, gitApply, rebuildFrom]
  | cons g gs ih =>
    obtain ⟨(ahead : line ≤ g.oldStart), fits, (matching : slice file g.oldStart _ = oldLines g.lines), _, hunks⟩ := hunks
    have forward : g.oldStart ≤ g.whole.oldEnd := Nat.le_add_right ..
    let before := done ++ slice file line g.oldStart
    have length : before.length = done.length + (g.oldStart - line) := by
      simp [before, length_slice (Nat.le_trans forward fits)]
    have whole : done ++ file.drop line = before ++ oldLines g.lines ++ file.drop g.whole.oldEnd := by
      rw [← slice_append_drop file ahead, ← slice_append_drop file forward, matching]
      simp [before]
    have oldEnd : g.whole.oldEnd = g.oldStart + (oldLines g.lines).length := rfl
    have old := oldLines_chooseLines choice g.oldStart g.newStart (ordered addedFirst [] [] g.lines)
    have new := newLines_chooseLines choice g.oldStart g.newStart (ordered addedFirst [] [] g.lines)
    rw [(sides_of_ordered addedFirst [] [] g.lines).1, List.nil_append] at old
    simp only [selectFrom, rebuildFrom, ← new]
    generalize chooseLines choice g.oldStart g.newStart (ordered addedFirst [] [] g.lines) = lines at old ⊢
    split
    case isTrue same =>
      have rest := ih _ _ _ takenOut putIn (before ++ oldLines g.lines) hunks fits (by simp; omega)
      rw [whole, rest, nothing_changes same, old]
      simp [before]
    case isFalse =>
      have place : g.oldStart + putIn - takenOut = before.length := by omega
      have found : slice (before ++ oldLines g.lines ++ file.drop g.whole.oldEnd) before.length
          (before.length + (oldLines g.lines).length) = oldLines g.lines := by
        rw [slice, ← List.length_append, List.take_left, List.drop_left]
      have rest := ih _ _ _ (takenOut + (oldLines g.lines).length) (putIn + (newLines lines).length)
        (before ++ newLines lines) hunks fits (by simp; omega)
      simp only [gitApply, place, whole, old, found, replace_middle, rest, ite_true]
      simp [before]

/-- Git finds every hunk with chosen lines at its corrected line, and the result is the old file with exactly those lines changed. -/
theorem stage_exact {old : File} {gs : List GitHunk} (choice : Choice) (addedFirst : Bool)
    (h : Hunks old (gs.map GitHunk.whole)) :
    gitApply old (select choice addedFirst gs) = some (rebuild old choice addedFirst gs) :=
  gitApply_selectFrom 0 0 0 0 0 [] h (Nat.zero_le _) rfl

end Superedit
