#!/usr/bin/env bash
# Serato smoke run on the click vectors (short generated tones): Rekordbox XML -> Serato
# copies -> OpenAnalysis -> Serato copies. Checks, in order:
#  1. the write copies every writable file (MP3, AIFF, WAV, FLAC, M4A);
#  2. each copy has the same audio_sha256 as its source, and the sources are byte-identical
#     before and after;
#  3. the output must be empty: a second run into it exits 1 and changes nothing;
#  4. no .oa-partial file is left;
#  5. Serato -> OpenAnalysis -> Serato reproduces every file and the database byte for byte;
#  6. the document read from the copies validates.
# Usage: scripts/smoke-serato.sh [path/to/openanalysis]
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
bin="${1:-target/debug/openanalysis}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
status=0
fail() { echo "FAIL: $*" >&2; status=1; }

cat > "$tmp/lib.xml" <<XML
<?xml version="1.0" encoding="UTF-8"?>
<DJ_PLAYLISTS Version="1.0.0">
  <PRODUCT Name="rekordbox" Version="7.0.9" Company="AlphaTheta"/>
  <COLLECTION Entries="6">
    <TRACK TrackID="1" Name="Flac" Artist="A" Year="2024" Tonality="Am" Location="file://localhost$PWD/vectors/click-44k.flac">
      <TEMPO Inizio="0.050" Bpm="120.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="Drop" Type="0" Start="0.500" Num="0" Red="40" Green="226" Blue="20"/>
      <POSITION_MARK Name="" Type="0" Start="1.000" Num="-1"/>
      <POSITION_MARK Name="Loop A" Type="4" Start="1.000" End="1.500" Num="-1" Red="48" Green="90" Blue="255"/>
    </TRACK>
    <TRACK TrackID="2" Name="Aiff" Artist="A" Location="file://localhost$PWD/vectors/click-44k.aiff">
      <TEMPO Inizio="0.050" Bpm="120.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="One" Type="0" Start="0.250" Num="1" Red="255" Green="0" Blue="0"/>
    </TRACK>
    <TRACK TrackID="3" Name="Mp3 lame" Location="file://localhost$PWD/vectors/click-lame-header.mp3">
      <TEMPO Inizio="0.050" Bpm="120.00" Metro="4/4" Battito="1"/>
      <TEMPO Inizio="0.550" Bpm="90.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="" Type="0" Start="0.550" Num="-1"/>
    </TRACK>
    <TRACK TrackID="4" Name="Mp3 no header" Location="file://localhost$PWD/vectors/click-no-header.mp3">
      <TEMPO Inizio="0.062" Bpm="128.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="Intro" Type="0" Start="0.062" Num="0" Red="255" Green="0" Blue="0"/>
    </TRACK>
    <TRACK TrackID="5" Name="M4a" Location="file://localhost$PWD/vectors/click-aac-editlist.m4a">
      <TEMPO Inizio="0.050" Bpm="120.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="First click" Type="0" Start="0.098" Num="0"/>
    </TRACK>
    <TRACK TrackID="6" Name="Wav" Location="file://localhost$PWD/vectors/click-44k.wav">
      <TEMPO Inizio="0.050" Bpm="120.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="Wav cue" Type="0" Start="0.500" Num="0" Red="40" Green="226" Blue="20"/>
    </TRACK>
  </COLLECTION>
  <PLAYLISTS>
    <NODE Type="0" Name="ROOT" Count="2">
      <NODE Name="All" Type="1" KeyType="0" Entries="5">
        <TRACK Key="1"/><TRACK Key="2"/><TRACK Key="3"/><TRACK Key="4"/><TRACK Key="5"/>
      </NODE>
      <NODE Type="0" Name="Sets" Count="2">
        <NODE Name="Sets" Type="1" KeyType="0" Entries="1"><TRACK Key="2"/></NODE>
        <NODE Name="Warm-up" Type="1" KeyType="0" Entries="2"><TRACK Key="1"/><TRACK Key="5"/></NODE>
      </NODE>
    </NODE>
  </PLAYLISTS>
</DJ_PLAYLISTS>
XML

before="$(cd vectors && sha256sum click-44k.flac click-44k.aiff click-lame-header.mp3 click-no-header.mp3 click-aac-editlist.m4a click-44k.wav)"

"$bin" convert "$tmp/lib.xml" --from rekordbox-xml --to serato -o "$tmp/s1" 2> "$tmp/w1.log" || fail "write to serato"
cat "$tmp/w1.log"
grep -q "wrote 6 of 6 tracks" "$tmp/w1.log" || fail "expected 6 of 6 tracks written"
for f in click-44k.flac click-44k.aiff click-lame-header.mp3 click-no-header.mp3 click-aac-editlist.m4a click-44k.wav; do
  [ -f "$tmp/s1/$f" ] || fail "missing copy $f"
  [ "$("$bin" hash "$tmp/s1/$f" | cut -d' ' -f1)" = "$("$bin" hash "vectors/$f" | cut -d' ' -f1)" ] || fail "audio_sha256 of $f differs"
  cmp -s "$tmp/s1/$f" "vectors/$f" && fail "$f has no Serato data (copy is identical to the source)"
done
[ -f "$tmp/s1/_Serato_/database V2" ] || fail "no database V2"
[ -f "$tmp/s1/_Serato_/Subcrates/All.crate" ] || fail "no All.crate"
[ -f "$tmp/s1/_Serato_/Subcrates/Sets.crate" ] || fail "the folder's own playlist did not become Sets.crate"
[ -f "$tmp/s1/_Serato_/Subcrates/Sets%%Warm-up.crate" ] || fail "no nested crate"
[ -z "$(find "$tmp/s1" -name '*.oa-partial')" ] || fail "an .oa-partial file is left"
[ "$(cd vectors && sha256sum click-44k.flac click-44k.aiff click-lame-header.mp3 click-no-header.mp3 click-aac-editlist.m4a click-44k.wav)" = "$before" ] || fail "a source file changed"

# The output must be empty: a second run exits 1 and writes nothing.
snap="$(cd "$tmp/s1" && find . -type f -exec sha256sum {} + | sort)"
if "$bin" convert "$tmp/lib.xml" --from rekordbox-xml --to serato -o "$tmp/s1" 2> "$tmp/w2.log"; then fail "wrote into a non-empty folder"; fi
grep -q "is not empty" "$tmp/w2.log" || fail "no 'not empty' message"
[ "$(cd "$tmp/s1" && find . -type f -exec sha256sum {} + | sort)" = "$snap" ] || fail "a refused run changed the output"

# Serato -> OpenAnalysis -> Serato reproduces every file.
"$bin" convert "$tmp/s1" --from serato -o "$tmp/a.oa.json" 2> "$tmp/r1.log" || fail "read serato"
cat "$tmp/r1.log"
grep -q "read: 6 of 6 tracks, 0 skipped" "$tmp/r1.log" || fail "expected 6 of 6 tracks read back"
"$bin" validate "$tmp/a.oa.json" || fail "a.oa.json does not validate"
"$bin" convert "$tmp/a.oa.json" --to serato -o "$tmp/s2" 2> "$tmp/w3.log" || fail "second write"
cat "$tmp/w3.log"
diff -r "$tmp/s1" "$tmp/s2" > /dev/null || { diff -rq "$tmp/s1" "$tmp/s2" >&2; fail "Serato -> OpenAnalysis -> Serato changed a file"; }

if [ "$status" -eq 0 ]; then echo "smoke-serato: all good"; else echo "smoke-serato: FAILED"; fi
exit "$status"
