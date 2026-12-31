# Web hooks

oxrtc tells other programs what happens to its streams by sending them web
requests: a camera went down, a viewer started reading, a recording segment
was completed. This page is the contract. It is written first and grows with
the code (F23): the sections below are the ones that exist today, and each one
says what is built and what is not.

State of the work: the event catalogue and the envelope, the configuration
(`hooks:` in the file) and the delivery engine with its transport (`crates/hooks`,
`oxrtc-http-client`'s `HttpCaller`) exist and are tested over real sockets. The
wiring in the binary (HKA4) and the core's emission of the lifecycle events do
not yet: nothing here is sent by a running oxrtc today.

No hook ever runs a command (a MediaMTX `curl` or `wget` line is translated
into the request it describes, "MediaMTX's command lines" below). MediaMTX's `runOn*` keys are commands (one
process per event, no timeout, no retry, settable through its API by anyone
who holds it); go2rtc has none. oxrtc's hooks are web requests, configured in
the file only (D127 in `DECISIONS.md`).

## Events

Each event has a stable name, a stream (or none) and a `data` object. A name
is never renamed, only added. "MediaMTX" is the hook the event replaces,
measured on MediaMTX 1.21.3. "Fired by" is the code that emits it; an event
nobody fires yet is still in the catalogue, so a rule can list it and the hook
works the day its lane lands.

| Event | MediaMTX | Fired when | Fired by |
|---|---|---|---|
| `server.started` | (none) | the listeners are up (`restart` is true after `POST /api/restart`) | the binary |
| `server.stopping` | (none) | shutdown begins, before the listeners close | the binary |
| `server.keepalive` | (none) | every `hooks.keepalive_seconds` (off by default) | the hooks engine |
| `stream.created` | `runOnInit` | a stream name exists (the file, the API) | the core |
| `stream.replaced` | (none) | a stream's sources were replaced | the core |
| `stream.removed` | (none) | a stream was removed | the core |
| `stream.available` | `runOnAvailable` | the stream's first running source with tracks | the core |
| `stream.unavailable` | `runOnUnavailable` | no source is running any more | the core |
| `stream.online` | `runOnOnline` | a live source is up | the core |
| `stream.offline` | `runOnOffline` | no live source any more | the core |
| `stream.demand` | `runOnDemand` | the stream's demand went from 0 to 1 | the core |
| `stream.undemand` | `runOnUnDemand` | the demand is back to 0 and stayed there | the core |
| `stream.unwatched` | (none) | no reader for `hooks.unwatched_seconds` | the hooks engine |
| `source.state` | (none) | a source's state changed | the core |
| `source.failed` | (none) | `hooks.source_failed_after` failures in a row | the hooks engine |
| `source.recovered` | (none) | the first running state after them | the hooks engine |
| `reader.started` | `runOnRead` | a consumer of a reading kind started | the observatory |
| `reader.stopped` | `runOnUnread` | it ended | the observatory |
| `publisher.started` | (none) | a session publishing into a stream opened | the observatory |
| `publisher.stopped` | (none) | it closed | the observatory |
| `connection.opened` | `runOnConnect` | a connection of an RTSP, RTSPS, RTMP, RTMPS or SRT server opened | the observatory |
| `connection.closed` | `runOnDisconnect` | it closed | the observatory |
| `record.segment.created` | `runOnRecordSegmentCreate` | a recording segment was created | the recorder |
| `record.segment.completed` | `runOnRecordSegmentComplete` | it was completed | the recorder |
| `record.started` | (none) | a recording started | the recorder |
| `record.stopped` | (none) | it stopped | the recorder |
| `record.hole` | (none) | a hole in a recording | the recorder |
| `record.disk_low` | (none) | the recording disk is nearly full | the recorder |
| `record.error` | (none) | a recording error | the recorder |
| `talk.started` | (none) | two-way audio started | two-way audio |
| `talk.stopped` | (none) | it stopped | two-way audio |
| `onvif.event` | (none) | a camera's ONVIF event | ONVIF |
| `auth.failed` | (none) | authentication failures from one address, one event per address per minute | authentication |
| `auth.banned` | (none) | an address was banned | authentication |
| `limit.refused` | (none) | a listener refused connections, one event per minute | the limits |
| `config.applied` | (none) | a configuration was applied (names of the keys only) | configuration |
| `external.<name>` | (none) | `POST /api/events`; `<name>` is 1 to 64 of `a-z`, `0-9`, `_`, `-` | the API |

### Demand: `stream.demand` and `stream.undemand`

