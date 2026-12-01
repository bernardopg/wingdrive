#!/usr/bin/env python3
"""Build the WingDrive standard test corpus: one folder of real files to test against.

Every platform (desktop, server, Android, iPhone) and every end-to-end check uses the same
tree, so a result on one device can be compared with a result on another.

Usage:
  corpus.py build <dir> [--profile small|standard|large] [--offline]
  corpus.py verify <dir>
  corpus.py list [--profile small|standard|large]
  corpus.py push-android [--serial <id>] [--dest /sdcard/WingDriveCorpus] <dir>
  corpus.py compare-index <dir> <library.db> [--location <name>]
  corpus.py checksums

Profiles:
  small     Generated files only, no network. For CI and quick local runs.
  standard  small plus the pinned downloads in sources.json (photos with EXIF, PDFs, films).
  large     standard plus a long film, a sparse 2 GiB file and 5,000 small files.

`build` writes MANIFEST.json at the root of the corpus: path, size, SHA-256, expected kind,
origin and what each file is there to test. `verify` checks a corpus, on any machine it was
copied to, against that manifest. `compare-index` checks what a WingDrive library indexed for
the corpus location (names, sizes, duplicates) against the manifest; run it on the database of
each device to see that all of them hold the same index. `checksums` downloads every source and prints the SHA-256
to pin in sources.json.

Generated media needs ImageMagick (`magick`) and FFmpeg (`ffmpeg`). A missing optional tool
(`heif-enc`, `avifenc`, `cjxl`, `7z`) skips its files, and the manifest lists what was skipped.
"""

from __future__ import annotations

import argparse
import bz2
import gzip
import hashlib
import io
import json
import lzma
import os
import pathlib
import shutil
import sqlite3
import subprocess
import sys
import tarfile
import urllib.request
import zipfile

HERE = pathlib.Path(__file__).resolve().parent
SOURCES = HERE / "sources.json"
PROFILES = ("small", "standard", "large")
MANIFEST = "MANIFEST.json"
USER_AGENT = "wingdrive-test-corpus/1.0 (https://wingdrive.org)"
# Fixed modification times, one day apart, so sorting by date and Recents are comparable.
EPOCH = 1_767_225_600  # 2026-01-01T00:00:00Z
DAY = 86_400

LOREM = (
    "WingDrive shows the files of all your devices in one place. "
    "Ação, coração, pingüim, façade, naïve, Zoë, straße, 東京, Ελληνικά, emoji 🪽. "
)


class Corpus:
    """Collects files as they are written and remembers what each one is for."""

    def __init__(self, root: pathlib.Path, profile: str, offline: bool):
        self.root = root
        self.profile = profile
        self.offline = offline
        self.entries: list[dict] = []
        self.skipped: list[dict] = []
        self.empty_dirs: list[str] = []

    def has(self, profile: str) -> bool:
        return PROFILES.index(self.profile) >= PROFILES.index(profile)

    def path(self, rel: str) -> pathlib.Path:
        target = self.root / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        # A rebuild over an existing corpus replaces its files, the read-only one included.
        if target.is_file() and not target.is_symlink() and not os.access(target, os.W_OK):
            target.chmod(0o644)
        return target

    def record(self, rel: str, kind: str, tests: str, origin: str = "generated", **extra) -> None:
        self.entries.append({"path": rel, "kind": kind, "tests": tests, "origin": origin, **extra})

    def write(self, rel: str, data: bytes | str, kind: str, tests: str, **extra) -> None:
        target = self.path(rel)
        target.write_bytes(data.encode() if isinstance(data, str) else data)
        self.record(rel, kind, tests, **extra)

    def skip(self, rel: str, reason: str) -> None:
        self.skipped.append({"path": rel, "reason": reason})

    def run(self, rel: str, command: list[str], kind: str, tests: str, **extra) -> bool:
        """Runs a tool that writes `rel`. A missing tool or a failure skips the file."""
        tool = command[0]
        if shutil.which(tool) is None:
            self.skip(rel, f"{tool} is not installed")
            return False
        target = self.path(rel)
        done = subprocess.run(command, capture_output=True, text=True, check=False)
        if done.returncode != 0 or not target.is_file():
            target.unlink(missing_ok=True)
            self.skip(rel, f"{tool} failed: {done.stderr.strip().splitlines()[-1:] or done.returncode}")
            return False
        self.record(rel, kind, tests, **extra)
        return True


