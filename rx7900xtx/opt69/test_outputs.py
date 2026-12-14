import json
import tempfile
import unittest
from pathlib import Path

from compare_outputs import compare


class Readback(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.a, self.b = Path(tmp.name)/"A", Path(tmp.name)/"B"
        for side in (self.a, self.b):
            side.mkdir()
            self.manifest = dict(shader="8bbcbda6008eaa37", inputs_sha256="1"*64, bindings_sha256="2"*64,
                                 completed=True, dxil_blake3=side.name.lower()*64,
                                 outputs={"u0.bin":dict(format="R8", packed=True, rows=2, row_bytes=2, slices=1)})
            (side/"replay.json").write_text(json.dumps(self.manifest))
            (side/"u0.bin").write_bytes(b"data")

    def test_exact_and_mismatch(self):
        result = compare(self.a, self.b)
        self.assertFalse(result["identical_code"])
        self.assertIn("u0.bin", result["outputs"])
        (self.b/"u0.bin").write_bytes(b"datB")
        with self.assertRaisesRegex(ValueError,"byte 3"):
            compare(self.a, self.b)
        (self.b/"u0.bin").write_bytes(b"dat")
        with self.assertRaisesRegex(ValueError,"length"):
            compare(self.a, self.b)

    def test_unrelated_inputs_or_unfinished_readback(self):
        for k, value in (("inputs_sha256","3"*64), ("completed",False), ("outputs",{}), ("bindings_sha256","4"*64)):
            (self.b/"replay.json").write_text(json.dumps(dict(self.manifest, **{k:value})))
            with self.assertRaises(ValueError):
                compare(self.a, self.b)
