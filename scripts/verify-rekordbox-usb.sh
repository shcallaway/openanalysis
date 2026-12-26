#!/usr/bin/env bash
# Checks a Rekordbox USB export with independent readers and a Rekordbox golden export, no
# hardware. See scripts/verify_rekordbox_usb.py (--help) and docs in the README of
# fixtures/rekordbox-golden/.
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 scripts/verify_rekordbox_usb.py "$@"