def sha256(path: pathlib.Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def load_sources() -> list[dict]:
    return json.loads(SOURCES.read_text())["sources"]


# --- documents written by hand, so they need no office suite -------------------------------


def pdf_bytes(title: str, pages: int) -> bytes:
    """A valid text PDF with `pages` pages, small enough to read in a hex dump."""
    objects: list[bytes] = []
    kids = " ".join(f"{3 + index * 2} 0 R" for index in range(pages))
    objects.append(b"<< /Type /Catalog /Pages 2 0 R >>")
    objects.append(f"<< /Type /Pages /Kids [{kids}] /Count {pages} >>".encode())
    font_ref = 3 + pages * 2
    for index in range(pages):
        stream = f"BT /F1 18 Tf 72 720 Td ({title}, page {index + 1} of {pages}) Tj ET".encode()
        objects.append(
            f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {4 + index * 2} 0 R "
            f"/Resources << /Font << /F1 {font_ref} 0 R >> >> >>".encode()
        )
        objects.append(b"<< /Length %d >>\nstream\n%s\nendstream" % (len(stream), stream))
    objects.append(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    out = io.BytesIO()
    out.write(b"%PDF-1.4\n")
    offsets = []
    for number, body in enumerate(objects, start=1):
        offsets.append(out.tell())
        out.write(b"%d 0 obj\n%s\nendobj\n" % (number, body))
    xref = out.tell()
    out.write(b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1))
    for offset in offsets:
        out.write(b"%010d 00000 n \n" % offset)
    out.write(b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, xref))
    return out.getvalue()


def zip_bytes(members: dict[str, bytes | str], stored_first: str | None = None) -> bytes:
    """A deterministic zip. `stored_first` goes in first and uncompressed (EPUB and ODF need it)."""
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as archive:
        names = list(members)
        if stored_first:
            names.remove(stored_first)
            names.insert(0, stored_first)
        for name in names:
            info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_STORED if name == stored_first else zipfile.ZIP_DEFLATED
            data = members[name]
            archive.writestr(info, data.encode() if isinstance(data, str) else data)
    return out.getvalue()


CONTENT_TYPES = """<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/{part}" ContentType="{type}"/>
</Types>"""
RELS = """<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="{part}"/>
</Relationships>"""


def docx_bytes(text: str) -> bytes:
    body = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>'
        f"<w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"
    )
    kind = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"
    return zip_bytes(
        {
            "[Content_Types].xml": CONTENT_TYPES.format(part="word/document.xml", type=kind),
            "_rels/.rels": RELS.format(part="word/document.xml"),
            "word/document.xml": body,
        }
    )


def xlsx_bytes(rows: list[list[str]]) -> bytes:
    cells = "".join(
        "<row>" + "".join(f'<c t="inlineStr"><is><t>{value}</t></is></c>' for value in row) + "</row>"
        for row in rows
    )
    sheet = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
        f"<sheetData>{cells}</sheetData></worksheet>"
    )
    workbook = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">'
        '<sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>'
    )
    workbook_rels = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" '
        'Target="worksheets/sheet1.xml"/></Relationships>'
    )
    types = CONTENT_TYPES.format(
        part="xl/workbook.xml",
        type="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
    ).replace(
        "</Types>",
        '<Override PartName="/xl/worksheets/sheet1.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>',
    )
    return zip_bytes(
        {
            "[Content_Types].xml": types,
            "_rels/.rels": RELS.format(part="xl/workbook.xml"),
            "xl/workbook.xml": workbook,
            "xl/_rels/workbook.xml.rels": workbook_rels,
            "xl/worksheets/sheet1.xml": sheet,
        }
    )


def odt_bytes(text: str) -> bytes:
    content = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" '
        'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2">'
        f"<office:body><office:text><text:p>{text}</text:p></office:text></office:body>"
        "</office:document-content>"
    )
    manifest = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2">'
        '<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>'
        '<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>'
        "</manifest:manifest>"
    )
    return zip_bytes(
        {
            "mimetype": "application/vnd.oasis.opendocument.text",
            "content.xml": content,
            "META-INF/manifest.xml": manifest,
        },
        stored_first="mimetype",
    )


def epub_bytes(title: str, chapters: int) -> bytes:
    items = "".join(
        f'<item id="c{n}" href="c{n}.xhtml" media-type="application/xhtml+xml"/>' for n in range(1, chapters + 1)
    )
    spine = "".join(f'<itemref idref="c{n}"/>' for n in range(1, chapters + 1))
    opf = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">'
        '<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
        f'<dc:identifier id="id">wingdrive-corpus</dc:identifier><dc:title>{title}</dc:title>'
        "<dc:language>en</dc:language></metadata>"
        f'<manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>{items}</manifest>'
        f"<spine>{spine}</spine></package>"
    )
    members: dict[str, bytes | str] = {
        "mimetype": "application/epub+zip",
        "META-INF/container.xml": (
            '<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">'
            '<rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>'
        ),
        "book.opf": opf,
        "nav.xhtml": (
            '<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body>'
            '<nav epub:type="toc"><ol><li><a href="c1.xhtml">Start</a></li></ol></nav></body></html>'
        ),
    }
    for n in range(1, chapters + 1):
        members[f"c{n}.xhtml"] = (
            f'<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>Chapter {n}</h1><p>{LOREM * 20}</p></body></html>'
        )
    return zip_bytes(members, stored_first="mimetype")


# --- sections of the tree -----------------------------------------------------------------


