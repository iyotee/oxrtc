# paths_diff - MediaMTX 1.21.3 as the oracle for oxrtc's paths

The differential rig of plan N-PATHS-REGEX (step PE1). MediaMTX's unit of configuration is the path: a name, or a
`~regular expression` that configures every name it matches, with `$G1`, `$MTX_PATH` and `$MTX_QUERY` in the source.
oxrtc takes the same files and gives the same answers, and this rig is how that is proven rather than believed: MediaMTX
runs every case once, what it did is committed as a golden, and oxrtc is held to the goldens.

CI never needs MediaMTX. The goldens are committed in `apps/oxrtc/tests/data/paths_golden/` and
`apps/oxrtc/tests/paths_golden.rs` holds them to their shape (and, from the step that lands the parser, replays them
against oxrtc's parser and table). The recorder and the unit tests are run by hand.

## What a case is

One YAML entry in `cases/*.yaml` (the format is the docstring of `model.py`):

```yaml
- id: cap-g-basic                 # the golden's file name
  facts: [M7]                     # the plan's measured facts it pins (section 2 of the plan)
  note: "$G1 is the first group of the matching pattern."
  paths:                          # the gateway's paths: section; {camera} is the camera server's host:port
    '~^cam(\d+)$': {source: "rtsp://{camera}/camera/$G1", sourceOnDemand: true}
  names: [cam1, cam2]             # each asked with an RTSP DESCRIBE (and PLAY with `play: true`)
  actions: [...]                  # hold, release, read, publish, wait, alive, paths, reload, api
  differs:                        # oxrtc's expected differences: where, decision, why
```

The files: `selection.yaml` (which entry a name selects, aliases, slash and case forms, name lengths), `captures.yaml`
(`$G`, `$MTX_PATH`, `$MTX_QUERY`), `validation.yaml` (the file's verdict and its words, no gateway started),
`lifecycle.yaml` (on demand, a path never forgotten, `maxReaders`, reload), `publish.yaml` (redirect, fallback,
publishers) and `api.yaml` (the paths part of the control API).

## What a golden holds

For each case: the server's version, the case's own sections as a file (`file`, what a replay parses), `validate`
(accepted, or refused with MediaMTX's words) and, when the file is accepted and the case asks:

| Key | What |
|---|---|
| `names.<name>.outcome` | the reader's class (`plays`, `described`, `refused`, `redirect`, `timeout`, `closed`) and the server's status, `Location` included |
| `names.<name>.conf_name` | the entry the name selected (`confName` of `/v3/paths/get` after the DESCRIBE) |
| `names.<name>.captures` | what the camera server was asked (`DESCRIBE /camera/1?token=abc`), read from its debug log |
| `names.<name>.log` | what the server said: errors, warnings and why a connection was closed |
| `actions.N` | the result of an action: outcomes, who is still alive after a reload, the `/v3/paths/list` rows |

Nothing that changes between runs is kept: no port (masked as `127.0.0.1:*`), no time, no session id, no byte count.
A name that needs the camera's port is written `cam{camera_port}` and recorded under that text.

## Recording

    python -I scripts/paths_diff/record.py [--mediamtx EXE] [--only ID ...] [--check]

Through `bash K:/LABS/CascadeProjects/oxrtc-lanes/lane-run.sh <lane> python -I scripts/paths_diff/record.py` on the
shared PC: FFmpeg and a dozen servers are heavy next to a measured bench run. `--check` records to a temporary folder
and fails when a golden on disk differs (after a MediaMTX upgrade, or a change to a case).

The rig starts a camera server (a second MediaMTX publishing `scripts/smoke_camera.h264` by FFmpeg, copied, no
encoding) and, for each case, one gateway in front of it. Every listener is on `127.0.0.1` and on a port probed free
(never the reserved ones of `bench/common.py`), every protocol it does not read is off, a configuration is only ever
written to a temporary file and renamed (a watched file rewritten in place made MediaMTX reload defaults and rebind its
default ports for 100 ms), and every process is stopped through the handle that started it - never by name: the owner's
NVR runs on the same machine.

## Comparing oxrtc

    python -I scripts/paths_diff/diff.py --oxrtc target/release/oxrtc [--only ID ...]

Runs oxrtc's own dry run (`--validate-conf`) on each case's file and diffs the verdict and its words with the golden.
A difference a case explains - `differs: [{where, decision, why}]`, `where` a dotted path such as `validate.message` -
is listed with its decision number; an unexplained one fails the run, and so does an excuse that explains nothing.
`--live` (names and actions against a running oxrtc) waits for the paths engine and the paths API.

## Tests

    python -I -m unittest discover -s scripts/paths_diff/tests

Case loading and its refusals, the diff, the log masking, the RTSP client on a loopback socket, the runner on a fake
target, and the goldens' contract (one per case, no port or time in them). They need PyYAML and psutil, so CI's
standard-library-only `scripts/tests` job does not run them.

## Adding a case

Write it in the file of its family, run `record.py --only <id>`, read the golden (the words are the oracle's, not
yours), commit both. A MediaMTX behaviour that is a defect there (the paths it never forgets, M6) is still the golden:
the case says what MediaMTX does, and the oxrtc decision that does better is the `differs` entry beside it.
