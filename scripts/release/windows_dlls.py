#!/usr/bin/env python3
"""Visual C++ runtime of the Windows bundles.

Usage:
  windows_dlls.py add-vc-runtime <dll-dir>
  windows_dlls.py check <dir>

wing-daemon.exe, wing.exe, wing-elevate.exe and onnxruntime.dll load the Visual C++ runtime
(VCRUNTIME140.dll, MSVCP140.dll and their numbered siblings). A fresh Windows has none of
them in System32, so the bundles carry their own copies next to the programs.

add-vc-runtime copies the x64 runtime of the installed Visual Studio into <dll-dir>
(apps/.deps/bin), from where the installers and the command line archive pick every DLL.

check reads the import tables of each .exe and .dll in <dir> and fails when one of them
loads a Visual C++ runtime DLL that is not in <dir>. A build machine always has the runtime
in System32, so starting the programs there proves nothing about a fresh Windows.
"""

from __future__ import annotations

import os
import pathlib
import re
import shutil
import struct
import subprocess
import sys

# Redistributable DLLs of Microsoft.VC*.CRT that the bundles copy.
RUNTIME_GLOBS = ("vcruntime140*.dll", "msvcp140*.dll")
# Imports that only the Visual C++ redistributable provides. The Universal CRT
# (ucrtbase.dll, api-ms-win-crt-*.dll) is part of Windows 10 and later.
RUNTIME_IMPORT = re.compile(r"^(vcruntime|msvcp|vccorlib|concrt|vcomp)\d+.*\.dll$", re.IGNORECASE)

IMPORT_DIRECTORY = 1
DELAY_IMPORT_DIRECTORY = 13


def imports(path: pathlib.Path) -> list[str]:
    """Names of the DLLs a PE file imports, delay-loaded ones included."""
    data = path.read_bytes()
    if data[:2] != b"MZ":
        raise ValueError(f"{path.name} is not a PE file")
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe : pe + 4] != b"PE\0\0":
        raise ValueError(f"{path.name} is not a PE file")
    section_count = struct.unpack_from("<H", data, pe + 6)[0]
    optional_size = struct.unpack_from("<H", data, pe + 20)[0]
    optional = pe + 24
    magic = struct.unpack_from("<H", data, optional)[0]
    directories = optional + (112 if magic == 0x20B else 96)
    sections = []
    for index in range(section_count):
        header = optional + optional_size + index * 40
        virtual_size, virtual_address, raw_size, raw_offset = struct.unpack_from("<IIII", data, header + 8)
        sections.append((virtual_address, max(virtual_size, raw_size), raw_offset))

    def offset(rva: int) -> int | None:
        for virtual_address, size, raw_offset in sections:
            if virtual_address <= rva < virtual_address + size:
                return rva - virtual_address + raw_offset
        return None

    def name_at(rva: int) -> str:
        start = offset(rva)
        if start is None:
            raise ValueError(f"{path.name} has an import name outside its sections")
        return data[start : data.index(b"\0", start)].decode("ascii")

    def table(directory: int, entry_size: int, name_field: int) -> list[str]:
        rva = struct.unpack_from("<I", data, directories + directory * 8)[0]
        start = offset(rva) if rva else None
        names = []
        while start is not None:
            entry = data[start : start + entry_size]
            if len(entry) < entry_size or not any(entry):
                break
            names.append(name_at(struct.unpack_from("<I", entry, name_field)[0]))
            start += entry_size
        return names

    return table(IMPORT_DIRECTORY, 20, 12) + table(DELAY_IMPORT_DIRECTORY, 32, 4)


def missing_runtime(directory: pathlib.Path) -> dict[str, list[str]]:
    """Maps each program or DLL of the directory to the runtime DLLs it loads and the directory lacks."""
    present = {path.name.lower() for path in directory.iterdir() if path.is_file()}
    missing = {}
    for path in sorted(directory.iterdir()):
        if not path.is_file() or path.suffix.lower() not in (".exe", ".dll"):
            continue
        absent = sorted({name for name in imports(path) if RUNTIME_IMPORT.match(name) and name.lower() not in present})
        if absent:
            missing[path.name] = absent
    return missing


def redist_directory() -> pathlib.Path:
    """The x64 Microsoft.VC*.CRT folder of the newest Visual C++ toolset installed."""
    roots = []
    if os.environ.get("VCToolsRedistDir"):
        roots.append(pathlib.Path(os.environ["VCToolsRedistDir"]).parent)
    vswhere = pathlib.Path(os.environ.get("ProgramFiles(x86)", "")) / "Microsoft Visual Studio/Installer/vswhere.exe"
    if vswhere.is_file():
        found = subprocess.run(
            [str(vswhere), "-latest", "-products", "*", "-property", "installationPath"],
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()
        if found:
            roots.append(pathlib.Path(found) / "VC/Redist/MSVC")

    def version(path: pathlib.Path) -> tuple[int, ...]:
        return tuple(int(part) for part in path.parents[1].name.split(".") if part.isdigit())

    candidates = [path for root in roots for path in root.glob("*/x64/Microsoft.VC*.CRT") if version(path)]
    if not candidates:
        raise SystemExit("No Visual C++ redistributable folder found (VC/Redist/MSVC/<version>/x64/Microsoft.VC*.CRT)")
    return max(candidates, key=version)


def add_vc_runtime(target: pathlib.Path) -> int:
    source = redist_directory()
    target.mkdir(parents=True, exist_ok=True)
    copied = sorted({path for pattern in RUNTIME_GLOBS for path in source.glob(pattern)})
    if not copied:
        raise SystemExit(f"{source} has no Visual C++ runtime DLL")
    for path in copied:
        shutil.copy2(path, target / path.name)
    print(f"Visual C++ runtime from {source}: {', '.join(path.name for path in copied)}")
    return 0


def check(directory: pathlib.Path) -> int:
    missing = missing_runtime(directory)
    for name, absent in missing.items():
        print(f"{name} loads {', '.join(absent)}, missing from {directory}", file=sys.stderr)
    if missing:
        return 1
    print(f"{directory}: every Visual C++ runtime DLL the programs load is present")
    return 0


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[0] not in ("add-vc-runtime", "check"):
        print(__doc__, file=sys.stderr)
        return 2
    directory = pathlib.Path(argv[1])
    return add_vc_runtime(directory) if argv[0] == "add-vc-runtime" else check(directory)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