def text_and_code(corpus: Corpus) -> None:
    text = "documents/text"
    corpus.write(f"{text}/plain.txt", LOREM * 4, "text", "plain text preview")
    corpus.write(f"{text}/notes.md", f"# Notes\n\n- one\n- two\n\n{LOREM}\n", "text", "Markdown preview")
    corpus.write(f"{text}/acentuação e espaços.txt", LOREM, "text", "accents and spaces in a name")
    corpus.write(f"{text}/utf16-le.txt", ("﻿" + LOREM).encode("utf-16-le"), "text", "UTF-16 text with a BOM")
    corpus.write(f"{text}/latin1.txt", "Ação e coração\n".encode("latin-1"), "text", "ISO-8859-1 text")
    corpus.write(f"{text}/crlf.txt", "line one\r\nline two\r\n", "text", "CRLF line endings")
    corpus.write(f"{text}/long-lines.log", ("x" * 4000 + "\n") * 200, "text", "800 KB log with long lines")
    rows = ["id,name,size"] + [f"{n},file-{n:04d},{n * 37}" for n in range(1, 2001)]
    corpus.write(f"{text}/table.csv", "\n".join(rows) + "\n", "text", "CSV with 2,000 rows")
    corpus.write(f"{text}/table.tsv", "id\tname\n1\tum\n2\tdois\n", "text", "TSV")
    data = {"name": "WingDrive", "items": [{"id": n, "tags": ["a", "b"]} for n in range(50)]}
    corpus.write(f"{text}/data.json", json.dumps(data, indent=2) + "\n", "text", "JSON")
    corpus.write(f"{text}/config.yaml", "name: wingdrive\nports:\n  - 6969\n  - 8080\n", "text", "YAML")
    corpus.write(f"{text}/config.toml", '[server]\nhost = "::"\nport = 8080\n', "text", "TOML")
    corpus.write(f"{text}/feed.xml", '<?xml version="1.0"?>\n<feed><entry id="1">um</entry></feed>\n', "text", "XML")
    corpus.write(
        f"{text}/page.html",
        "<!doctype html><html><head><title>Corpus</title></head><body><h1>Corpus</h1></body></html>\n",
        "text",
        "HTML",
    )
    corpus.write(f"{text}/subtitles.srt", "1\n00:00:00,000 --> 00:00:02,000\nOlá, WingDrive.\n", "text", "subtitles")
    corpus.write(f"{text}/contact.vcf", "BEGIN:VCARD\nVERSION:3.0\nFN:Wing Drive\nEND:VCARD\n", "text", "vCard")
    corpus.write(
        f"{text}/event.ics",
        "BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VEVENT\nSUMMARY:Sync\nDTSTART:20260101T100000Z\nEND:VEVENT\nEND:VCALENDAR\n",
        "text",
        "iCalendar",
    )
    code = {
        "main.rs": 'fn main() {\n\tprintln!("corpus");\n}\n',
        "app.ts": "export const answer: number = 42;\n",
        "view.tsx": "export const View = () => <div>corpus</div>;\n",
        "script.py": 'print("corpus")\n',
        "run.sh": "#!/usr/bin/env bash\necho corpus\n",
        "style.css": "body { color: #7c5cff; }\n",
        "query.sql": "select count(*) from entries;\n",
        "Main.kt": 'fun main() = println("corpus")\n',
        "App.swift": 'print("corpus")\n',
        "main.go": 'package main\n\nfunc main() { println("corpus") }\n',
        "Makefile": "all:\n\t@echo corpus\n",
        "Dockerfile": "FROM scratch\n",
        ".gitignore": "target/\nnode_modules/\n",
    }
    for name, body in code.items():
        # The default indexer rules leave Git's own files out of a library.
        indexed = name != ".gitignore"
        tests = "source code preview and icon" if indexed else "left out by the default indexer rules"
        corpus.write(f"code/{name}", body, "code", tests, indexed=indexed)


def documents(corpus: Corpus) -> None:
    corpus.write("documents/pdf/one-page.pdf", pdf_bytes("One page", 1), "document", "PDF thumbnail and preview")
    corpus.write("documents/pdf/fifty-pages.pdf", pdf_bytes("Fifty pages", 50), "document", "multi-page PDF")
    office = "documents/office"
    corpus.write(f"{office}/letter.docx", docx_bytes("WingDrive corpus"), "document", "Word document")
    corpus.write(f"{office}/sheet.xlsx", xlsx_bytes([["id", "name"], ["1", "um"], ["2", "dois"]]), "document", "Excel sheet")
    corpus.write(f"{office}/letter.odt", odt_bytes("WingDrive corpus"), "document", "OpenDocument text")
    corpus.write(f"{office}/letter.rtf", r"{\rtf1\ansi WingDrive corpus\par}", "document", "RTF")
    corpus.write("documents/ebooks/book.epub", epub_bytes("Corpus", 12), "document", "EPUB")


