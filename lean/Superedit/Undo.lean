import Superedit.Slice

/-!
# Editing, undo, redo and the recovery journal

This file proves three promises about the text a user types:

- `undo_exact`: taking a change back gives exactly the text from before it.
- `undo_all`: after any mix of edits, undos, redos and cancels, pressing undo until nothing is left gives the first text.
- `recover_exact`: after a crash, replaying the journal gives exactly the text that was on screen.

It models `Buffer` in the Rust crate `text`, and the journal that the interface writes.

A small example. The text is `abcd`. One change makes two edits at once: `b` becomes `xyz`, and `d` goes away.
Both edits give their place in the *old* text, so `d` is at 3 to 4.

    abcd  ->  axyzc

To take it back, `xyz` at 1 to 4 becomes `b`, and `d` is put back at 5. That is 5 and not 3, because the first edit
made the text two longer. Getting such a shift wrong is the kind of mistake these proofs rule out.

Where the model is simpler than the Rust code:

- A text is a list of numbers, one for each byte. There is no size limit, and no rule against cutting a character in half.
- Every edit is its own undo step. Rust can also join an edit to the step before it, and typing does so for almost every
  key. So most real undo steps are made by the Rust function `join`, which is not modelled.
- The journal is a list in memory. Writing it to a file and reading it back are left out.
- Selections, and the mark that says which text is on disk, are left out.
-/

namespace Superedit

/-- A text, as its bytes. -/
abbrev Text := List Nat

/-- Replaces the bytes from `start` up to, but not including, `stop`. -/
structure Edit where
  start : Nat
  stop : Nat
  insert : Text
  deriving DecidableEq

/-! ## Doing a change and taking it back -/

/-- The edits of one change must lie inside the text, be sorted, and not overlap. Two may touch. -/
def Valid (t : Text) (es : List Edit) : Prop :=
  (∀ e ∈ es, e.start ≤ e.stop ∧ e.stop ≤ t.length) ∧
  es.Pairwise (fun earlier later => earlier.stop ≤ later.start)

instance (t : Text) (es : List Edit) : Decidable (Valid t es) :=
  inferInstanceAs (Decidable (_ ∧ _))

/-- Makes all edits of a change. The last one goes first, so that the places of the others stay right. -/
def apply (t : Text) : List Edit → Text
  | [] => t
  | e :: es =>
    let rest := apply t es
    rest.take e.start ++ e.insert ++ rest.drop e.stop

/-- Makes the inverse of each edit. `added` and `removed` count the bytes that the edits before it put in and took out. -/
def invertFrom (t : Text) (added removed : Nat) : List Edit → List Edit
  | [] => []
  | e :: es =>
    let start := e.start + added - removed
    { start, stop := start + e.insert.length, insert := slice t e.start e.stop } ::
      invertFrom t (added + e.insert.length) (removed + (e.stop - e.start)) es

/-- The edits that take `es` back. `t` is the text from before `es`. -/
def invert (t : Text) (es : List Edit) : List Edit :=
  invertFrom t 0 0 es

/-- The example from the top of this file. 97 is `a`. It also shows that `Valid` allows a change with several edits. -/
example :
    let old := [97, 98, 99, 100]
    let es : List Edit := [⟨1, 2, [120, 121, 122]⟩, ⟨3, 4, []⟩]
    Valid old es ∧ apply old es = [97, 120, 121, 122, 99] ∧ invert old es = [⟨1, 4, [98]⟩, ⟨5, 5, [100]⟩] := by
  decide

/-- The new text from `position` in the old text onwards. The proof uses this to read a change from left to right. -/
def newTextFrom (t : Text) (position : Nat) : List Edit → Text
  | [] => t.drop position
  | e :: es => slice t position e.start ++ e.insert ++ newTextFrom t e.stop es

