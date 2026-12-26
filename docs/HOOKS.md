# Web hooks

oxrtc tells other programs what happens to its streams by sending them web
requests: a camera went down, a viewer started reading, a recording segment
was completed. This page is the contract. It is written first and grows with
the code (F23): the sections below are the ones that exist today, and each one
says what is built and what is not.

State of the work: the event catalogue and the envelope (the types in
`crates/hooks`) exist; the configuration (`hooks:` in the file), the delivery
engine, the transport and the wiring in the binary do not yet. Nothing here is
sent by a running oxrtc today.

No hook ever runs a command. MediaMTX's `runOn*` keys are commands (one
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
  addresses; its camelCase names (`runOnRead`) are the same keys. A value that
  is a command is refused naming the key and the first word, and the two gate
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