The core counts the consumers of a stream across its sources (a reader, a
preload). `stream.demand` (`data` is empty) is sent when the count goes from 0
to 1, before a gate wakes the camera; `stream.undemand` is sent once the count
stayed at 0 for the stream's close-after time (`hooks.gates.<n>.close_after`,
else the sources' idle grace), before the sources stop. `data.reason` says why:
`idle` (the time ran out), `timeout` (a reader of a gated stream gave up waiting
for its tracks: sent at once, as MediaMTX sends `runOnUnDemand` at its start
timeout; the camera stays awake until the close-after time) or `closed` (the
stream was removed). A reader back inside the time cancels the `undemand` and
sends no second `demand`; the first reader after a `timeout` or an `idle` sends
one. Unlike MediaMTX, every stream has them, not only an on-demand publisher.

MediaMTX has thirteen hook keys (`runOnReady` and `runOnNotReady` are
deprecated spellings of `runOnAvailable` and `runOnUnavailable`); every one
has an event above, and 24 events have no MediaMTX hook at all.

## Envelope

JSON, always UTF-8:

```json
{
  "id": "0f3a9c1e7b2d4a58a6c1e0d9b8f7a6c5",
  "type": "reader.started",
  "time": "2026-12-14T08:30:00.123Z",
  "seq": 42,
  "server": { "name": "oxrtc", "version": "0.3.0", "boot_id": "9d1c0a7e5b3f2468" },
  "stream": "camera1",
  "data": {}
}
```

- `id`: 32 hex digits from the operating system's random source, the same on
  every retry: the receiver's idempotency key.
- `seq`: per process, from 1, never repeated; `boot_id` says which run.
- `data` holds at most 16 KiB. A bigger one has its biggest values replaced by
  `null` until it fits, and the envelope then carries `"data_truncated": true`.