def images(corpus: Corpus) -> None:
    raster = "images/raster"
    sizes = {"tiny-16": "16x16", "small-320": "320x240", "hd-1920": "1920x1080", "large-6000": "6000x4000"}
    for label, size in sizes.items():
        corpus.run(
            f"{raster}/{label}.jpg",
            ["magick", "-seed", "7", "-size", size, "plasma:fractal", "-quality", "85", str(corpus.path(f"{raster}/{label}.jpg"))],
            "image",
            f"JPEG {size} thumbnail",
        )
    formats = {
        "png": "PNG",
        "webp": "WebP",
        "gif": "GIF",
        "bmp": "BMP",
        "tiff": "TIFF",
        "ico": "ICO",
        "jp2": "JPEG 2000",
        "tga": "TGA",
        "ppm": "PPM",
    }
    for extension, name in formats.items():
        size = "256x256" if extension == "ico" else "800x600"
        target = f"{raster}/format.{extension}"
        corpus.run(
            target,
            ["magick", "-seed", "11", "-size", size, "gradient:#7c5cff-#0f0a1f", "-swirl", "90", str(corpus.path(target))],
            "image",
            f"{name} decoding",
        )
    source = corpus.root / raster / "format.png"
    if source.is_file():
        modern = {
            "heic": (["heif-enc", "-q", "70", str(source), "-o"], "HEIC (needs the heif feature)"),
            "avif": (["avifenc", "-q", "60", str(source)], "AVIF"),
            "jxl": (["cjxl", str(source)], "JPEG XL"),
        }
        for extension, (command, tests) in modern.items():
            target = f"{raster}/format.{extension}"
            corpus.run(target, [*command, str(corpus.path(target))], "image", tests)
    extremes = {
        "panorama-12000x800.jpg": ("12000x800", "very wide image"),
        "tall-600x9000.png": ("600x9000", "very tall image"),
        "one-pixel.png": ("1x1", "1x1 image"),
    }
    for name, (size, tests) in extremes.items():
        target = f"images/extremes/{name}"
        corpus.run(target, ["magick", "-size", size, "gradient:#ff7a59-#7c5cff", str(corpus.path(target))], "image", tests)
    corpus.run(
        "images/transparency/alpha.png",
        ["magick", "-size", "512x512", "xc:none", "-fill", "#7c5cff80", "-draw", "circle 256,256 256,40", str(corpus.path("images/transparency/alpha.png"))],
        "image",
        "alpha channel",
    )
    corpus.run(
        "images/animated/spinner.gif",
        [
            "magick", "-size", "200x200", "-delay", "8", "-loop", "0",
            *[arg for n in range(12) for arg in ("(", "xc:#0f0a1f", "-fill", "#7c5cff", "-draw", f"rotate {n * 30} rectangle 90,20 110,90", ")")],
            str(corpus.path("images/animated/spinner.gif")),
        ],
        "image",
        "animated GIF",
    )
    corpus.write(
        "images/vector/logo.svg",
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><circle cx="50" cy="50" r="40" fill="#7c5cff"/></svg>\n',
        "image",
        "SVG",
    )
    corpus.write("images/broken/truncated.jpg", b"\xff\xd8\xff\xe0\x00\x10JFIF\x00", "image", "truncated JPEG must not crash the thumbnailer")
    corpus.write("images/broken/empty.png", b"", "image", "zero-byte image")


def media(corpus: Corpus) -> None:
    def tone(target: str, seconds: int, codec: list[str], tests: str) -> None:
        corpus.run(
            target,
            ["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", f"sine=frequency=440:duration={seconds}", "-metadata", "title=Corpus tone", "-metadata", "artist=WingDrive", *codec, str(corpus.path(target))],
            "audio",
            tests,
        )

    tone("audio/tone.mp3", 10, ["-c:a", "libmp3lame", "-b:a", "128k"], "MP3 with tags")
    tone("audio/tone.wav", 5, ["-c:a", "pcm_s16le"], "WAV")
    tone("audio/tone.flac", 10, ["-c:a", "flac"], "FLAC")
    tone("audio/tone.ogg", 10, ["-c:a", "libvorbis"], "Ogg Vorbis")
    tone("audio/tone.opus", 10, ["-c:a", "libopus"], "Opus")
    tone("audio/tone.m4a", 10, ["-c:a", "aac"], "AAC in MP4")
    tone("audio/long-10min.mp3", 600, ["-c:a", "libmp3lame", "-b:a", "64k"], "10 minute audio, duration and seeking")

    def clip(target: str, size: str, seconds: int, codec: list[str], tests: str, audio: bool = True) -> None:
        sound = ["-f", "lavfi", "-i", f"sine=frequency=330:duration={seconds}"] if audio else []
        corpus.run(
            target,
            ["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", f"testsrc2=size={size}:rate=30:duration={seconds}", *sound, *codec, "-shortest", str(corpus.path(target))],
            "video",
            tests,
        )

    h264 = ["-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-c:a", "aac"]
    clip("video/h264-720p.mp4", "1280x720", 8, h264, "H.264 + AAC in MP4, thumbnail and playback")
    clip("video/h264-1080p.mov", "1920x1080", 5, h264, "H.264 in QuickTime")
    clip("video/vertical-1080x1920.mp4", "1080x1920", 5, h264, "vertical phone video")
    clip("video/silent.mp4", "640x360", 5, ["-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p"], "video without an audio track", audio=False)
    clip("video/vp9.webm", "1280x720", 5, ["-c:v", "libvpx-vp9", "-b:v", "1M", "-c:a", "libopus"], "VP9 + Opus in WebM")
    clip("video/h265.mkv", "1280x720", 5, ["-c:v", "libx265", "-preset", "ultrafast", "-c:a", "aac"], "HEVC in Matroska")
    clip("video/mpeg4.avi", "640x480", 5, ["-c:v", "mpeg4", "-c:a", "libmp3lame"], "MPEG-4 in AVI")
    clip("video/long-5min.mp4", "854x480", 300, [*h264, "-crf", "36"], "5 minute video, duration and seeking")
    if corpus.has("large"):
        clip("video/uhd-2160p.mp4", "3840x2160", 20, h264, "4K video")


