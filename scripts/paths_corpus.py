#!/usr/bin/env python3
"""Writes crates/core/tests/data/pattern_corpus.tsv: about 400 path patterns,
each run through `mediamtx --validate-conf` (MediaMTX's own Go regexp, M4 of
the paths plan), with the verdict and the refusal text.

    python scripts/paths_corpus.py --mediamtx <mediamtx.exe> [--out FILE]

The test crates/core/tests/pattern_corpus.rs asserts that oxrtc's
`PathPattern::parse` agrees on every line, apart from the few lines it lists
with their reason. A pattern is written as a single-quoted YAML key, so the
YAML layer never changes it. Columns: pattern (percent-escaped: `%`, tab,
newline, carriage return), `accepted` or `refused`, MediaMTX's first error
line (empty when accepted).
"""

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUT = ROOT / "crates" / "core" / "tests" / "data" / "pattern_corpus.tsv"


def corpus():
    """The patterns, in a stable order, without duplicates."""
    p = []
    # Literals, anchors and the plain constructs of an operator's file.
    p += ["cam", "^cam$", "^cam1$", "cam1", "^cam(\\d+)$", "^cam\\d+$", "^cam([0-9]+)$", "^live/(.+)$",
          "^live/([^/]+)/(.+)$", "^(.+)$", "^.*$", "^.+$", ".*", ".", "^$", "", "^", "$", "^a|b$", "(a)|(b)",
          "^(cam|door)/(\\d+)$", "^cam(?:\\d+)$", "^(?:a|b)+$", "^cam-(\\w+)$", "^[a-z]+/[0-9]+$",
          "^[^/]+$", "^[a-zA-Z0-9_.-]+$", "^cam\\.(\\d+)$", "\\.m3u8$", "^a/b/c$", "^/a$", "^a/$"]
    # Escapes and classes of RE2.
    for e in ["\\d", "\\D", "\\w", "\\W", "\\s", "\\S", "\\b", "\\B", "\\A", "\\z", "\\n", "\\t", "\\r", "\\f",
              "\\v", "\\a", "\\x41", "\\x{41}", "\\x{10FFFF}", "\\x{110000}", "\\101", "\\0", "\\1", "\\Q.\\E",
              "\\Qa+b\\E", "\\Q", "\\E", "\\.", "\\*", "\\-", "\\/", "\\_", "\\C", "\\Z", "\\G", "\\h", "\\H",
              "\\R", "\\X", "\\K", "\\<", "\\>", "\\e", "\\c", "\\u0041", "\\U00000041", "\\N", "\\o{101}",
              "\\y", "\\i", "\\j", "\\k", "\\l", "\\m", "\\q", "\\g", "\\p", "\\P", "\\8", "\\9", "\\ "]:
        p.append("^" + e + "$")
    for c in ["[abc]", "[^abc]", "[a-z]", "[a-z0-9]", "[]a]", "[^]a]", "[a-]", "[-a]", "[a\\-z]", "[\\d]",
              "[\\D]", "[\\w-]", "[\\s]", "[[:alpha:]]", "[[:^alpha:]]", "[[:digit:]]", "[[:alnum:]]",
              "[[:word:]]", "[[:space:]]", "[[:upper:]]", "[[:lower:]]", "[[:punct:]]", "[[:xdigit:]]",
              "[[:ascii:]]", "[[:blank:]]", "[[:cntrl:]]", "[[:graph:]]", "[[:print:]]", "[[:foo:]]", "[[:alpha:]",
              "[a", "a]", "[]", "[^]", "[z-a]", "[a-a]", "[\\x41-\\x5a]", "[\\pL]", "[\\p{Greek}]", "[^\\pL]",
              "[a&&b]", "[a--b]", "[a~~b]", "[a||b]", "[[a]]", "[a[b]]", "[\\Q-\\E]", "[\\b]", "[\\B]",
              "[\\A]", "[\\z]", "[.]", "[*]", "[$^]", "[\\]]", "[\\[]", "[a-\\d]", "[\\d-z]", "[--a]"]:
        p.append("^" + c + "$")
    # Unicode classes and scripts.
    for u in ["\\pL", "\\PL", "\\p{L}", "\\p{Lu}", "\\p{Ll}", "\\p{N}", "\\p{Nd}", "\\p{P}", "\\p{S}", "\\p{Z}",
              "\\p{Greek}", "\\p{Latin}", "\\p{Cyrillic}", "\\p{Han}", "\\p{Hiragana}", "\\p{Arabic}",
              "\\p{^Greek}", "\\P{Greek}", "\\p{Foo}", "\\p{}", "\\p{L", "\\pX", "\\p{Any}", "\\p{IsGreek}",
              "\\p{Script=Greek}", "\\p{sc=Greek}", "\\p{Letter}", "\\p{Lowercase_Letter}", "\\p{greek}",
              "\\p{ASCII}", "\\p{Alphabetic}", "\\p{White_Space}", "\\p{Emoji}", "\\p{Cc}", "\\p{C}", "\\p{M}",
              "\\p{Zs}", "\\p{Sc}", "\\p{Nl}", "\\p{No}", "\\p{Pd}", "\\p{Han}+", "\\p{Common}", "\\p{Inherited}"]:
        p.append("^" + u + "$")
    # Flags, groups, names and look-around.
    for g in ["(?i)cam", "(?i:cam)", "(?s).", "(?m)^a$", "(?U)a+", "(?-i)a", "(?i-s)a", "(?is)a", "(?ims)a",
              "(?x)a b", "(?u)a", "(?imsU)a", "(?i", "(?)", "(?:)", "(?:a)", "(?P<n>a)", "(?P<n>a)(?P<n>b)",
              "(?P<n>", "(?P<>a)", "(?P<1a>a)", "(?P<a1>a)", "(?P<a-b>a)", "(?P<a b>a)", "(?P=n)", "(?P>n)",
              "(?<n>a)", "(?<n>a)\\k<n>", "(?'n'a)", "(?=a)", "(?!a)", "(?<=a)", "(?<!a)", "(?>a)", "(?|a|b)",
              "(?#comment)a", "(?R)", "(?1)", "(?&n)", "(?(1)a|b)", "(?^)", "(?i)(?-i)", "(?ii)a", "(?--i)a",
              "(?-)a", "(?i-)a", "(?i:a", "()", "(", ")", "(()", "())", "(a", "a)", "((a))", "(((a)))",
              "(a)(b)(c)(d)", "(?P<a>x)(?P<b>y)", "(?P<_a>x)", "(?P<A>x)", "(?P<é>x)", "(?P<a.b>x)"]:
        p.append(g)
    # Repetition.
    for r in ["a*", "a+", "a?", "a*?", "a+?", "a??", "a**", "a++", "a+*", "a?*", "a*+", "a???", "*a", "+a", "?a",
              "a|*", "(*)", "^*", "$*", "^+", "\\b+", "\\b*", "a{0}", "a{1}", "a{2}", "a{2,}", "a{2,5}",
              "a{,5}", "a{2,1}", "a{0,0}", "a{1000}", "a{1001}", "a{1000,}", "a{1001,}", "a{0,1000}",
              "a{0,1001}", "a{1,1000}", "a{999,1000}", "a{1000,1001}", "a{100000}", "a{99999999999}",
              "a{1,2,3}", "a{", "a{1", "a{1,", "a{1,2", "a{}", "a{ 1 }", "a{1 }", "{1}", "{", "a}", "a{x}",
              "a{1}{2}", "a{1}*", "a{1}?", "a{1}+", "(a{3}){3}", "(a{30}){30}", "(a{100}){100}",
              "(a{1000}){1000}", "(a{2}){501}", "(a{1000}){2}", "((a{10}){10}){10}", "((a{10}){10}){11}",
              "(a{500}){2}", "(a{501}){2}", "(a{1000}){1000}b", "(?:a{1000}){1000}", "a{1000}{1000}",
              "(((a{10}){10}){10}){10}", "(?:a{4}){250}", "(?:a{4}){251}", "[a-z]{1000}", "[a-z]{1001}",
              "\\d{1000}", "\\d{1001}", "(\\d{100}){10}", "(\\d{100}){11}", ".{1000}", ".{1001}",
              "(a*){1000}", "(a*)*", "(a+)+$", "(a|aa)+$", "(a*)+", "(a?){100}a{100}", "(?:a?){1000}",
              "(?:a?){1001}", "^(a?){25}(a){25}$"]:
        p.append(r)
    # Limits: length, groups, nesting.
    p += ["a" * 1024, "a" * 1025, "a" * 4096, "^" + "a" * 1022 + "$", "^" + "a" * 1023 + "$",
          "(a)" * 31, "(a)" * 32, "(a)" * 33, "(a)" * 100, "(?:a)" * 300, "((a))" * 16, "((a))" * 17,
          "(" * 250 + "a" + ")" * 250, "(" * 251 + "a" + ")" * 251, "(" * 100 + "a" + ")" * 100,
          "(?:" * 250 + "a" + ")" * 250, "(?:" * 251 + "a" + ")" * 251, "(?:" * 1000 + "a" + ")" * 1000,
          "(?:" * 300 + "a" + ")" * 300, "[" * 5, "(?:a|b|c|d|e|f|g|h|i|j){2}", "(" * 40 + ")" * 40,
          "\\pL{10}{10}", "\\pL{100}", "\\pL{500}", "\\pL{1000}", "[\\pL\\pN]{500}", "(?i)\\pL{100}",
          "(?i)[a-z]{500}", "\\w{1000}", "\\w{500}\\w{500}", ".{500}.{500}", "(.{100}){10}"]
    # Alternations and anchors at odd places.
    p += ["a|b|c", "a||b", "|a", "a|", "|", "||", "(|)", "(a|)", "(|a)", "^|$", "^^", "$$", "^$^$", "a^b", "a$b",
          "\\A\\z", "\\Aa", "a\\z", "(?m)^$", "(?s)^.$", "a.b", "a\\.b", ".*?", ".+?", ".??", "(.)*", "(.*)*",
          "(.*)+", "(a|b)*c", "(?i)ÀÉ", "é", "ü", "日本", "^日本(\\d+)$", "\\x{65E5}", "[日本]", "[à-ÿ]",
          "(?i)straße", "(?i)K", "(?i)ſ", "(?i)\\x{212A}", "\\", "a\\", "\\\\", "\\\\\\", "\\/", "\\ \\", "\\#",
          "\\!", "\\@", "\\%", "\\&", "\\=", "\\:", "\\;", "\\,", "\\\"", "\\'", "\\`", "\\~", "\\^", "\\$",
          "\\|", "\\(", "\\)", "\\[", "\\]", "\\{", "\\}", "\\+", "\\?", "\\\\d"]
    # Names an operator would write.
    p += ["~", "^~cam", "cam~", "all", "all_others", "^cam(\\d{1,3})$", "^cam-(\\d+)-(\\d+)$",
          "^rtsp/([^/]+)/(.*)$", "^(?P<site>[a-z]+)/(?P<cam>\\d+)$", "^(?i)CAM(\\d+)$", "(?i)^cam(\\d+)$",
          "^(front|back)(door)?$", "^[a-z0-9]+(?:/[a-z0-9]+)*$", "^(?:[^/]+/)*([^/]+)$",
          "^live/(?:hd|sd)/(.+)$", "^\\w+/\\w+$", "^cam[0-9]{2}$", "^cam[0-9]{2,}$", "^c(a)(m)(\\d)$"]
    seen, out = set(), []
    for item in p:
        if item not in seen:
            seen.add(item)
            out.append(item)
    return out


