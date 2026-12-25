import Superedit.Slice

/-!
# Staging some of the hunks of a file

This file proves one promise, `stage_exact`: when the user stages some hunks of a diff, Git's copy of the file gets
exactly those hunks and nothing else changes.

It models `select_hunks` in the Rust crate `git`, and what `git apply` does with the result. The hunks come from
`RawHunk::cut`, which cuts those of Git between two edits. `cut_hunks` proves that the pieces are a correct diff too,
so the promise holds for them.

A small example. The old file has the lines `a b c d`. The diff has two hunks: `x y` goes in before `a`, and `c` becomes `z`.

    hunk 0: old line 0, new line 0, puts in x y
    hunk 1: old line 2, new line 4, turns c into z

Git puts a hunk at its *new* line, which counts on all hunks above it being there. If the user stages only hunk 1, there
is no `c` at line 4. So `select` corrects the new line to 2, and the result is `a b z d`.

Unstaging is the same thing: Git makes the diff that leads back, and the user chooses hunks from that one.

Where the model is simpler than the real thing:

- A line is a number. Only whether two lines are equal matters here.
- Lines count from 0 everywhere. A Git diff counts from 1, except that a side without lines has the line before it.
- When the old lines of a hunk are not at its new line, real Git looks for them nearby. The model gives `none` instead.
  `stage_exact` proves that this never happens, so Git has no reason to look elsewhere.
- Real Git also refuses a hunk that it takes for the top or the end of the file, if the file has other lines there. For the top it
  goes by an old start of 0 or 1, and for the end by there being no unchanged lines below the last edit. The model has neither rule. Our
  hunks fit both: `RawHunk::cut` leaves the unchanged lines with the edit above them, and `Repo::apply_hunks` writes the old
  start 2 for lines that go in right below line 1. A test in `git` stages each change of every small file with the real Git.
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

/-- `select`, from the hunk number `position` on. The other two numbers count the old and new lines of the hunks left out so far. -/
def selectFrom (keep : Nat → Bool) (position leftOutRemoved leftOutAdded : Nat) : List Hunk → List Hunk
  | [] => []
  | h :: hs =>
    if keep position then
      { h with newStart := h.newStart + leftOutRemoved - leftOutAdded } ::
        selectFrom keep (position + 1) leftOutRemoved leftOutAdded hs
    else selectFrom keep (position + 1) (leftOutRemoved + h.old.length) (leftOutAdded + h.new.length) hs

/-- Keeps the chosen hunks, and corrects where they start in the new file. -/
def select (keep : Nat → Bool) (hs : List Hunk) : List Hunk :=
  selectFrom keep 0 0 0 hs

/-- Applies hunks the way `git apply` does: one after the other, each at its new line in the file as it is by then. -/
def gitApply (file : File) : List Hunk → Option File
  | [] => some file
  | h :: hs =>
    if slice file h.newStart (h.newStart + h.old.length) = h.old then
      gitApply (file.take h.newStart ++ h.new ++ file.drop (h.newStart + h.old.length)) hs
    else none

/-- `rebuild`, from the hunk number `position` and the old line `line` on. -/
def rebuildFrom (file : File) (keep : Nat → Bool) (position line : Nat) : List Hunk → File
  | [] => file.drop line
  | h :: hs =>
    slice file line h.oldStart ++ (if keep position then h.new else h.old) ++
      rebuildFrom file keep (position + 1) h.oldEnd hs

/-- What staging should give. This walks down the old file and swaps in the chosen hunks. It never looks at a new line
number, so it cannot share a mistake with `select`. -/
def rebuild (file : File) (keep : Nat → Bool) (hs : List Hunk) : File :=
  rebuildFrom file keep 0 0 hs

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

/-- If Git's diff is correct, so is the one with all its hunks cut. So `stage_exact` holds for the changes that the user sees. -/
theorem cut_hunks {file : File} {gs : List GitHunk} (whole : Hunks file (gs.map GitHunk.whole)) :
    Hunks file (gs.flatMap GitHunk.cut) :=
  cut_hunks_from 0 0 0 whole

/-- The example from the top of this file, with 1 for `a`. It also shows a real diff that `Hunks` allows. -/
example :
    let file := [1, 2, 3, 4]
    let hs : List Hunk := [⟨0, 0, [], [24, 25]⟩, ⟨2, 4, [3], [26]⟩]
    let keep := fun position => position == 1
    Hunks file hs ∧ select keep hs = [⟨2, 2, [3], [26]⟩] ∧
      gitApply file (select keep hs) = some [1, 2, 26, 4] ∧ rebuild file keep hs = [1, 2, 26, 4] := by
  decide

/-- The proof walks down the file. The part before `line` is already `done`, and the rest is still as in the old file.
`moved` says how far the two have drifted apart: by all hunks so far, except the ones left out. -/
theorem gitApply_selectFrom {file : File} {keep : Nat → Bool} {hs : List Hunk}
    (position line removed added leftOutRemoved leftOutAdded : Nat) (done : File)
    (hunks : HunksFrom file line removed added hs) (inside : line ≤ file.length)
    (moved : done.length + removed + leftOutAdded = line + added + leftOutRemoved) :
    gitApply (done ++ file.drop line) (selectFrom keep position leftOutRemoved leftOutAdded hs)
      = some (done ++ rebuildFrom file keep position line hs) := by
  induction hs generalizing position line removed added leftOutRemoved leftOutAdded done with
  | nil => simp [selectFrom, gitApply, rebuildFrom]
  | cons h hs ih =>
    obtain ⟨ahead, fits, matching, newStart, hunks⟩ := hunks
    have forward : h.oldStart ≤ h.oldEnd := Nat.le_add_right ..
    let before := done ++ slice file line h.oldStart
    have length : before.length = done.length + (h.oldStart - line) := by
      simp [before, length_slice (Nat.le_trans forward fits)]
    have whole : done ++ file.drop line = before ++ h.old ++ file.drop h.oldEnd := by
      rw [← slice_append_drop file ahead, ← slice_append_drop file forward, matching]
      simp [before]
    have oldEnd : h.oldEnd = h.oldStart + h.old.length := rfl
    simp only [selectFrom, rebuildFrom]
    split
    case isTrue =>
      have place : h.newStart + leftOutRemoved - leftOutAdded = before.length := by omega
      have found : slice (before ++ h.old ++ file.drop h.oldEnd) before.length (before.length + h.old.length) = h.old := by
        rw [slice, ← List.length_append, List.take_left, List.drop_left]
      have rest := ih (position + 1) h.oldEnd (removed + h.old.length) (added + h.new.length)
        leftOutRemoved leftOutAdded (before ++ h.new) hunks fits (by simp; omega)
      simp only [gitApply, place, whole, found, replace_middle, rest, ite_true]
      simp [before]
    case isFalse =>
      have rest := ih (position + 1) h.oldEnd (removed + h.old.length) (added + h.new.length)
        (leftOutRemoved + h.old.length) (leftOutAdded + h.new.length) (before ++ h.old) hunks fits (by simp; omega)
      rw [whole, rest]
      simp [before]

/-- Git finds every chosen hunk at its corrected line, and the result is the old file with exactly those hunks. -/
theorem stage_exact {old : File} {hs : List Hunk} (keep : Nat → Bool) (h : Hunks old hs) :
    gitApply old (select keep hs) = some (rebuild old keep hs) :=
  gitApply_selectFrom 0 0 0 0 0 0 [] h (Nat.zero_le _) rfl

end Superedit