def archives(corpus: Corpus) -> None:
    members = {f"folder/file-{n}.txt": f"file {n}\n{LOREM}" for n in range(1, 21)}
    members["readme.md"] = "# Archive\n"
    corpus.write("archives/files.zip", zip_bytes(members), "archive", "ZIP listing and extraction")
    corpus.write("archives/nested.zip", zip_bytes({"inner.zip": zip_bytes(members), "note.txt": "outer\n"}), "archive", "ZIP inside a ZIP")
    corpus.write("archives/unicode-names.zip", zip_bytes({"ação/coração.txt": "ok\n", "東京/ファイル.txt": "ok\n"}), "archive", "non-ASCII names in an archive")
    plain = io.BytesIO()
    with tarfile.open(fileobj=plain, mode="w") as archive:
        for member, body in sorted(members.items()):
            info = tarfile.TarInfo(member)
            data = body.encode()
            info.size = len(data)
            info.mtime = EPOCH
            archive.addfile(info, io.BytesIO(data))
    tar = plain.getvalue()
    packed = io.BytesIO()
    # mtime=0 keeps the gzip header, and so the file, the same on every build.
    with gzip.GzipFile(fileobj=packed, mode="wb", mtime=0) as handle:
        handle.write(tar)
    variants = {
        "files.tar": tar,
        "files.tar.gz": packed.getvalue(),
        "files.tar.bz2": bz2.compress(tar),
        "files.tar.xz": lzma.compress(tar),
    }
    for name, data in variants.items():
        corpus.write(f"archives/{name}", data, "archive", f"{name.split('.', 1)[1]} listing and extraction")
    source = corpus.root / "archives" / "files.tar"
    os.utime(source, (EPOCH, EPOCH))
    corpus.run(
        "archives/files.7z",
        ["7z", "a", "-bso0", "-bsp0", "-mtc=off", "-mta=off", str(corpus.path("archives/files.7z")), str(source)],
        "archive",
        "7z",
    )
    corpus.write("archives/corrupt.zip", zip_bytes(members)[:200], "archive", "truncated archive must fail cleanly")