- `data` never holds a credential: no password, no token, no source URL with
  its userinfo, no query value of a credential-looking key. (MediaMTX hands
  the raw query to a command's environment; oxrtc does not.)

## MediaMTX's hooks, one by one

`crates/hooks/src/mediamtx.rs` holds the table the migration and the template
engine read: the hook, its event, the variables MediaMTX gives it (all path
hooks also have `MTX_PATH`, `RTSP_PORT` and `G1`...), and the type strings
(`rtspSession`, `rtmpConn`, `hlsSession`...) a reader, a source or a connection
has. HLS, WebRTC and MoQ have no connection event in MediaMTX either.


## MediaMTX's command lines

A `hooks.streams.<name>.on_*` value may be the line MediaMTX's file holds,
`curl http://host/hook?path=$MTX_PATH&type=$MTX_READER_TYPE`. It is read as
MediaMTX 1.21.3 reads it (`shellquote.Split`, then `os.Expand` in every word:
`&`, `|` and `;` inside a word are ordinary characters) and sent as the
request that line describes, by the delivery engine: no program is started.

| Carried over | |
|---|---|
| program | `curl` or `wget`, with or without a path and `.exe` |
| method | `-X`, `--request`, `--method`: `POST`, `PUT`, `PATCH`, `GET`; `POST` with data, else `GET` |
| address | one, `http` or `https` (`http://` added when none is written), the `#fragment` cut |
| headers | `-H`, `--header`; a value that is exactly `$NAME` becomes `headers_env` |
| data | `-d`, `--data`, `--data-ascii`, `--data-binary`, `--data-raw`, `--json`, `--post-data`, `--body-data` |
| time and retries | `-m`, `--max-time`, `--connect-timeout`, `-T`, `--timeout`, `--retry`, `-t`, `--tries`, held to the ranges of `timeout_ms` and `retries` |
| ignored | what only changes the output: `-s`, `-S`, `-f`, `-v`, `-q`, `-4`, `-o /dev/null`, `-O -`, the user agent |

Everything else is refused when the file is loaded, with the reason and never
an argument: a pipe, a redirect, `&&`, a substitution; `-k`, `-u`, `-L`, a
proxy, a file read or written; `$NAME` of the process environment outside a
whole header value (`${NAME}` is filled by the configuration loader); any
other program. The variables `$MTX_*`, `$RTSP_PORT` and `$G1`... stay as the
template spellings above.

Where the request differs from the program's: `oxrtc` adds the `webhook-*`
headers and its own `User-Agent`; a value put in an address is percent-encoded
(`a/b` is `a%2Fb`, the same query value once decoded); `curl -g`'s literal `{`
in a path is encoded `%7B`; a failed delivery is retried (`curl` alone does
not). The library function is `oxrtc_hooks::translate::translate_command`,
which also answers for the `*Restart`, `runOnDemandStartTimeout` and
`runOnDemandCloseAfter` keys. The `paths:` section's own `runOn*` keys are read
and not acted on yet.

## Delivery

Each endpoint has its own queue and task (D231). What a receiver can rely on:

- **At least once.** One event costs at most `retries + 1` attempts (default 4
  retries: 0.5 s, 1 s, 2 s, 4 s, each plus or minus 25 %, capped at
  `retry_max_ms`). Every attempt carries the same `id` (also `webhook-id`) and
  `X-Oxrtc-Attempt: n`; a receiver that keeps the ids it has seen has exactly
  once.
- **What is retried.** A 2xx is delivered. 408, 425, 429 (`Retry-After`, in
  seconds or as an HTTP date, honoured up to `retry_max_ms`) and every 5xx are
  retried, as are a refused connection, a reset, a TLS failure and a timeout.
  Any other 4xx is final. A redirect is final too and is never followed.
- **Order.** The events of one stream reach one endpoint in order: the head is
  retried while the events behind it wait. Different streams go in parallel, up
  to `concurrency` per endpoint and `hooks.max_in_flight` in all. `ordered:
  false` lifts the order.
- **No receiver takes another's slots.** When the endpoints' `concurrency` adds
  up to more than `max_in_flight`, each gets a share at start (one that asks for
  less than an equal share keeps what it asks, the rest is split): receivers
  that hang hold their own requests only. With more endpoints than
  `max_in_flight` that cannot be given (a start warning says so).
- **Bounds.** The queue holds `queue` events (256); when it is full the oldest
  waiting event is dropped (`on_full: drop_oldest`) or the new one
  (`drop_new`). An event older than `retry_window_seconds` when its turn comes
  is dropped as expired. A token bucket (`rate_per_second`, a burst of twice
  that) bounds how fast events are accepted. Every drop is counted by reason:
  `full`, `expired`, `shutdown`, `rate`, `flushed`.
- **A failing receiver.** Five failures in a row make the endpoint *suspect*:
  one request at a time, spaced 1 s doubling to 60 s, until one succeeds. Events
  keep queueing (and expiring). Every transition is counted; the log says
  "failing" at most once a minute per endpoint (a receiver that flaps opens the
  breaker every few seconds) and "answers again" for an outage it reported.
- **A batch** (`batch:`) is one request holding a JSON array of envelopes, sent
  when `max` events are ready or the oldest has waited `wait_ms`. It is signed
  under a fresh `webhook-id` (`batch_<hex>`); the ids inside are the events'.
  `X-Oxrtc-Event` is `batch`.
- **The signature.** With `secret_env` set, a request carries the Standard
  Webhooks headers: `webhook-id`, `webhook-timestamp` (seconds) and
  `webhook-signature: v1,<base64 HMAC-SHA256 of "id.timestamp.body">`, one
  signature per secret (two during a rotation). Checking the timestamp is the
  receiver's job: it is what stops a replay. Without a secret there are no
  signature headers.
- **The answer.** At most 64 KiB of it is read; a longer one is cut and its
  connection closed. The first 1 KiB is kept for the delivery log (200 per
  endpoint) after anything that looks like a secret, an echoed piece of the
  request's own address and every control character is removed.
- **What the engine makes itself.** `server.keepalive` (every
  `hooks.keepalive_seconds`), `stream.unwatched` (no reader for
  `hooks.unwatched_seconds`), `source.failed` (`hooks.source_failed_after`
  failures in a row: a `source.state` event with `data.state` `retrying` and
  `data.attempt`, or `failed`) and `source.recovered`.
- **Shutdown.** The queues have `hooks.shutdown_flush_ms` to empty (a partial
  batch goes at once); the rest is dropped and counted as `shutdown`. Nothing is
  written to disk.
- **Variables.** Besides the event's own fields, a template variable takes the
  `data` field of the same name (`reader_type`, `source_id`, `query`...); one
  the event does not carry is empty.

## Configuration

The `hooks:` section is documented key by key in `docs/CONFIGURATION.md`
("`hooks:` - web hooks"); the registry holds each row and the tests hold the
page to the parser. In short:

- `hooks.endpoints.<name>` is a place events go to: an address (a secret: the
  log, the API and an error show its scheme, host and port only), the events
  and the streams it is about, a body (`json`, `form`, `none` or a template),
  headers (credentials from the environment, never the file), the signing
  secret (`secret_env`, the next one during a rotation) and the bounds of the
  delivery (timeouts, retries, concurrency, queue, rate, batch, TLS).
- `hooks.streams.<stream>.on_read` and the others are MediaMTX's hooks as web
  addresses or MediaMTX's `curl` and `wget` lines; its camelCase names
  (`runOnRead`) are the same keys. Another command is refused naming the key
  and the first word, and the two gate
  hooks (`on_demand`, `on_undemand`) are not notifications.
- Streams are selected by an exact name, a `*` glob or a `~expression` (the
  paths programme's linear-time engine, 256 bytes at most), and events by their
  catalogue name or a glob (`reader.*`). A name no event has is refused.
- A template names a variable as `{stream}` or MediaMTX's `$MTX_PATH`; in an
  address the value is percent-encoded and the scheme, host and port cannot
  hold one, in a header a control character is a space, in JSON a value is
  escaped, in a form it is form-encoded.
- The API cannot change the section: a `PUT`, `POST` or `PATCH` on
  `/api/config` that touches it answers `403`.