def escape(text):
    return text.replace("%", "%25").replace("\t", "%09").replace("\n", "%0A").replace("\r", "%0D")


def yaml_key(pattern):
    return "'~" + pattern.replace("'", "''") + "'"


def judge(exe, work, pattern, n):
    """('accepted' | 'refused', first error line) of `~pattern` under paths:."""
    conf = work / f"c{n}.yml"
    tmp = work / f"c{n}.tmp"
    tmp.write_text("paths:\n  " + yaml_key(pattern) + ":\n", encoding="utf-8", newline="\n")
    os.replace(tmp, conf)  # written aside and renamed, as the plan's hygiene rule asks
    done = subprocess.run([exe, f"--validate-conf={conf}"], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=60)
    conf.unlink()
    if done.returncode == 0:
        return "accepted", ""
    lines = [ln for ln in (done.stdout + done.stderr).splitlines() if ln.startswith("ERR")]
    return "refused", escape(lines[0] if lines else "refused")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mediamtx", required=True)
    ap.add_argument("--out", default=str(DEFAULT_OUT))
    args = ap.parse_args()
    patterns = corpus()
    rows = []
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        for n, pattern in enumerate(patterns):
            verdict, text = judge(args.mediamtx, work, pattern, n)
            rows.append(f"{escape(pattern)}\t{verdict}\t{text}")
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    scratch = out.with_suffix(".tmp")
    scratch.write_text("\n".join(rows) + "\n", encoding="utf-8", newline="\n")
    os.replace(scratch, out)
    accepted = sum(1 for r in rows if "\taccepted\t" in r)
    print(f"{len(rows)} patterns, {accepted} accepted, {len(rows) - accepted} refused -> {out}")


if __name__ == "__main__":
    sys.exit(main())