def edge_cases(corpus: Corpus) -> None:
    edge = "edge-cases"
    names = {
        "with spaces.txt": "spaces",
        "MiXeD-CaSe.TXT": "upper-case extension",
        "double.ext.tar.gz.txt": "several dots",
        "no-extension": "no extension",
        ".hidden-file": "hidden file",
        "emoji-🪽-📁.txt": "emoji",
        "ação-coração-ñ-ü.txt": "Latin accents",
        "東京-ファイル.txt": "CJK",
        "مرحبا.txt": "right-to-left script",
        "é-decomposed.txt": "NFD name (macOS style)",
        "é-composed.txt": "NFC name",
        "quote's & (parens) [brackets] #hash %percent.txt": "shell and URL characters",
        "a" * 200 + ".txt": "200 character name",
    }
    for name, tests in names.items():
        corpus.write(f"{edge}/names/{name}", f"{tests}\n", "text", f"file name: {tests}")
    corpus.write(f"{edge}/names/Pasta com espaços/dentro.txt", "ok\n", "text", "folder with spaces and accents")
    corpus.write(f"{edge}/names/.hidden-folder/inside.txt", "ok\n", "text", "file in a hidden folder")

    same = (LOREM * 500).encode()
    corpus.write(f"{edge}/duplicates/original.bin", same, "unknown", "content identity: first copy", duplicate_group="lorem")
    corpus.write(f"{edge}/duplicates/copy.bin", same, "unknown", "content identity: same bytes, other name", duplicate_group="lorem")
    corpus.write(f"{edge}/duplicates/other-folder/copy-again.dat", same, "unknown", "content identity: same bytes, other folder", duplicate_group="lorem")
    corpus.write(f"{edge}/duplicates/almost.bin", same[:-1] + b"!", "unknown", "same size, one byte differs")

    corpus.write(f"{edge}/sizes/zero-bytes.bin", b"", "unknown", "empty file")
    corpus.write(f"{edge}/sizes/one-byte.bin", b"x", "unknown", "1 byte")
    corpus.write(f"{edge}/sizes/4096-bytes.bin", b"\x00" * 4096, "unknown", "exactly one block")
    block = hashlib.sha256(b"wingdrive").digest() * 32768  # 1 MiB of repeating, non-zero bytes
    for megabytes in (1, 16, 100) if corpus.has("standard") else (1, 16):
        target = corpus.path(f"{edge}/sizes/{megabytes}-mib.bin")
        with target.open("wb") as handle:
            for _ in range(megabytes):
                handle.write(block)
        corpus.record(f"{edge}/sizes/{megabytes}-mib.bin", "unknown", f"{megabytes} MiB transfer and hashing")
    if corpus.has("large"):
        target = corpus.path(f"{edge}/sizes/sparse-2-gib.bin")
        with target.open("wb") as handle:
            handle.truncate(2 * 1024**3)
        corpus.record(f"{edge}/sizes/sparse-2-gib.bin", "unknown", "2 GiB sparse file, sizes above 32 bits")

    corpus.write(f"{edge}/mismatched/photo-named.txt.jpg", "this is text\n", "text", "text with an image extension")
    corpus.write(f"{edge}/mismatched/really-a-pdf.txt", pdf_bytes("Wrong extension", 1), "document", "PDF with a text extension")
    corpus.write(f"{edge}/mismatched/unknown.xyz", b"\x00\x01\x02corpus", "unknown", "unknown extension")

    deep = f"{edge}/deep/" + "/".join(f"level-{n:02d}" for n in range(1, 31))
    corpus.write(f"{deep}/bottom.txt", "30 levels down\n", "text", "30 nested folders")

    count = 5000 if corpus.has("large") else 300
    for n in range(count):
        corpus.write(f"{edge}/many-files/batch-{n // 100:02d}/item-{n:05d}.txt", f"{n}\n", "text", "many small files in one location")

    for folder in ("empty-folder", "empty-parent/empty-child"):
        (corpus.root / edge / "empty" / folder).mkdir(parents=True, exist_ok=True)
        corpus.empty_dirs.append(f"{edge}/empty/{folder}")

    if os.name != "nt":
        link = corpus.path(f"{edge}/links/link-to-plain.txt")
        link.unlink(missing_ok=True)
        link.symlink_to("../../documents/text/plain.txt")
        broken = corpus.path(f"{edge}/links/broken-link")
        broken.unlink(missing_ok=True)
        broken.symlink_to("does-not-exist")
        corpus.entries.append({"path": f"{edge}/links/link-to-plain.txt", "kind": "link", "tests": "symbolic link to a file", "origin": "generated", "link": True})
        corpus.entries.append({"path": f"{edge}/links/broken-link", "kind": "link", "tests": "broken symbolic link", "origin": "generated", "link": True})
        readonly = f"{edge}/permissions/read-only.txt"
        corpus.write(readonly, "read only\n", "text", "read-only file: rename and delete must report the error")
        (corpus.root / readonly).chmod(0o444)


def downloads(corpus: Corpus) -> None:
    for source in load_sources():
        if not corpus.has(source["profile"]):
            continue
        rel = source["path"]
        if corpus.offline:
            corpus.skip(rel, "offline build")
            continue
        target = corpus.path(rel)
        try:
            fetch(source["url"], target)
        except OSError as error:
            corpus.skip(rel, f"download failed: {error}")
            continue
        found = sha256(target)
        if source.get("sha256") and found != source["sha256"]:
            target.unlink()
            corpus.skip(rel, f"checksum mismatch: {found}")
            continue
        corpus.record(rel, source["kind"], source["tests"], origin="download", url=source["url"], license=source["license"])


def fetch(url: str, target: pathlib.Path) -> None:
    """Downloads `url`. curl is used when present: it tries IPv4 and IPv6 together, where
    urllib waits out a dead IPv6 route (two minutes per file on some hosts)."""
    if shutil.which("curl"):
        done = subprocess.run(
            ["curl", "-fsSL", "--retry", "2", "--max-time", "900", "-A", USER_AGENT, "-o", str(target), url],
            capture_output=True,
            text=True,
            check=False,
        )
        if done.returncode != 0:
            target.unlink(missing_ok=True)
            raise OSError(done.stderr.strip() or f"curl exited with {done.returncode}")
        return
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=120) as response, target.open("wb") as handle:
        shutil.copyfileobj(response, handle, 1 << 20)


SECTIONS = (text_and_code, documents, images, media, archives, edge_cases, downloads)


def build(root: pathlib.Path, profile: str, offline: bool) -> dict:
    root.mkdir(parents=True, exist_ok=True)
    corpus = Corpus(root, profile, offline)
    for section in SECTIONS:
        section(corpus)
    return finish(corpus)


