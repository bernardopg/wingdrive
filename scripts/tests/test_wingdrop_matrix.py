import tempfile
import unittest
from pathlib import Path

from scripts.tests.wingdrop_matrix import prepare, verify


class WingdropMatrixTests(unittest.TestCase):
    def test_only_matching_receipts_count(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "run"
            prepare(root)
            with self.assertRaises(FileExistsError):
                prepare(root)
            checks = list(verify(root))
            self.assertEqual(len(checks), 12)
            self.assertEqual(len({row[3] for row in checks}), 12)
            self.assertEqual({row[2] for row in checks}, {"missing"})
            for source in (root / "send").glob("*/*.bin"):
                receiver = source.stem.split("-to-")[-1]
                receipt = root / "received" / receiver / source.name
                receipt.write_bytes(source.read_bytes())
            self.assertTrue(all(row[2] == "verified" for row in verify(root)))
            with receipt.open("r+b") as f:
                first = f.read(1)[0]
                f.seek(0)
                f.write(bytes([first ^ 1]))
            self.assertEqual(sum(row[2] == "wrong digest" for row in verify(root)), 1)
            receipt.write_bytes(b"partial")
            self.assertEqual(sum(row[2] == "wrong size" for row in verify(root)), 1)
