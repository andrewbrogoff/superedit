/-!
# Cutting lists

Texts are lists of bytes and files are lists of lines, so every proof here cuts lists and puts them together again.
This file holds the one way of cutting that the other files share, and the few facts they need about it.

For example, the slice of `a b c d` from 1 to 3 is `b c`. With `a` before it and `d` after it, the list is whole again.
-/

namespace Superedit

/-- The part of a list from `start` up to, but not including, `stop`. -/
def slice (list : List Nat) (start stop : Nat) : List Nat :=
  (list.take stop).drop start

theorem length_slice {list : List Nat} {start stop : Nat} (inside : stop ≤ list.length) :
    (slice list start stop).length = stop - start := by
  simp [slice, Nat.min_eq_left inside]

/-- What comes before a slice, and then the slice. -/
theorem take_append_slice (list : List Nat) {start stop : Nat} (sorted : start ≤ stop) :
    list.take start ++ slice list start stop = list.take stop := by
  have cut := List.take_append_drop start (list.take stop)
  rwa [List.take_take, Nat.min_eq_left sorted] at cut

/-- A slice, and then what comes after it. -/
theorem slice_append_drop (list : List Nat) {start stop : Nat} (sorted : start ≤ stop) :
    slice list start stop ++ list.drop stop = list.drop start := by
  rw [slice, List.drop_take]
  have cut := List.take_append_drop (stop - start) (list.drop start)
  rwa [List.drop_drop, Nat.add_sub_cancel' sorted] at cut

/-- If a slice is two lists one after the other, each of them is a slice. -/
theorem slice_of_append {list above below : List Nat} {start : Nat}
    (both : slice list start (start + above.length + below.length) = above ++ below) :
    slice list start (start + above.length) = above ∧
      slice list (start + above.length) (start + above.length + below.length) = below := by
  simp only [slice, List.drop_take, Nat.add_assoc, Nat.add_sub_cancel_left] at both
  constructor
  · have first := congrArg (List.take above.length) both
    simpa [slice, List.drop_take, List.take_take] using first
  · have second := congrArg (List.drop above.length) both
    simpa [slice, List.drop_take, List.drop_drop] using second

/-- Replacing `middle` by its place in the list leaves what is before and after it as it was. -/
theorem replace_middle (before middle after new : List Nat) :
    (before ++ middle ++ after).take before.length ++ new
      ++ (before ++ middle ++ after).drop (before.length + middle.length) = before ++ new ++ after := by
  rw [← List.length_append, List.drop_left, List.append_assoc before, List.take_left]

end Superedit
