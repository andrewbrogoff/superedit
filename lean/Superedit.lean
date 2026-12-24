import Lean
import Superedit.Undo
import Superedit.Selections
import Superedit.Staging

/-!
# The proofs, and the check that they are complete

superedit's most dangerous algorithms are written here a second time, in Lean, with proofs that they are right. This is a
check for developers. The editor does not contain it or need it.

| File | What it proves |
| --- | --- |
| `Superedit/Undo.lean` | Undo gives back the exact text, and so does the recovery journal |
| `Superedit/Selections.lean` | Tidied selections stay apart and cover the same places |
| `Superedit/Staging.lean` | Staging some hunks changes exactly those |
| `Superedit/Slice.lean` | Small facts about cutting lists, which the others share |

How to read them without knowing Lean: a `def` is a small program. A `theorem` is a promise about those programs, for *every*
possible input. The part before `:=` is the promise, and worth reading. The part after it is the proof, which Lean checks.
A promise is only as good as the programs it talks about, so `Oracle.lean` runs those same programs, and the Rust test in
`tests/oracle.rs` compares their answers with those of the real code.

A proof can be left unfinished with `sorry`, or assume something with `axiom`. The code below goes through everything in the
files above and stops the build if anything rests on more than Lean's own three axioms.
-/

open Lean in
run_cmd
  let environment ← getEnv
  let trusted := [``propext, ``Classical.choice, ``Quot.sound]
  for file in environment.header.moduleNames, contents in environment.header.moduleData do
    if (`Superedit).isPrefixOf file then
      for name in contents.constNames do
        for used in ← collectAxioms name do
          unless trusted.contains used do
            throwError "{name} rests on {used}"