def finish(corpus: Corpus) -> dict:
    """Stamps modification times, hashes every file and writes the manifest."""
    files = []
    for index, entry in enumerate(sorted(corpus.entries, key=lambda item: item["path"])):
        path = corpus.root / entry["path"]
        stamp = EPOCH + (index % 330) * DAY
        if entry.get("link"):
            files.append(entry)
            continue
        mode = path.stat().st_mode
        os.utime(path, (stamp, stamp))
        files.append({**entry, "bytes": path.stat().st_size, "sha256": sha256(path), "modified": stamp, "read_only": not mode & 0o200})
    manifest = {
        "corpus": "WingDrive standard test corpus",
        "version": 1,
        "profile": corpus.profile,
        "files": files,
        "empty_dirs": sorted(corpus.empty_dirs),
        "skipped": corpus.skipped,
        "totals": {
            "files": sum(1 for item in files if not item.get("link")),
            "bytes": sum(item.get("bytes", 0) for item in files),
            "by_kind": {
                kind: sum(1 for item in files if item["kind"] == kind)
                for kind in sorted({item["kind"] for item in files})
            },
        },
    }
    (corpus.root / MANIFEST).write_text(json.dumps(manifest, indent=1, ensure_ascii=False) + "\n")
    return manifest


def verify(root: pathlib.Path) -> list[str]:
    """Returns one line per difference between `root` and its manifest."""
    manifest = json.loads((root / MANIFEST).read_text())
    problems = []
    for entry in manifest["files"]:
        path = root / entry["path"]
        if entry.get("link"):
            if not path.is_symlink():
                problems.append(f"not a link: {entry['path']}")
            continue
        if not path.is_file():
            problems.append(f"missing: {entry['path']}")
        elif path.stat().st_size != entry["bytes"]:
            problems.append(f"size {path.stat().st_size} != {entry['bytes']}: {entry['path']}")
        elif sha256(path) != entry["sha256"]:
            problems.append(f"content differs: {entry['path']}")
    for folder in manifest["empty_dirs"]:
        if not (root / folder).is_dir():
            problems.append(f"missing folder: {folder}")
    return problems


def index_key(path: str) -> str:
    """The indexer stores the extension in lower case; compare paths the same way."""
    head, dot, extension = path.rpartition(".")
    if not dot or "/" in extension or not head or head.endswith("/"):
        return path
    return f"{head}.{extension.lower()}"


def read_index(database: pathlib.Path, location: str) -> dict[str, dict]:
    """Files a library indexed under the location named `location`, keyed by relative path."""
    connection = sqlite3.connect(f"file:{database}?mode=ro", uri=True)
    try:
        roots = connection.execute(
            "select l.entry_id from locations l join entries e on e.id = l.entry_id "
            "where l.name = ?1 or e.name = ?1 order by l.id",
            (location,),
        ).fetchall()
        if not roots:
            raise SystemExit(f"No location named {location!r} in {database}")
        root = roots[-1][0]
        rows = connection.execute(
            "select e.id, e.parent_id, e.name, e.extension, e.kind, e.size, e.content_id, k.name "
            "from entry_closure c join entries e on e.id = c.descendant_id "
            "left join content_identities i on i.id = e.content_id "
            "left join content_kinds k on k.id = i.kind_id where c.ancestor_id = ?",
            (root,),
        ).fetchall()
    finally:
        connection.close()
    nodes = {row[0]: row for row in rows}

    def relative(entry_id: int) -> str:
        parts = []
        while entry_id != root and entry_id in nodes:
            _, parent, name, extension, *_ = nodes[entry_id]
            parts.append(f"{name}.{extension}" if extension else name)
            entry_id = parent
        return "/".join(reversed(parts))

    index = {}
    for entry_id, _, _, _, kind, size, content_id, kind_name in rows:
        if entry_id == root:
            continue
        index[index_key(relative(entry_id))] = {
            "directory": kind == 1,
            "bytes": size,
            "content_id": content_id,
            "kind": kind_name,
        }
    return index


def compare_index(root: pathlib.Path, database: pathlib.Path, location: str) -> tuple[list[str], dict]:
    """Differences between the manifest and what a library indexed, and a summary."""
    manifest = json.loads((root / MANIFEST).read_text())
    index = read_index(database, location)
    indexed_files = {path for path, item in index.items() if not item["directory"]}
    problems = []
    expected = set()
    left_out = set()
    groups: dict[str, set] = {}
    for entry in manifest["files"]:
        if entry.get("link"):
            continue
        key = index_key(entry["path"])
        expected.add(key)
        found = index.get(key)
        if entry.get("indexed") is False:
            expected.discard(key)
            left_out.add(key)
            if found is not None:
                problems.append(f"indexed, but the default rules leave it out: {entry['path']}")
            continue
        if found is None:
            problems.append(f"not indexed: {entry['path']}")
            continue
        if found["bytes"] != entry["bytes"]:
            problems.append(f"size {found['bytes']} != {entry['bytes']}: {entry['path']}")
        if entry.get("duplicate_group"):
            groups.setdefault(entry["duplicate_group"], set()).add(found["content_id"])
    for group, content_ids in sorted(groups.items()):
        if len(content_ids) != 1 or None in content_ids:
            problems.append(f"duplicates not identified as one content: group {group}")
    for folder in manifest["empty_dirs"]:
        if folder not in index:
            problems.append(f"folder not indexed: {folder}")
    for path in sorted(indexed_files - expected - left_out - {MANIFEST}):
        problems.append(f"indexed but not in the manifest: {path}")
    kinds: dict[str, int] = {}
    for path in indexed_files:
        kind = index[path]["kind"] or "not identified"
        kinds[kind] = kinds.get(kind, 0) + 1
    summary = {"expected": len(expected), "indexed": len(indexed_files - {MANIFEST}), "kinds": dict(sorted(kinds.items()))}
    return problems, summary


