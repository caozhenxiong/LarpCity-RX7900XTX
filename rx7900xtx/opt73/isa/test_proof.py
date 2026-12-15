"""No private artifacts or GPU required."""
import unittest
from proof import verify


def kernel(index="%4", right=5, left=2, opcode=40):
    return f"""define void @main() {{
  %1 = call i32 @input()
  %2 = lshr i32 %1, {right}
  %3 = shl i32 %2, {left}
  %4 = call i32 @dx.op.binary.i32(i32 {opcode}, i32 %3, i32 2147483584)
  call void @write(i32 {index})
  ret void
}}
"""


def branched():
    return """define void @main() {
  %1 = call i32 @input()
  br i1 true, label %2, label %4
; <label>:2   ; preds = %0
  %3 = add i32 %1, 2384
  call void @write(i32 %3)
  br label %4
; <label>:4   ; preds = %0, %2
  %5 = add i32 %1, 2384
  call void @write(i32 %5)
  ret void
}
"""


class Dataflow(unittest.TestCase):
    def test_range(self):
        verify(kernel(), kernel("%3"))
        for change in ({"right": 2}, {"left": 5}, {"opcode": 39}):
            with self.assertRaises(ValueError):
                verify(kernel(**change), kernel("%3", **change))

    def test_small_bound(self):
        def bounded(value, index):
            return kernel(index).replace("lshr i32 %1, 5",
                f"call i32 @dx.op.binary.i32(i32 40, i32 %1, i32 {value})")
        verify(bounded(2097151, "%4"), bounded(2097151, "%3"))
        with self.assertRaises(ValueError):
            verify(bounded(1073741823, "%4"), bounded(1073741823, "%3"))

    def test_share_integer_expression_only(self):
        original = branched()
        shared = original.replace("  %3 = add i32 %1, 2384\n", "").replace(
            "  %5 = add i32 %1, 2384\n", "").replace("  br i1 true", "  %7 = add i32 %1, 2384\n  br i1 true")
        shared = shared.replace("%3", "%7").replace("%5", "%7")
        verify(original, shared)
        for change in (shared.replace("2384", "2376"), shared.replace("true", "false"),
                       shared.replace("  call void @write(i32 %7)\n", "", 1),
                       shared.replace("add i32", "add nuw i32")):
            with self.assertRaises(ValueError):
                verify(original, change)

    def test_metadata_or_instrumentation(self):
        for changed in (kernel() + "!guard = !{i32 0}\n",
                        kernel().replace("ret void", "call void @barrier()\n  ret void")):
            with self.assertRaises(ValueError):
                verify(kernel(), changed)


if __name__ == "__main__":
    unittest.main()
