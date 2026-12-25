#!/usr/bin/env python3
"""Load every library WingDrive ships from a native-deps folder.

Run it under an emulated old processor to prove that nothing needs newer instructions
at load time, which is when static initializers run:

    qemu-x86_64 -cpu phenom python3 scripts/native-deps/load_libraries.py <native-deps>/lib
"""

import ctypes
import os
import sys
from pathlib import Path

# ONNX Runtime is in the archive, but WingDrive neither links nor ships it.
LIBRARIES = [
    "libavutil.so",
    "libswresample.so",
    "libswscale.so",
    "libpostproc.so",
    "libavcodec.so",
    "libavformat.so",
    "libavfilter.so",
    "libheif.so",
    "libpdfium.so",
]


def main() -> int:
    folder = Path(sys.argv[1]).resolve()
    failed = False
    for name in LIBRARIES:
        # Printed first: an illegal instruction ends the process inside the load.
        print(f"{name}: ", end="", flush=True)
        try:
            ctypes.CDLL(str(folder / name), mode=os.RTLD_NOW)
        except OSError as error:
            print(error, flush=True)
            failed = True
        else:
            print("ok", flush=True)
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