def push_android(root: pathlib.Path, dest: str, serial: str | None) -> int:
    """Copies the corpus to a device. Links are left out; Android storage has none."""
    adb = ["adb", *(["-s", serial] if serial else [])]
    manifest = json.loads((root / MANIFEST).read_text())
    subprocess.run([*adb, "shell", "rm", "-rf", dest], check=True)
    subprocess.run([*adb, "shell", "mkdir", "-p", dest], check=True)
    for item in sorted(root.iterdir()):
        if item.name == "edge-cases":
            continue
        subprocess.run([*adb, "push", str(item), f"{dest}/"], check=True, stdout=subprocess.DEVNULL)
    # adb follows links and skips empty folders, so edge-cases goes over without its links.
    staged = root.parent / f".{root.name}-android-edge"
    shutil.rmtree(staged, ignore_errors=True)
    shutil.copytree(root / "edge-cases", staged / "edge-cases", symlinks=True, ignore=shutil.ignore_patterns("links"))
    subprocess.run([*adb, "push", str(staged / "edge-cases"), f"{dest}/"], check=True, stdout=subprocess.DEVNULL)
    shutil.rmtree(staged, ignore_errors=True)
    for folder in manifest["empty_dirs"]:
        subprocess.run([*adb, "shell", "mkdir", "-p", f"'{dest}/{folder}'"], check=True)
    subprocess.run(
        [*adb, "shell", "am", "broadcast", "-a", "android.intent.action.MEDIA_SCANNER_SCAN_FILE", "-d", f"file://{dest}"],
        check=False,
        stdout=subprocess.DEVNULL,
    )
    print(f"Pushed {manifest['totals']['files']} files to {dest}")
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    commands = parser.add_subparsers(dest="command", required=True)
    make = commands.add_parser("build")
    make.add_argument("dir", type=pathlib.Path)
    make.add_argument("--profile", choices=PROFILES, default="standard")
    make.add_argument("--offline", action="store_true", help="skip the downloads")
    check = commands.add_parser("verify")
    check.add_argument("dir", type=pathlib.Path)
    listing = commands.add_parser("list")
    listing.add_argument("--profile", choices=PROFILES, default="standard")
    push = commands.add_parser("push-android")
    push.add_argument("dir", type=pathlib.Path)
    push.add_argument("--serial")
    push.add_argument("--dest", default="/sdcard/WingDriveCorpus")
    compare = commands.add_parser("compare-index")
    compare.add_argument("dir", type=pathlib.Path)
    compare.add_argument("database", type=pathlib.Path)
    compare.add_argument("--location", help="location name; default is the corpus folder name")
    commands.add_parser("checksums")
    args = parser.parse_args(argv)

    if args.command == "build":
        manifest = build(args.dir, args.profile, args.offline)
        totals = manifest["totals"]
        print(f"{totals['files']} files, {totals['bytes'] / 1024**2:.1f} MiB in {args.dir} ({args.profile})")
        for kind, count in totals["by_kind"].items():
            print(f"  {kind:<9} {count}")
        for item in manifest["skipped"]:
            print(f"  skipped {item['path']}: {item['reason']}", file=sys.stderr)
        return 0
    if args.command == "verify":
        problems = verify(args.dir)
        for line in problems:
            print(line)
        print(f"{len(problems)} problem(s)")
        return 1 if problems else 0
    if args.command == "list":
        for source in load_sources():
            if PROFILES.index(args.profile) >= PROFILES.index(source["profile"]):
                print(f"{source['path']}  [{source['license']}]  {source['url']}")
        return 0
    if args.command == "compare-index":
        problems, summary = compare_index(args.dir, args.database, args.location or args.dir.resolve().name)
        for line in problems:
            print(line)
        kinds = ", ".join(f"{kind} {count}" for kind, count in summary["kinds"].items())
        print(f"{summary['indexed']} of {summary['expected']} files indexed, {len(problems)} difference(s)")
        print(f"kinds: {kinds}")
        return 1 if problems else 0
    if args.command == "push-android":
        return push_android(args.dir, args.dest, args.serial)
    if args.command == "checksums":
        import tempfile

        with tempfile.TemporaryDirectory() as tmp:
            for source in load_sources():
                target = pathlib.Path(tmp) / "file"
                fetch(source["url"], target)
                print(f"{sha256(target)}  {target.stat().st_size:>10}  {source['path']}")
        return 0
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
