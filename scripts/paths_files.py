#!/usr/bin/env python3
"""Writes the corpus of `paths:` files and MediaMTX 1.21.3's verdict on each.

Plan N-PATHS-REGEX, PF1. Every file is one `.yml` in
`apps/oxrtc/tests/data/paths_files/`, and `expected.tsv` holds, for each, what
`mediamtx --validate-conf` said (`ok` or `refused`) and its message, so that
`apps/oxrtc/tests/paths_files.rs` can hold oxrtc's parser to the same verdicts
without the binary (CI has none).

The corpus is: the `pathDefaults:` and `paths:` sections of MediaMTX's shipped
`mediamtx.yml`, every `paths:` example of its documentation, and the cases of
`HAND` below (the value syntax, each refusal of `path.go` validate, each
deprecated key). Run it again after a MediaMTX upgrade or a new case:

    python scripts/paths_files.py [--mediamtx EXE] [--refs DIR]

It writes nothing outside the data folder. The oracle is only run, never
copied: the shipped file and the examples are fixtures (MIT, third_party/README.md).
"""
import argparse
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "apps", "oxrtc", "tests", "data", "paths_files")
DEFAULT_EXE = "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe"
DEFAULT_REFS = "K:/LABS/CascadeProjects/refs/mediamtx"
KEPT = ("paths:", "pathDefaults:")

# The cases written by hand: (id, text). One idea each.
HAND = {}


def hand(name, text):
    HAND[name] = text


def file_name(name):
    """A file name that survives a case-insensitive disk: an uppercase letter is
    written `-` and its lowercase (`bool-tRuE` and `bool-true` are two files)."""
    out = []
    for c in name:
        if c.isascii() and c.isupper():
            out.append("-" + c.lower())
        elif c.isascii() and (c.isalnum() or c in "-_"):
            out.append(c)
        else:
            out.append("_")
    return "".join(out)


def path(body, name="a"):
    return "paths:\n  %s:\n%s" % (name, "".join("    %s\n" % line for line in body.splitlines()))


for word in ["yes", "Yes", "YES", "no", "off", "ON", "true", "True", "TRUE", "false", "tRuE", "y", "n", "1", "maybe", "\"true\"", "~", ""]:
    hand("bool-" + re.sub(r"\W", "_", word or "empty"), path("record: " + word))
hand("bool-list", path("record: [yes]"))
for text in ["1d", "1d2h", "-1d", "1.5d", "1500ms", "1h30m", "5 s", "1D", "\"0\"", "''", "10", "0", "1x", "-", "\"1.5s\"", "\".5s\"", "2us"]:
    hand("duration-" + re.sub(r"\W", "_", text), path("sourceOnDemandCloseAfter: " + text))
for text in ["50M", "3GB", "3gb", "1.5G", "5B", "5K", "5KiB", "5T", "100", "'100'", "10 M", "-5M", "5X", "''", "1e3M", "99999999999T", "' 5M '"]:
    hand("size-" + re.sub(r"\W", "_", text), path("recordMaxPartSize: " + text))
for text in ["3", "3.0", "0x10", "1.5", "\"3\"", "-1", "yes"]:
    hand("int-" + re.sub(r"\W", "_", text), path("maxReaders: " + text))
hand("uint-negative", path("rpiCameraWidth: -1"))
hand("float-ok", path("rpiCameraBrightness: 0.5"))
hand("float-string", path("rpiCameraBrightness: x"))
hand("string-number", path("source: 3"))
hand("string-bool", path("source: yes"))
hand("string-list", path("source: [a]"))
hand("scale-number", path("rtspScale: 2"))
hand("unknown-key", path("nosuchkey: 1"))
hand("unknown-key-typo", path("maxReader: 1"))
hand("unknown-defaults-key", "pathDefaults:\n  nosuch: 1\n")
hand("duplicate-key", "paths:\n  a:\n    record: yes\n    record: no\n")
hand("duplicate-name", "paths:\n  a:\n  a:\n")
hand("duplicate-defaults-key", "pathDefaults:\n  record: yes\n  record: no\n")
for name, text in [("paths-number", "paths: 3\n"), ("paths-list", "paths: []\n"), ("paths-seq", "paths:\n  - a\n"),
                   ("entry-number", "paths:\n  a: 3\n"), ("entry-list", "paths:\n  a: [1]\n"), ("defaults-number", "pathDefaults: 3\n"),
                   ("defaults-empty", "pathDefaults:\n"), ("paths-empty", "paths:\n"), ("entry-empty", "paths:\n  all_others:\n  cam1:\n")]:
    hand(name, text)
