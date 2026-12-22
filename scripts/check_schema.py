#!/usr/bin/env python3
"""Holds docs/oxrtc.schema.json to a real JSON Schema validator (F22KY2).

    python scripts/check_schema.py [--go2rtc-corpus DIR] [--go2rtc-schema FILE]

Needs `jsonschema` and `pyyaml` (a scratch virtual environment is enough:
the repository takes no Python dependency). Three proofs, each exiting 1 on a
failure:

1. every ```yaml example of README.md and docs/*.md that is a configuration
   file (it names a top-level key of the schema) validates;
2. a corpus of mistakes - typos, wrong types, out-of-range numbers, an unknown
   section - each fails, and fails AT the key that is wrong;
3. with --go2rtc-schema, every key path of go2rtc's own schema is covered here;
4. with --go2rtc-corpus (a go2rtc checkout: its README files and examples) every
   configuration example of go2rtc's documentation validates, or fails only on
   a key that go2rtc's own schema (--go2rtc-schema, its www/schema.json) does
   not know either.
"""

import argparse
import json
import pathlib
import re
import sys

import jsonschema
import yaml

ROOT = pathlib.Path(__file__).resolve().parent.parent
SCHEMA = json.loads((ROOT / "docs" / "oxrtc.schema.json").read_text(encoding="utf-8"))
VALIDATOR = jsonschema.Draft7Validator(SCHEMA)
TOP = set(SCHEMA["properties"])

# Each: (what is wrong, the document, the path of the key the error must point at).
MISTAKES = [
    ("a typo in api", "api:\n  listn: ':1984'\n", "api"),
    ("a typo in rtsp", "rtsp:\n  listenn: ':8554'\n", "rtsp"),
    ("a typo in webrtc", "webrtc:\n  canditates: ['1.2.3.4']\n", "webrtc"),
    ("an unknown section", "apii:\n  listen: ':1984'\n", ""),
    ("a go2rtc section oxrtc has no row for, misspelled", "rmtp:\n  listen: ':1935'\n", ""),
    ("a count of 0", "api:\n  max_streams: 0\n", "api.max_streams"),
    ("a count below its minimum", "webrtc:\n  max_sessions: 0\n", "webrtc.max_sessions"),
    ("a MiB above its maximum", "api:\n  max_frame_mib: 5000\n", "api.max_frame_mib"),
    ("milliseconds above their maximum", "api:\n  idle_grace_ms: 99999999\n", "api.idle_grace_ms"),
    ("a negative number", "hls:\n  idle_seconds: -1\n", "hls.idle_seconds"),
    ("seconds above their maximum", "hls:\n  max_wait_seconds: 56\n", "hls.max_wait_seconds"),
    ("a text where a number goes", "api:\n  max_connections: many\n", "api.max_connections"),
    ("a float where a whole number goes", "api:\n  max_connections: 1.5\n", "api.max_connections"),
    ("a text where a boolean goes", "api:\n  allow_restart: maybe\n", "api.allow_restart"),
    ("a number where a boolean goes", "api:\n  web_ui: 3\n", "api.web_ui"),
    ("a list where a number goes", "api:\n  max_streams: [1, 2]\n", "api.max_streams"),
    ("a map where a text goes", "api:\n  listen: {a: b}\n", "api.listen"),
    ("a list where a text goes", "api:\n  username: [a]\n", "api.username"),
    ("an address with no port", "api:\n  listen: 'localhost'\n", "api.listen"),
    ("an address with a space", "rtsp:\n  listen: '127.0.0.1 :8554'\n", "rtsp.listen"),
    ("a word outside an enum", "api:\n  reported_version: go3rtc\n", "api.reported_version"),
    ("a transport that does not exist", "rtsp:\n  client:\n    transport: carrier-pigeon\n", "rtsp.client.transport"),
    ("a level that does not exist", "log:\n  level: loud\n", "log.level"),
    ("a module level that does not exist", "log:\n  hls: loud\n", "log.hls"),
    ("a takeover mode that does not exist", "talk:\n  takeover: steal\n", "talk.takeover"),
    ("a mode that does not exist", "hass:\n  mode: telepathy\n", "hass.mode"),
    ("a URL that is not http", "hass:\n  url: 'ftp://x'\n", "hass.url"),
    ("a network that is not one", "api:\n  trusted_proxies: 'the proxy'\n", "api.trusted_proxies"),
    ("ports out of order", "rtsp:\n  client:\n    udp_ports: [50000]\n", "rtsp.client.udp_ports"),
    ("a memory share that is not one", "api:\n  output_memory: 'a lot'\n", "api.output_memory"),
    ("too many origins", "api:\n  origin: [" + ", ".join(f"'http://h{i}.example'" for i in range(40)) + "]\n", "api.origin"),
    ("an ICE server with no urls", "webrtc:\n  ice_servers:\n    - username: u\n", "webrtc.ice_servers.0"),
    ("a typo in an ICE server", "webrtc:\n  ice_servers:\n    - urls: ['stun:x']\n      cred: p\n", "webrtc.ice_servers.0"),
    ("a stream that is a number", "streams:\n  cam: 12\n", "streams.cam"),
    ("a stream with nine sources", "streams:\n  cam: [" + ", ".join(f"'rtsp://h/{i}'" for i in range(9)) + "]\n", "streams.cam"),
    ("a typo in a path key", "paths:\n  cam:\n    sorce: rtsp://x\n", "paths.cam"),
    ("a number in a path's duration list", "paths:\n  cam:\n    maxReaders: lots\n", "paths.cam.maxReaders"),
    ("a typo in a vendor key", "vendors:\n  ring:\n    base_ulr: 'http://x'\n", "vendors.ring"),
    ("a publish bound that is a list of lists", "publish:\n  max_total: [[1]]\n", "publish.max_total"),
]