/-- Text before the first edit does not change, and `newTextFrom` describes the rest. -/
theorem apply_eq_newTextFrom (t : Text) (es : List Edit) (position : Nat)
    (valid : Valid t es) (ahead : ∀ e ∈ es, position ≤ e.start) :
    apply t es = t.take position ++ newTextFrom t position es := by
  induction es generalizing position with
  | nil => simp [apply, newTextFrom]
  | cons e es ih =>
    obtain ⟨bounds, sorted⟩ := valid
    rw [List.pairwise_cons] at sorted
    have ⟨forward, inside⟩ := bounds e (by simp)
    have rest := ih e.stop ⟨fun x h => bounds x (by simp [h]), sorted.2⟩ sorted.1
    have length : (t.take e.stop).length = e.stop := by simp [Nat.min_eq_left inside]
    simp only [apply, newTextFrom, rest]
    rw [List.take_append_of_le_length (by omega), List.take_take, Nat.min_eq_left forward,
      List.drop_left' length, ← take_append_slice t (ahead e (by simp))]
    simp only [List.append_assoc]

/-- Taking a change back, for a text of which the part before `position` is already `done`.
`moved` says that this part became longer or shorter by exactly what the two counts say. -/
theorem apply_invertFrom (t : Text) (es : List Edit) (position added removed : Nat) (done : Text)
    (valid : Valid t es) (ahead : ∀ e ∈ es, position ≤ e.start)
    (moved : done.length + removed = position + added) :
    apply (done ++ newTextFrom t position es) (invertFrom t added removed es) = done ++ t.drop position := by
  induction es generalizing position added removed done with
  | nil => simp [apply, invertFrom, newTextFrom]
  | cons e es ih =>
    obtain ⟨bounds, sorted⟩ := valid
    rw [List.pairwise_cons] at sorted
    have ⟨forward, inside⟩ := bounds e (by simp)
    have before := ahead e (by simp)
    let kept := done ++ slice t position e.start
    have start : e.start + added - removed = kept.length := by
      simp [kept, length_slice (Nat.le_trans forward inside)]; omega
    have rest := ih e.stop (added + e.insert.length) (removed + (e.stop - e.start)) (kept ++ e.insert)
      ⟨fun x h => bounds x (by simp [h]), sorted.2⟩ sorted.1 (by simp; omega)
    calc apply (done ++ newTextFrom t position (e :: es)) (invertFrom t added removed (e :: es))
      _ = kept ++ slice t e.start e.stop ++ t.drop e.stop := by
        have whole : done ++ newTextFrom t position (e :: es) = kept ++ e.insert ++ newTextFrom t e.stop es := by
          simp [newTextFrom, kept]
        simp only [whole, invertFrom, apply, rest, start]
        exact replace_middle ..
      _ = done ++ t.drop position := by
        simp only [kept, List.append_assoc, slice_append_drop t forward, slice_append_drop t before]

/-- Taking a change back gives exactly the text from before it. -/
theorem undo_exact {t : Text} {es : List Edit} (h : Valid t es) : apply (apply t es) (invert t es) = t := by
  have forward := apply_eq_newTextFrom t es 0 h (by simp)
  have back := apply_invertFrom t es 0 0 0 [] h (by simp) (by simp)
  simpa [invert, forward] using back

/-! ## The undo history -/

/-- One undo step: what it did, and what takes it back. Both are edits of a single change. -/
structure Step where
  edits : List Edit
  inverse : List Edit

/-- An open document. The newest step comes first in both stacks. The version rises with every change. -/
structure State where
  text : Text
  undo : List Step
  redo : List Step
  version : Nat

/-- A document that was just opened. -/
def start (t : Text) : State :=
  { text := t, undo := [], redo := [], version := 0 }

/-- What a user can do to a text. -/
inductive Op where
  | edit (es : List Edit)
  | undo
  | redo
  /-- An undo that cannot be done again, for text that an input method gave up. -/
  | cancel

/-- Puts edits in the order of their places. Edits at the same place keep their order. -/
def sortEdits (es : List Edit) : List Edit :=
  es.mergeSort (fun a b => a.start < b.start ∨ (a.start = b.start ∧ a.stop ≤ b.stop))

/-- Carries out one `Op`. Gives the new document and the change to write in the journal, or `none` if nothing happened.
Nothing happens if the edits are not valid, if they insert and remove nothing, or if there is nothing to undo or redo. -/
def step (s : State) : Op → State × Option (List Edit)
  | .edit es =>
    let sorted := sortEdits es
    let edits := sorted.filter (fun e => e.start ≠ e.stop ∨ e.insert ≠ [])
    if Valid s.text sorted ∧ edits ≠ [] then
      let new := { edits, inverse := invert s.text edits }
      ({ text := apply s.text edits, undo := new :: s.undo, redo := [], version := s.version + 1 }, some edits)
    else (s, none)
  | .undo =>
    match s.undo with
    | [] => (s, none)
    | last :: older =>
      ({ text := apply s.text last.inverse, undo := older, redo := last :: s.redo, version := s.version + 1 },
        some last.inverse)
  | .redo =>
    match s.redo with
    | [] => (s, none)
    | next :: later =>
      ({ text := apply s.text next.edits, undo := next :: s.undo, redo := later, version := s.version + 1 },
        some next.edits)
  | .cancel =>
    match s.undo with
    | [] => (s, none)
    | last :: older =>
      ({ text := apply s.text last.inverse, undo := older, redo := [], version := s.version + 1 }, some last.inverse)

/-- Carries out a list of `Op`s, one after the other. -/
def run (s : State) (ops : List Op) : State :=
  ops.foldl (fun s op => (step s op).1) s

/-- Presses undo once for every step in the undo stack. -/
def undoAll (s : State) : State :=
  run s (List.replicate s.undo.length .undo)

/-- `made` belongs to the text `t`: its edits can be done there, and its inverse takes them back. -/
def Fits (t : Text) (made : Step) : Prop :=
  Valid t made.edits ∧ made.inverse = invert t made.edits

/-- The undo stack leads back from the text `now` to the text `first`, one step at a time. -/
def LeadsBack (first now : Text) : List Step → Prop
  | [] => now = first
  | last :: older => ∃ before, Fits before last ∧ now = apply before last.edits ∧ LeadsBack first before older

/-- The redo stack leads on from the text `now`, one step at a time. -/
def LeadsOn (now : Text) : List Step → Prop
  | [] => True
  | next :: later => Fits now next ∧ LeadsOn (apply now next.edits) later

/-- What stays true whatever the user does: both stacks fit the text. -/
def Sound (first : Text) (s : State) : Prop :=
  LeadsBack first s.text s.undo ∧ LeadsOn s.text s.redo

theorem step_sound {first : Text} {s : State} (op : Op) (sound : Sound first s) : Sound first (step s op).1 := by
  obtain ⟨back, on⟩ := sound
  cases op with
  | edit es =>
    simp only [step]
    split
    case isTrue ok =>
      obtain ⟨⟨bounds, sorted⟩, _⟩ := ok
      have valid : Valid s.text ((sortEdits es).filter (fun e => e.start ≠ e.stop ∨ e.insert ≠ [])) :=
        ⟨fun e h => bounds e (List.mem_filter.mp h).1, sorted.filter _⟩
      exact ⟨⟨s.text, ⟨valid, rfl⟩, rfl, back⟩, trivial⟩
    case isFalse => exact ⟨back, on⟩
  | undo =>
    simp only [step]
    split
    case h_1 => exact ⟨back, on⟩
    case h_2 last older stack =>
      rw [stack] at back
      obtain ⟨before, fits, now, back⟩ := back
      have text : apply s.text last.inverse = before := by rw [now, fits.2, undo_exact fits.1]
      simp only [Sound, text]
      exact ⟨back, fits, now ▸ on⟩
  | redo =>
    simp only [step]
    split
    case h_1 => exact ⟨back, on⟩
    case h_2 next later stack =>
      rw [stack] at on
      exact ⟨⟨s.text, on.1, rfl, back⟩, on.2⟩
  | cancel =>
    simp only [step]
    split
    case h_1 => exact ⟨back, on⟩
    case h_2 last older stack =>
      rw [stack] at back
      obtain ⟨before, fits, now, back⟩ := back
      have text : apply s.text last.inverse = before := by rw [now, fits.2, undo_exact fits.1]
      simp only [Sound, text]
      exact ⟨back, trivial⟩

theorem run_sound {first : Text} {s : State} (ops : List Op) (sound : Sound first s) : Sound first (run s ops) := by
  induction ops generalizing s with
  | nil => exact sound
  | cons op ops ih => exact ih (step_sound op sound)

/-- One undo for every step in the stack ends with an empty stack. -/
theorem undoAll_empties (s : State) : (undoAll s).undo = [] := by
  obtain ⟨text, undo, redo, version⟩ := s
  induction undo generalizing text redo version with
  | nil => rfl
  | cons last older ih => exact ih ..

/-- After any mix of edits, undos, redos and cancels, undoing everything gives the first text. -/
theorem undo_all (t : Text) (ops : List Op) : (undoAll (run (start t) ops)).text = t := by
  have sound : Sound t (start t) := ⟨rfl, trivial⟩
  have undone : Sound t (undoAll (run (start t) ops)) := run_sound _ (run_sound ops sound)
  have back := undone.1
  rwa [undoAll_empties] at back

/-! ## The recovery journal -/

/-- What the journal file says about a text with unsaved changes: the text it started from, and then the edits of every change. -/
structure Journal where
  base : Text
  lines : List (List Edit)

/-- The changes that a list of `Op`s makes, in order. An undo is a change like any other. -/
def changes (s : State) : List Op → List (List Edit)
  | [] => []
  | op :: ops => (step s op).2.toList ++ changes (step s op).1 ops

/-- The journal of a document that was opened with the text `t`. -/
def journal (t : Text) (ops : List Op) : Journal :=
  { base := t, lines := changes (start t) ops }

/-- Recovery after a crash: makes every change again. -/
def replay (j : Journal) : Text :=
  j.lines.foldl apply j.base

/-- Replaying works from any state, not only from a new document. So it also holds for the journal that is started
again after a save, while the undo history is kept. -/
theorem replay_changes (s : State) (ops : List Op) : (changes s ops).foldl apply s.text = (run s ops).text := by
  induction ops generalizing s with
  | nil => rfl
  | cons op ops ih =>
    have one : (step s op).2.toList.foldl apply s.text = (step s op).1.text := by
      cases op <;> simp only [step] <;> split <;> rfl
    rw [changes, List.foldl_append, one, ih]
    rfl

/-- Replaying the journal gives exactly the text on screen. This holds for every list `ops`, so also for only the first
few things the user did. That is why a journal that lost its last lines still gives a text that was once on screen. -/
theorem recover_exact (t : Text) (ops : List Op) : replay (journal t ops) = (run (start t) ops).text :=
  replay_changes (start t) ops

end Superedit