for name in ["cam1", "live/cam1", "a.b-c_d", "CAM", "x/y/z", "a b", "/a", "a/", "a/../b", "a/./b", "a//b", "\"\u00fc\"", "a:b", "all", "all_others", "'~^.*$'"]:
    hand("name-" + re.sub(r"\W", "_", name), "paths:\n  %s:\n" % name)
hand("aliases-all-others", "paths:\n  all:\n  all_others:\n")
hand("aliases-all-regex", "paths:\n  all:\n  '~^.*$':\n")
hand("aliases-others-regex", "paths:\n  all_others:\n  '~^.*$':\n")
hand("regex-plain", path("source: rtsp://h/$G1\nsourceOnDemand: yes", "'~^cam(\\d+)$'"))
hand("regex-static-no-ondemand", path("source: rtsp://h/x", "'~^a$'"))
hand("all-others-static-no-ondemand", path("source: rtsp://h/x", "all_others"))
hand("regex-always-available", path("alwaysAvailable: yes", "'~^a$'"))
hand("regex-run-on-init", path("runOnInit: x", "'~^a$'"))
hand("regex-publisher", path("overridePublisher: no", "'~^live/(.+)$'"))
hand("redirect-useless", path("sourceRedirect: /b"))
hand("redirect-needs-target", path("source: redirect"))
hand("redirect-ok", path("source: redirect\nsourceRedirect: /b"))
hand("redirect-url", path("source: redirect\nsourceRedirect: rtsp://h/b"))
hand("redirect-bad", path("source: redirect\nsourceRedirect: ftp://h/b"))
hand("on-demand-publisher", path("sourceOnDemand: yes"))
hand("run-on-demand-static", path("source: rtsp://h/x\nrunOnDemand: x"))
hand("run-on-demand-publisher", path("runOnDemand: x"))
hand("record-path-no-path", path("recordPath: ./rec/%Y"))
hand("record-path-no-time", path("recordPath: ./rec/%path"))
hand("record-path-seconds", path("recordPath: ./rec/%path/%s"))
hand("record-delete-lower", path("recordDeleteAfter: 30m"))
hand("record-delete-zero", path("recordDeleteAfter: 0s"))
hand("record-segment-long", path("recordSegmentDuration: 25h\nrecordDeleteAfter: 0s"))
hand("record-format-bad", path("recordFormat: mp4"))
hand("record-format-ts", path("recordFormat: mpegts"))
hand("source-bad", path("source: nonsense"))
hand("source-rtsp", path("source: rtsp://user:pw@h:554/x"))
hand("source-rtsp-user-only", path("source: rtsp://user@h/x"))
hand("source-rtsp-pass-only", path("source: rtsp://:pw@h/x"))
hand("source-rtsp-empty-pass", path("source: rtsp://user:@h/x"))
hand("source-rtsp-port-placeholder", path("source: rtsp://h:$G1/x"))
hand("source-rtsp-bad-port", path("source: rtsp://h:abc/x"))
hand("source-no-host", path("source: rtsp:///x"))
hand("source-udp", path("source: udp://127.0.0.1:5000"))
hand("source-udp-no-port", path("source: udp://127.0.0.1"))
hand("source-udp-rtp-no-sdp", path("source: udp+rtp://127.0.0.1:5000"))
hand("source-udp-rtp", path("source: udp+rtp://127.0.0.1:5000\nrtpSDP: v=0"))
hand("source-srt", path("source: srt://h:1?streamid=x"))
hand("source-moqt", path("source: moqt://h:4443/x"))
hand("source-whep", path("source: whep://h/x"))
hand("source-rpi", path("source: rpiCamera"))
hand("source-rtsp-http", path("source: rtsp+http://h/x"))
hand("source-redacted-user", path("source: rtsp://<redacted>:pw@h/x"))
hand("source-redacted-srt", path("source: srt://h:1?streamid=<redacted>"))
hand("srt-publish-short", path("srtPublishPassphrase: short"))
hand("srt-publish-ok", path("srtPublishPassphrase: 0123456789"))
hand("srt-publish-on-static", path("source: rtsp://h/x\nsrtPublishPassphrase: 0123456789"))
hand("srt-read-short", path("srtReadPassphrase: short"))
hand("passphrase-redacted", path("srtReadPassphrase: '<redacted>'"))
hand("whep-token-redacted", path("whepBearerToken: '<redacted>'"))
hand("forward-bad-scheme", path("forward:\n  - dest: ftp://h/x"))
hand("forward-empty", path("forward:\n  - destFingerprint: x"))
hand("forward-ok", path("forward:\n  - dest: rtmp://h/live/$MTX_PATH"))
hand("forward-unknown-field", path("forward:\n  - dest: rtmp://h/x\n    nosuch: 1"))
hand("forward-moq-bad", path("forward:\n  - dest: moqt://h/x\n    moqTransport: tcp"))
hand("forward-token-redacted", path("forward:\n  - dest: whip://h/x\n    whipBearerToken: '<redacted>'"))
hand("always-no-tracks", path("alwaysAvailable: yes"))
hand("always-tracks", path("alwaysAvailable: yes\nalwaysAvailableTracks:\n  - codec: H264"))
hand("always-g711", path("alwaysAvailable: yes\nalwaysAvailableTracks:\n  - codec: G711\n    sampleRate: 8000\n    channelCount: 1"))
hand("always-g711-rate", path("alwaysAvailable: yes\nalwaysAvailableTracks:\n  - codec: G711\n    sampleRate: 4000\n    channelCount: 1"))
hand("always-h264-rate", path("alwaysAvailable: yes\nalwaysAvailableTracks:\n  - codec: H264\n    sampleRate: 8000"))
hand("always-bad-codec", path("alwaysAvailable: yes\nalwaysAvailableTracks:\n  - codec: Nope"))
hand("always-with-ondemand", path("source: rtsp://h/x\nalwaysAvailable: yes\nsourceOnDemand: yes\nalwaysAvailableTracks:\n  - codec: H264"))
hand("always-absolute", path("alwaysAvailable: yes\nuseAbsoluteTimestamp: yes\nalwaysAvailableTracks:\n  - codec: H264"))
hand("networks-ok", path("publishIPs: [10.0.0.0/8, 127.0.0.1, '::1']"))
hand("networks-bad", path("publishIPs: [999.0.0.0/8]"))
hand("networks-scalar", path("publishIPs: 10.0.0.0/8"))
hand("credential-plain", path("publishUser: alice\npublishPass: s3cret"))
hand("credential-bad-chars", path("publishUser: 'not valid!?'"))
hand("credential-sha256", path("readUser: sha256:abc+/="))
hand("credential-sha256-bad", path("readPass: 'sha256:%%%'"))
hand("credential-redacted", path("publishPass: '<redacted>'"))
hand("rtsp-transport-bad", path("source: rtsp://h/x\nrtspTransport: sctp"))
hand("rtsp-transport-ok", path("source: rtsp://h/x\nrtspTransport: tcp"))
hand("rtsp-range-bad", path("source: rtsp://h/x\nrtspRangeType: utc"))
hand("rtsp-port-range", path("rtspUDPSourcePortRange: [1000, 2000]"))
hand("moq-transport-bad", path("moqTransport: tcp"))
hand("deprecated-run-on-ready", path("runOnReady: x\nrunOnReadyRestart: yes\nrunOnNotReady: y"))
hand("deprecated-playback", path("playback: yes"))
hand("deprecated-fallback", path("fallback: /b"))
hand("deprecated-fallback-bad", path("fallback: ftp://x"))
hand("deprecated-source-protocol", path("source: rtsp://h/x\nsourceProtocol: tcp"))
hand("deprecated-disable-override", path("disablePublisherOverride: yes"))
hand("deprecated-udp-buffers", path("rtspUDPReadBufferSize: 1000\nmpegtsUDPReadBufferSize: 1000\nrtpUDPReadBufferSize: 1000"))
hand("defaults-merge-record-path", "pathDefaults:\n  recordPath: ./rec/%Y\npaths:\n  a:\n")
hand("defaults-alone-bad-record-path", "pathDefaults:\n  recordPath: ./rec/%Y\n")
hand("defaults-ondemand-regex", "pathDefaults:\n  source: rtsp://h/x\n  sourceOnDemand: yes\npaths:\n  '~^a$':\n")
hand("proxy-example", "paths:\n  '~^(.+)$':\n    source: rtsp://other:8554/$G1\n    sourceOnDemand: yes\n")
hand("hooks-all", path("runOnInit: a\nrunOnInitRestart: yes\nrunOnDemand: b\nrunOnDemandRestart: no\nrunOnDemandStartTimeout: 5s\nrunOnDemandCloseAfter: 5s\nrunOnUnDemand: c\nrunOnAvailable: d\nrunOnAvailableRestart: yes\nrunOnUnavailable: e\nrunOnOnline: f\nrunOnOnlineRestart: no\nrunOnOffline: g\nrunOnRead: h\nrunOnReadRestart: no\nrunOnUnread: i\nrunOnRecordSegmentCreate: j\nrunOnRecordSegmentComplete: k"))