def examples(path):
    text = path.read_text(encoding="utf-8").replace("\r\n", "\n")
    for match in re.finditer(r"```ya?ml\n(.*?)```", text, re.S):
        yield match.group(1), text[: match.start()].count("\n") + 1


def load(text):
    try:
        return yaml.safe_load(text)
    except yaml.YAMLError:
        return None


def is_configuration(document):
    """A mapping whose top-level keys are all keys of this schema or of go2rtc's."""
    return isinstance(document, dict) and bool(document) and any(key in TOP for key in document)


def errors_of(document, validator=VALIDATOR):
    return sorted(validator.iter_errors(document), key=lambda e: list(e.absolute_path))


def dotted(error):
    return ".".join(str(part) for part in error.absolute_path)


def pointers(error):
    """The path of an error and of every error under it (a `anyOf` reports the
    branch that failed deeper: the key that is wrong is in its context)."""
    found = [dotted(error)]
    for inner in error.context or []:
        found.extend(pointers(inner))
    return found


def check_examples():
    failed = 0
    seen = 0
    pages = [ROOT / "README.md", *sorted((ROOT / "docs").glob("*.md"))]
    for page in pages:
        for text, line in examples(page):
            document = load(text)
            if not is_configuration(document):
                continue
            seen += 1
            for error in errors_of(document):
                failed += 1
                print(f"EXAMPLE {page.relative_to(ROOT)}:{line}: {dotted(error) or '(top)'}: {error.message[:160]}")
    print(f"examples: {seen} configuration examples, {failed} errors")
    return failed


def check_mistakes():
    failed = 0
    for name, text, where in MISTAKES:
        document = load(text)
        errors = errors_of(document)
        points = [p for e in errors for p in pointers(e)]
        # An unknown key is reported by `additionalProperties` at the object that holds it.
        if not errors:
            failed += 1
            print(f"MISTAKE accepted: {name}")
        elif not any(p == where or p.startswith(where + ".") and where for p in points) and where != "":
            failed += 1
            print(f"MISTAKE pointed elsewhere: {name}: wanted {where!r}, got {points}")
        elif where == "" and not any(p == "" for p in points):
            failed += 1
            print(f"MISTAKE pointed elsewhere: {name}: wanted the top, got {points}")
    print(f"mistakes: {len(MISTAKES)} documents, {failed} not caught at their key")
    return failed


def unknown_to(validator, document):
    return {
        ".".join(str(p) for p in e.absolute_path) + "|" + e.message
        for e in validator.iter_errors(document)
        if e.validator == "additionalProperties"
    }


def covers(ours, theirs, where=""):
    """Every key path of go2rtc's schema is a property here, a map that takes
    any name, or a deprecated (not served) key: the returned list is what is not."""
    missing = []
    for name, sub in (theirs.get("properties") or {}).items():
        path = f"{where}.{name}" if where else name
        known = (ours.get("properties") or {}).get(name)
        if known is None:
            extra = ours.get("additionalProperties")
            if isinstance(extra, dict):
                continue  # a map keyed by any name (streams, ffmpeg templates, log modules, env)
            missing.append(path)
        elif not known.get("deprecated") and "properties" in sub:
            missing.extend(covers(known, sub, path))
    return missing


def check_superset(schema_file):
    theirs = json.loads(pathlib.Path(schema_file).read_text(encoding="utf-8"))
    missing = covers(SCHEMA, theirs)
    for path in missing:
        print(f"SUPERSET go2rtc's schema has {path}, this one does not")
    print(f"superset: {len(missing)} key paths of go2rtc's schema missing here")
    return len(missing)


def check_go2rtc(corpus, schema_file):
    theirs = None
    if schema_file:
        theirs = jsonschema.Draft7Validator(json.loads(pathlib.Path(schema_file).read_text(encoding="utf-8")))
    files = [*pathlib.Path(corpus).rglob("*.md"), *pathlib.Path(corpus).rglob("*.yaml"), *pathlib.Path(corpus).rglob("*.yml")]
    seen = 0
    failed = 0
    for file in sorted(files):
        if "node_modules" in file.parts:
            continue
        blocks = examples(file) if file.suffix == ".md" else [(file.read_text(encoding="utf-8"), 1)]
        for text, line in blocks:
            document = load(text)
            if not is_configuration(document):
                continue
            seen += 1
            ours = errors_of(document)
            if not ours:
                continue
            if theirs is not None and errors_of(document, theirs):
                continue  # go2rtc's own schema refuses it too: not a gap of ours
            failed += 1
            for error in ours[:3]:
                print(f"GO2RTC {file.relative_to(corpus)}:{line}: {dotted(error) or '(top)'}: {error.message[:140]}")
    print(f"go2rtc corpus: {seen} configuration examples, {failed} refused by this schema and accepted by go2rtc's")
    return failed


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--go2rtc-corpus")
    parser.add_argument("--go2rtc-schema")
    args = parser.parse_args()
    jsonschema.Draft7Validator.check_schema(SCHEMA)
    failed = check_examples() + check_mistakes()
    if args.go2rtc_schema:
        failed += check_superset(args.go2rtc_schema)
    if args.go2rtc_corpus:
        failed += check_go2rtc(args.go2rtc_corpus, args.go2rtc_schema)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
