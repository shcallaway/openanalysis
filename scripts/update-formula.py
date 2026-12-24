#!/usr/bin/env python3
"""Rewrite version and sha256 lines in Formula/openanalysis.rb.

usage: update-formula.py FORMULA VERSION SHA_MAC_ARM SHA_MAC_X64 SHA_LINUX_ARM SHA_LINUX_X64
"""
import re
import sys

path, version, *shas = sys.argv[1:]
if len(shas) != 4 or not all(re.fullmatch(r"[0-9a-f]{64}", s) for s in shas):
    sys.exit("expected four sha256 values")
text = open(path).read()
text = re.sub(r'version "[^"]+"', f'version "{version}"', text, count=1)
it = iter(shas)
text = re.sub(r'sha256 "[0-9a-f]{64}"', lambda m: f'sha256 "{next(it)}"', text)
open(path, "w").write(text)