def sections(text):
    """The top-level sections of a YAML text: (key line, lines)."""
    out, current = [], None
    for line in text.splitlines():
        if line and not line[0].isspace() and not line.startswith(("#", "-")):
            current = [line]
            out.append(current)
        elif current is not None:
            current.append(line)
    return ["\n".join(s).rstrip() + "\n" for s in out if s[0].startswith(KEPT)]


def examples(refs):
    """The `paths:` sections of the shipped file and of every fenced block of the docs."""
    found = {}
    with open(os.path.join(refs, "mediamtx.yml"), encoding="utf-8") as f:
        shipped = sections(f.read())
    found["shipped-sections"] = "".join(shipped)
    docs = os.path.join(refs, "docs")
    n = 0
    for root, _, files in sorted(os.walk(docs)):
        for name in sorted(files):
            if not name.endswith(".md"):
                continue
            with open(os.path.join(root, name), encoding="utf-8") as f:
                text = f.read()
            for block in re.findall(r"```ya?ml\n(.*?)```", text, re.S):
                kept = sections(block)
                if kept and any(s.startswith("paths:") for s in kept):
                    n += 1
                    found["doc-%02d-%s" % (n, re.sub(r"\W", "_", name[:-3]))] = "".join(kept)
    return found


def verdict(exe, text):
    with tempfile.NamedTemporaryFile("w", suffix=".yml", delete=False, encoding="utf-8", newline="\n") as f:
        f.write(text)
        name = f.name
    try:
        r = subprocess.run([exe, "--validate-conf", name], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=60)
    finally:
        os.unlink(name)
    out = (r.stdout + r.stderr).strip().splitlines()
    if r.returncode == 0:
        return "ok", ""
    message = next((l for l in out if l.startswith("ERR: ")), out[-1] if out else "")
    message = message[5:] if message.startswith("ERR: ") else message
    return "refused", re.sub(r"\s+", " ", message.split(" | ")[0])[:300]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mediamtx", default=DEFAULT_EXE)
    ap.add_argument("--refs", default=DEFAULT_REFS)
    args = ap.parse_args()
    cases = {}
    for name, text in list(examples(args.refs).items()) + list(HAND.items()):
        key = file_name(name)
        if key in cases:
            sys.exit("two cases are the file %s" % key)
        cases[key] = text
    os.makedirs(OUT, exist_ok=True)
    for old in os.listdir(OUT):
        if old.endswith(".yml") or old == "expected.tsv":
            os.unlink(os.path.join(OUT, old))
    rows = []
    for name in sorted(cases):
        text = cases[name]
        with open(os.path.join(OUT, name + ".yml"), "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
        state, message = verdict(args.mediamtx, text)
        rows.append("%s\t%s\t%s" % (name, state, message))
    with open(os.path.join(OUT, "expected.tsv"), "w", encoding="utf-8", newline="\n") as f:
        f.write("# file\tMediaMTX 1.21.3 --validate-conf\tits message (scripts/paths_files.py)\n")
        f.write("\n".join(rows) + "\n")
    print("%d files, %d refused" % (len(rows), sum(1 for r in rows if "\trefused\t" in r)))


if __name__ == "__main__":
    sys.exit(main())
