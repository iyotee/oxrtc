#!/usr/bin/env python3
"""Writes crates/core/tests/data/name_corpus.tsv: about 300 path names, each
run through `mediamtx --validate-conf` as a `paths:` key (MediaMTX's
IsValidPathName, M1 of the paths plan), with the verdict and the first error
line.

    python scripts/paths_names.py --mediamtx <mediamtx.exe> [--out FILE]

The test crates/core/tests/name_corpus.rs asserts that oxrtc's
`ClientPathName` is MediaMTX's grammar line by line (apart from the lines it
lists) and that `StreamName` takes every name MediaMTX takes. Names are
written as double-quoted YAML scalars with escapes, so no byte reaches the
YAML layer raw. Columns: name (percent-escaped), `accepted` or `refused`, the
error line.
"""

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUT = ROOT / "crates" / "core" / "tests" / "data" / "name_corpus.tsv"


def names():
    n = ["cam", "cam1", "Cam1", "CAM1", "cam_1", "cam-1", "cam.1", "a/b", "a/b/c", "a/b/c/d/e", "a.b/c.d",
         "A/B/c", "a-b_c.d/e", "0", "00", "9a", "a9", "_", "-", ".", "..", "...", "....", "a/.", "a/..", "./a",
         "../a", "a/./b", "a/../b", ".a", "a.", "a/.b", "a./b", "/", "//", "///", "/a", "a/", "/a/", "//a",
         "a//b", "a///b", "a//", "a b", " a", "a ", " ", "a  b", "a\tb", "a\nb", "a\rb", "a\x00b", "a\x01b",
         "a\x1fb", "a\x7fb", "a\x80b", "a\u0085b", "a\u2028b", "a\u2029b", "a\u200bb", "a\ufeffb", "a\u202eb",
         "é", "ü", "日本", "カメラ", "a/é", "cafe\u0301", "\U0001f600", "a\U0001f600b", "ß", "İ",
         "a:b", "x:y", "a;b", "a,b", "a@b", "a#b", "a?b", "a&b", "a=b", "a+b", "a*b", "a!b", "a$b", "a%b",
         "a%20b", "a%2Fb", "a%2e", "a(b)", "a[b]", "a{b}", "a<b>", "a|b", "a\\b", "a'b", 'a"b', "a`b", "a^b",
         "a~b", "a~", "~", "_publish", "_publish/x", "_publisher", "a/_publish", "all", "all_others",
         "a b/c d", "http://x", "rtsp://x/y", "a:80", "a/b?c=d", "a/b#c", "a.m3u8", "a/index.m3u8", "a.mp4",
         "a/whep", "a/whip", "a/stream", "a/hls", "a/b.ts", "con", "CON", "aux", "nul", "com1", "lpt1",
         "prn", "a/con", "con.txt", "a:", ":a", "a::b", "a..b", "a...b", "a.-.b", "a--b", "a__b", "-a", "a-",
         "_a", "a_", "a/-", "a/_", "a/0", "0/a", "a/b/", "/a/b", "a/b//", "x" * 1, "x" * 10, "x" * 100,
         "x" * 127, "x" * 128, "x" * 129, "x" * 200, "x" * 255, "x" * 256, "x" * 257, "x" * 300, "x" * 1000,
         "a/" * 100 + "a", "a/" * 128 + "a", "a/" * 129 + "a", "é" * 128, "é" * 129,
         "a/b c", "a b/c", "front door", "Front Door", "front-door", "front_door", "front.door", "front/door",
         "FRONT/DOOR", "cam/1/2/3", "site1/cam1", "site 1/cam 1", "a/b-c", "a-b/c", "a_b/c", "a.b.c.d.e",
         "1.2.3.4", "192.168.1.1", "cam1.local", "cam1:554", "cam1/stream1", "cam1/stream1/", "/cam1/stream1",
         "live", "live/", "live/abc", "live/abc/def", "live/a b", "live/é", "stream1", "stream_1", "Stream-1",
         "main", "sub", "main/sub", "cam1_main", "cam1_sub", "ptz", "ptz/1", "door", "front", "back", "garage",
         "0cam", "cam0", "000", "a/0/0", "a/00", "a.0", "0.a", "a-0", "0-a", "a_0", "0_a", "a/a", "a/aa",
         "aa/a", "aaa", "AAA", "aAa", "A_a", "A-a", "A.a", "a/A", "A/a", "a/b/C", "a/B/c", "A/b/c"]
    # Every ASCII byte between two letters and as a lone name.
    for b in range(0x20, 0x7f):
        n.append("a" + chr(b) + "b")
    seen, out = set(), []
    for item in n:
        if item not in seen:
            seen.add(item)
            out.append(item)
    return out


def escape(text):
    return "".join(f"%{b:02X}" if b < 0x20 or b in (0x25, 0x7f) else chr(b) for b in text.encode("utf-8")
                   ) if all(ord(c) < 0x80 for c in text) else "".join(
        c if ord(c) >= 0x80 else (f"%{ord(c):02X}" if ord(c) < 0x20 or c in "%\x7f" else c) for c in text)


def yaml_key(name):
    out = ['"']
    for c in name:
        o = ord(c)
        if c in '"\\':
            out.append("\\" + c)
        elif o < 0x20 or o == 0x7f or 0x80 <= o < 0xa0 or o in (0x2028, 0x2029, 0xfeff, 0x200b, 0x202e):
            out.append(f"\\u{o:04x}")
        else:
            out.append(c)
    out.append('"')
    return "".join(out)


def judge(exe, work, name, i):
    conf = work / f"n{i}.yml"
    tmp = work / f"n{i}.tmp"
    tmp.write_text("paths:\n  " + yaml_key(name) + ":\n", encoding="utf-8", newline="\n")
    os.replace(tmp, conf)
    done = subprocess.run([exe, f"--validate-conf={conf}"], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=60)
    conf.unlink()
    if done.returncode == 0:
        return "accepted", ""
    lines = [ln for ln in (done.stdout + done.stderr).splitlines() if ln.startswith("ERR")]
    return "refused", escape(lines[0].replace(str(conf), "<conf>") if lines else "refused")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mediamtx", required=True)
    ap.add_argument("--out", default=str(DEFAULT_OUT))
    args = ap.parse_args()
    rows = []
    with tempfile.TemporaryDirectory() as tmp:
        for i, name in enumerate(names()):
            verdict, text = judge(args.mediamtx, Path(tmp), name, i)
            rows.append(f"{escape(name)}\t{verdict}\t{text}")
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    scratch = out.with_suffix(".tmp")
    scratch.write_text("\n".join(rows) + "\n", encoding="utf-8", newline="\n")
    os.replace(scratch, out)
    accepted = sum(1 for r in rows if "\taccepted\t" in r)
    print(f"{len(rows)} names, {accepted} accepted, {len(rows) - accepted} refused -> {out}")


if __name__ == "__main__":
    sys.exit(main())
