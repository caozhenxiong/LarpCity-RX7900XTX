"""Regression tests for Opt38's conservative offline gate. No game data needed."""
import unittest
from verify import CAP, canonical, max_address

SOURCE = """define void @main() {
  %1 = lshr i32 %0, 5
  %2 = shl i32 %1, 2
  %3 = call i32 @dx.op.binary.i32(i32 40, i32 %2, i32 2147483584)
  %4 = call %dx.types.ResRet.i32 @dx.op.rawBufferLoad.i32(i32 139, %dx.types.Handle %0, i32 %3, i32 undef, i8 1, i32 4)
  br label %5
; <label>:5
  ret void
}"""
EXPECTED = """define void @main() {
  %1 = lshr i32 %0, 5
  %2 = shl i32 %1, 2
  %3 = call %dx.types.ResRet.i32 @dx.op.rawBufferLoad.i32(i32 139, %dx.types.Handle %0, i32 %2, i32 undef, i8 1, i32 4)
  br label %4
; <label>:4
  ret void
}"""

class GuardTest(unittest.TestCase):
    def test_guard_removed_and_branches_renumbered(self):
        text, count, maximum = canonical(SOURCE, True)
        self.assertEqual((count,maximum),(1,536870908))
        self.assertEqual(text,canonical(EXPECTED, False)[0])

    def test_memory_alignment_or_flow_change_rejected(self):
        baseline = canonical(SOURCE, True)[0]
        for before, after in [
            ("i8 1", "i8 3"),
            ("i32 4)", "i32 8)"),
            ("br label %4", "br label %0"),
            ("i32 %2, i32 undef", "i32 %1, i32 undef"),
        ]:
            self.assertNotEqual(baseline, canonical(EXPECTED.replace(before,after),False)[0])

    def test_unsafe_and_unknown_upper_bounds(self):
        for term in ("lshr i32 %0, 1","lshr i32 %0, 32",
                     "and i32 %0, -32","and i32 %0, 536870897",
                     "add i32 %0, 1","lshr i32 %0, %0"):
            self.assertEqual(canonical(SOURCE.replace("lshr i32 %0, 5",term), True)[1],0)
        self.assertEqual(max_address({1:"and i32 %0, 536870896",2:"shl i32 %1, 2"},2),CAP)

    def test_unrelated_clamp_untouched(self):
        for t in [SOURCE.replace("2147483584","999999"),
                  SOURCE.replace("rawBufferLoad","otherOp"),
                  SOURCE.replace("i32 undef", "i32 0")]:
            self.assertEqual(canonical(t,True),canonical(t,False))

if __name__ == "__main__":
    unittest.main()
