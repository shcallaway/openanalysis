#!/usr/bin/env python3
"""Rewrite version and sha256 lines in Formula/openanalysis.rb.

usage: update-formula.py FORMULA VERSION SHA_MAC_ARM SHA_MAC_X64 SHA_LINUX_ARM SHA_LINUX_X64
"""

import re
import sys
from pathlib import Path

SHA_COUNT = 4


def main() -> None:
    path, version, *shas = sys.argv[1:]
    if len(shas) != SHA_COUNT or not all(
        re.fullmatch(r"[0-9a-f]{64}", s) for s in shas
    ):
        sys.exit("expected four sha256 values")
    formula = Path(path)
    text = re.sub(
        r'version "[^"]+"', f'version "{version}"', formula.read_text(), count=1
    )
    pending = iter(shas)
    text = re.sub(r'sha256 "[0-9a-f]{64}"', lambda _: f'sha256 "{next(pending)}"', text)
    formula.write_text(text)


main()
