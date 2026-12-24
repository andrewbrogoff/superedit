/-!
# Tidying selections

With many cursors, a move can make selections overlap. This file proves two promises about the function that tidies them:

- `normalize_disjoint`: the result is sorted, and no two selections overlap or touch.
- `normalize_covers`: the result covers exactly the places that were covered before.

It models `normalize` in the Rust crate `text`.

A small example. Two carets are at 7, and two selections run from 4 to 2 and from 3 to 5. The carets become one, and so
do the selections, because both cover 3 and 4:

    7-7, 4-2, 3-5, 7-7  ->  2-5, 7-7

Where the model is simpler than the Rust code: a merged selection always runs forwards here, while Rust also decides at
which end its caret goes. Rust moves a caret out of the middle of a CR LF line ending first, which is left out.
-/

namespace Superedit

/-- Selected text, or a plain caret when both ends are equal. The `head` is the caret, and may come before the `anchor`. -/
structure Sel where
  anchor : Nat
  head : Nat
  deriving DecidableEq

/-- The end that comes first in the text. -/
def Sel.first (s : Sel) : Nat := min s.anchor s.head

/-- The end that comes last in the text. -/
def Sel.last (s : Sel) : Nat := max s.anchor s.head

/-- `a` ends before `b` starts. This is strict: two selections that touch, or two equal carets, are not `Before` each other. -/
def Before (a b : Sel) : Prop := a.last < b.first

/-- Some selection contains the place `p`. Both ends count, so a caret covers its own place. -/
def Covered (ss : List Sel) (p : Nat) : Prop := ∃ s ∈ ss, s.first ≤ p ∧ p ≤ s.last

theorem covered_cons {s : Sel} {ss : List Sel} {p : Nat} :
    Covered (s :: ss) p ↔ (s.first ≤ p ∧ p ≤ s.last) ∨ Covered ss p := by
  simp [Covered]

/-- Goes through sorted selections. `current` grows for as long as the next one overlaps or touches it. -/
def mergeFrom (current : Sel) : List Sel → List Sel
  | [] => [current]
  | next :: rest =>
    if next.first ≤ current.last then
      mergeFrom { anchor := current.first, head := max current.last next.last } rest
    else current :: mergeFrom next rest

/-- Sorts selections by where they start, and merges those that overlap or touch. -/
def normalize (ss : List Sel) : List Sel :=
  match ss.mergeSort (fun a b => a.first ≤ b.first) with
  | [] => []
  | s :: rest => mergeFrom s rest

#guard normalize [⟨7, 7⟩, ⟨4, 2⟩, ⟨3, 5⟩, ⟨7, 7⟩] = [⟨2, 5⟩, ⟨7, 7⟩]

/-- The order that `normalize` sorts into. -/
def Sorted (ss : List Sel) : Prop := ss.Pairwise (fun a b => a.first ≤ b.first)

theorem sort_sorted (ss : List Sel) : Sorted (ss.mergeSort (fun a b => a.first ≤ b.first)) := by
  have sorted := List.pairwise_mergeSort (le := fun a b : Sel => decide (a.first ≤ b.first))
    (by simp; omega) (by simp; omega) ss
  simpa [Sorted] using sorted

/-- Growing `current` over a selection that starts later does not change where it starts. -/
theorem first_grown {current next : Sel} : (Sel.mk current.first (max current.last next.last)).first = current.first := by
  simp only [Sel.first, Sel.last]; omega

theorem last_grown {current next : Sel} :
    (Sel.mk current.first (max current.last next.last)).last = max current.last next.last := by
  simp only [Sel.first, Sel.last]; omega

/-- After growing `current` over `next`, the rest is still sorted behind it. -/
theorem sorted_grown {current next : Sel} {rest : List Sel} (sorted : Sorted (current :: next :: rest)) :
    Sorted ({ anchor := current.first, head := max current.last next.last } :: rest) := by
  simp only [Sorted, List.pairwise_cons, first_grown] at sorted ⊢
  exact ⟨fun s h => sorted.1 s (by simp [h]), sorted.2.2⟩

/-- Nothing in the result starts before the first selection does. -/
theorem first_le_of_mem_mergeFrom {current : Sel} {rest : List Sel} (sorted : Sorted (current :: rest)) :
    ∀ s ∈ mergeFrom current rest, current.first ≤ s.first := by
  induction rest generalizing current with
  | nil => simp [mergeFrom]
  | cons next rest ih =>
    intro s member
    simp only [mergeFrom] at member
    split at member
    case isTrue => simpa only [first_grown] using ih (sorted_grown sorted) s member
    case isFalse =>
      have ⟨ahead, sorted⟩ := List.pairwise_cons.mp sorted
      rcases List.mem_cons.mp member with rfl | member
      · exact Nat.le_refl _
      · exact Nat.le_trans (ahead next (by simp)) (ih sorted s member)

theorem mergeFrom_disjoint {current : Sel} {rest : List Sel} (sorted : Sorted (current :: rest)) :
    (mergeFrom current rest).Pairwise Before := by
  induction rest generalizing current with
  | nil => simp [mergeFrom]
  | cons next rest ih =>
    simp only [mergeFrom]
    split
    case isTrue => exact ih (sorted_grown sorted)
    case isFalse apart =>
      have sorted := (List.pairwise_cons.mp sorted).2
      refine List.pairwise_cons.mpr ⟨fun s member => ?_, ih sorted⟩
      exact Nat.lt_of_lt_of_le (Nat.lt_of_not_le apart) (first_le_of_mem_mergeFrom sorted s member)

theorem mergeFrom_covers {current : Sel} {rest : List Sel} (sorted : Sorted (current :: rest)) (p : Nat) :
    Covered (mergeFrom current rest) p ↔ Covered (current :: rest) p := by
  induction rest generalizing current with
  | nil => simp [mergeFrom]
  | cons next rest ih =>
    simp only [mergeFrom]
    split
    case isTrue touching =>
      have order : current.first ≤ next.first := (List.pairwise_cons.mp sorted).1 next (by simp)
      have grown : current.first ≤ p ∧ p ≤ max current.last next.last ↔
          (current.first ≤ p ∧ p ≤ current.last) ∨ (next.first ≤ p ∧ p ≤ next.last) := by omega
      simp only [ih (sorted_grown sorted), covered_cons, first_grown, last_grown, grown, or_assoc]
    case isFalse =>
      simp only [covered_cons, ih (List.pairwise_cons.mp sorted).2]

/-- Tidied selections are sorted, and no two of them overlap or touch. -/
theorem normalize_disjoint (ss : List Sel) : (normalize ss).Pairwise Before := by
  have sorted := sort_sorted ss
  rw [normalize]
  split
  case h_1 => simp
  case h_2 s rest sort => exact mergeFrom_disjoint (sort ▸ sorted)

/-- Tidied selections cover exactly the places that were covered before. -/
theorem normalize_covers (ss : List Sel) (p : Nat) : Covered (normalize ss) p ↔ Covered ss p := by
  have sorted := sort_sorted ss
  have same : Covered (ss.mergeSort (fun a b => a.first ≤ b.first)) p ↔ Covered ss p := by
    simp [Covered, List.mem_mergeSort]
  rw [normalize, ← same]
  split
  case h_1 sort => rw [sort]
  case h_2 s rest sort => rw [sort]; exact mergeFrom_covers (sort ▸ sorted) p

end Superedit
