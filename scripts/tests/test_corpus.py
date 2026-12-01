"""The standard test corpus builds, describes itself and detects damage."""

import importlib.util
import json
import pathlib
import shutil
import sys
import tempfile
import unittest
import zipfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("corpus", ROOT / "scripts/test-corpus/corpus.py")
corpus = importlib.util.module_from_spec(SPEC)
sys.modules["corpus"] = corpus
SPEC.loader.exec_module(corpus)

# Sections that need no external tool, so the test runs on any machine.
PORTABLE = (corpus.text_and_code, corpus.documents, corpus.archives, corpus.edge_cases)


def build_portable(root: pathlib.Path, profile: str = "small") -> dict:
    work = corpus.Corpus(root, profile, offline=True)
    for section in PORTABLE:
        section(work)
    return corpus.finish(work)


class CorpusTest(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp())
        self.addCleanup(self.cleanup)
        self.root = self.tmp / "corpus"
        self.manifest = build_portable(self.root)

    def cleanup(self):
        # The corpus holds a read-only file; restore write access before removing the tree.
        for path in self.tmp.rglob("*"):
            if not path.is_symlink():
                path.chmod(0o755 if path.is_dir() else 0o644)
        shutil.rmtree(self.tmp)

    def entry(self, path: str) -> dict:
        return next(item for item in self.manifest["files"] if item["path"] == path)

    def test_manifest_matches_the_files_on_disk(self):
        on_disk = {
            path.relative_to(self.root).as_posix()
            for path in self.root.rglob("*")
            if path.is_file() or path.is_symlink()
        }
        on_disk.discard(corpus.MANIFEST)
        self.assertEqual(on_disk, {item["path"] for item in self.manifest["files"]})
        self.assertEqual(corpus.verify(self.root), [])

    def test_two_builds_give_the_same_content(self):
        again = build_portable(self.tmp / "again")
        first = {item["path"]: item.get("sha256") for item in self.manifest["files"]}
        second = {item["path"]: item.get("sha256") for item in again["files"]}
        self.assertEqual(first, second)

    def test_verify_reports_missing_changed_and_resized_files(self):
        (self.root / "documents/text/plain.txt").unlink()
        (self.root / "documents/text/notes.md").write_text("# Other\n")
        same_size = self.root / "edge-cases/sizes/one-byte.bin"
        same_size.write_bytes(b"y")
        problems = corpus.verify(self.root)
        self.assertIn("missing: documents/text/plain.txt", problems)
        self.assertTrue(any(line.endswith("documents/text/notes.md") and line.startswith("size") for line in problems))
        self.assertIn("content differs: edge-cases/sizes/one-byte.bin", problems)
        self.assertEqual(len(problems), 3)

    def test_duplicates_share_a_hash_and_the_near_copy_does_not(self):
        group = [item for item in self.manifest["files"] if item.get("duplicate_group") == "lorem"]
        self.assertEqual(len(group), 3)
        self.assertEqual(len({item["sha256"] for item in group}), 1)
        almost = self.entry("edge-cases/duplicates/almost.bin")
        self.assertEqual(almost["bytes"], group[0]["bytes"])
        self.assertNotEqual(almost["sha256"], group[0]["sha256"])

    def test_documents_are_well_formed(self):
        pdf = (self.root / "documents/pdf/fifty-pages.pdf").read_bytes()
        self.assertTrue(pdf.startswith(b"%PDF-1.4"))
        self.assertEqual(pdf.count(b"/Type /Page "), 50)
        offset = int(pdf.rsplit(b"startxref\n", 1)[1].split(b"\n")[0])
        self.assertTrue(pdf[offset:].startswith(b"xref"))
        with zipfile.ZipFile(self.root / "documents/ebooks/book.epub") as book:
            first = book.infolist()[0]
            self.assertEqual((first.filename, first.compress_type), ("mimetype", zipfile.ZIP_STORED))
            self.assertEqual(book.read("mimetype"), b"application/epub+zip")
        for name in ("letter.docx", "sheet.xlsx", "letter.odt"):
            with zipfile.ZipFile(self.root / "documents/office" / name) as package:
                self.assertIsNone(package.testzip(), name)

    def test_edge_cases_are_present(self):
        self.assertTrue((self.root / "edge-cases/empty/empty-parent/empty-child").is_dir())
        self.assertIn("edge-cases/empty/empty-folder", self.manifest["empty_dirs"])
        self.assertEqual(self.entry("edge-cases/sizes/zero-bytes.bin")["bytes"], 0)
        self.assertEqual(self.entry("edge-cases/sizes/16-mib.bin")["bytes"], 16 * 1024**2)
        self.assertTrue(self.entry("edge-cases/permissions/read-only.txt")["read_only"])
        self.assertTrue((self.root / "edge-cases/links/broken-link").is_symlink())
        deep = next(item["path"] for item in self.manifest["files"] if item["path"].endswith("bottom.txt"))
        self.assertEqual(deep.count("/level-"), 30)
        many = [item for item in self.manifest["files"] if "/many-files/" in item["path"]]
        self.assertEqual(len(many), 300)

    def test_modification_times_are_fixed_and_spread(self):
        stamps = {item["modified"] for item in self.manifest["files"] if "modified" in item}
        self.assertGreater(len(stamps), 100)
        self.assertEqual(min(stamps), corpus.EPOCH)
        plain = self.root / "documents/text/plain.txt"
        self.assertEqual(int(plain.stat().st_mtime), self.entry("documents/text/plain.txt")["modified"])

    def test_a_missing_tool_skips_the_file_and_says_why(self):
        work = corpus.Corpus(self.tmp / "skips", "small", offline=True)
        made = work.run("x/out.bin", ["no-such-tool-wingdrive"], "unknown", "never written")
        self.assertFalse(made)
        self.assertEqual(work.skipped, [{"path": "x/out.bin", "reason": "no-such-tool-wingdrive is not installed"}])
        self.assertEqual(work.entries, [])

    def test_offline_build_skips_every_download(self):
        work = corpus.Corpus(self.tmp / "offline", "standard", offline=True)
        corpus.downloads(work)
        expected = [source["path"] for source in corpus.load_sources() if source["profile"] == "standard"]
        self.assertEqual([item["path"] for item in work.skipped], expected)

    def test_sources_are_pinned_and_licensed(self):
        sources = corpus.load_sources()
        self.assertEqual(len({source["path"] for source in sources}), len(sources))
        for source in sources:
            with self.subTest(source["path"]):
                self.assertRegex(source["sha256"], r"^[0-9a-f]{64}$")
                self.assertTrue(source["license"])
                self.assertIn(source["profile"], corpus.PROFILES)
                self.assertTrue(source["url"].startswith("https://"))

    def library(self, skip=frozenset(), resize=None, split=None, include=None):
        """A library database that indexed the corpus as the location `corpus`."""
        import sqlite3

        database = self.tmp / "library.db"
        database.unlink(missing_ok=True)
        db = sqlite3.connect(database)
        db.executescript(
            "create table entries (id integer primary key, parent_id integer, name text, extension text,"
            " kind integer, size integer, content_id integer);"
            "create table entry_closure (ancestor_id integer, descendant_id integer);"
            "create table locations (id integer primary key, name text, entry_id integer);"
            "create table content_identities (id integer primary key, kind_id integer);"
            "create table content_kinds (id integer primary key, name text);"
            "insert into content_kinds values (7, 'text');"
        )
        ids = {"": 1}
        db.execute("insert into entries values (1, null, 'corpus', null, 1, 0, null)")
        db.execute("insert into locations values (1, 'corpus', 1)")
        contents: dict[str, int] = {}

        def add(path: str, directory: bool, size: int, sha: str | None) -> None:
            parent, _, leaf = path.rpartition("/")
            if parent not in ids:
                add(parent, True, 0, None)
            if path in ids:
                return
            name, dot, extension = leaf.rpartition(".")
            if directory or not dot or not name:
                name, extension = leaf, None
            content = None
            if sha:
                content = contents.setdefault(sha if path != split else path, len(contents) + 1)
                db.execute("insert or ignore into content_identities values (?, 7)", (content,))
            cursor = db.execute(
                "insert into entries (parent_id, name, extension, kind, size, content_id) values (?, ?, ?, ?, ?, ?)",
                (ids[parent], name, extension.lower() if extension else None, int(directory), size, content),
            )
            ids[path] = cursor.lastrowid

        for item in self.manifest["files"]:
            if item.get("link") or item["path"] in skip:
                continue
            if item.get("indexed") is False and item["path"] not in (include or ()):
                continue
            add(item["path"], False, (resize or {}).get(item["path"], item["bytes"]), item["sha256"])
        for folder in self.manifest["empty_dirs"]:
            add(folder, True, 0, None)
        db.executemany("insert into entry_closure values (1, ?)", [(value,) for value in ids.values()])
        db.commit()
        db.close()
        return database

    def test_compare_index_accepts_a_complete_index(self):
        problems, summary = corpus.compare_index(self.root, self.library(), "corpus")
        self.assertEqual(problems, [])
        self.assertEqual(summary["indexed"], summary["expected"])
        self.assertEqual(summary["kinds"], {"text": summary["indexed"]})

    def test_compare_index_reports_what_differs(self):
        database = self.library(
            skip={"documents/text/plain.txt"},
            resize={"documents/text/notes.md": 1},
            split="edge-cases/duplicates/copy.bin",
        )
        problems, _ = corpus.compare_index(self.root, database, "corpus")
        self.assertEqual(
            sorted(problems),
            [
                "duplicates not identified as one content: group lorem",
                "not indexed: documents/text/plain.txt",
                f"size 1 != {self.entry('documents/text/notes.md')['bytes']}: documents/text/notes.md",
            ],
        )

    def test_compare_index_knows_what_the_indexer_leaves_out(self):
        problems, _ = corpus.compare_index(self.root, self.library(), "corpus")
        self.assertEqual(problems, [])
        self.assertFalse(self.entry("code/.gitignore")["indexed"])
        problems, _ = corpus.compare_index(self.root, self.library(include={"code/.gitignore"}), "corpus")
        self.assertEqual(problems, ["indexed, but the default rules leave it out: code/.gitignore"])

    def test_compare_index_needs_the_location(self):
        with self.assertRaises(SystemExit):
            corpus.compare_index(self.root, self.library(), "other")

    def test_index_key_lowers_only_the_extension(self):
        self.assertEqual(corpus.index_key("a/MiXeD-CaSe.TXT"), "a/MiXeD-CaSe.txt")
        self.assertEqual(corpus.index_key("a/no-extension"), "a/no-extension")
        self.assertEqual(corpus.index_key("a.b/README"), "a.b/README")
        self.assertEqual(corpus.index_key("code/.gitignore"), "code/.gitignore")

    def test_a_rebuild_replaces_the_read_only_file(self):
        again = build_portable(self.root)
        self.assertEqual(corpus.verify(self.root), [])
        self.assertTrue(next(item for item in again["files"] if item["path"].endswith("read-only.txt"))["read_only"])

    def test_profiles_grow(self):
        self.assertTrue(corpus.Corpus(self.root, "large", True).has("standard"))
        self.assertFalse(corpus.Corpus(self.root, "small", True).has("standard"))
        self.assertEqual(json.loads((self.root / corpus.MANIFEST).read_text())["profile"], "small")


if __name__ == "__main__":
    unittest.main()
