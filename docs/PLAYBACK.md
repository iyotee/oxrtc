# Recordings and playback

MediaMTX 1.21.3's own feature, byte for byte where this page says so: a
stream's video and audio written to disk in fragments, and read back over
HTTP. go2rtc 1.9.15 records nothing (an operator who wants to keeps it with an
external FFmpeg process, `servers/ffmpeg_seg.py` in the bench). This page is a
skeleton, filled in as each step of F19 (`docs/ROADMAP.md`) lands; the routes
it already describes are in [API.md](API.md), the keys that bound them in
[CONFIGURATION.md](CONFIGURATION.md#playback---recordings-over-http-f19).

## What is built so far (F19P1)

The HTTP surface: `GET /api/recordings/list` and `GET /api/recordings/get`,
served under `api.listen` and again on `playback.listen` for MediaMTX's own
clients, with its query parsing (`path`/`src`, `start`, `end`, `duration`,
`format`, `filename`, `limit`, `offset`), MediaMTX's exact error texts and
statuses, and the bounds of `playback.*`. What answers a request is a
[`Catalog`](../crates/playback/src/catalog.rs) trait, not yet a store: every
request answers MediaMTX's own `no recording segments found` until F19P2
wires one over the on-disk format F19S writes.

## What is built since (F19P2, the routes of the whole server)

`GET /api/recordings` (the streams that have recordings, MediaMTX's
`/v3/recordings/list` with oxrtc's `recording`, `bytes`, `first`, `last`,
`segmentCount`; `page` and `itemsPerPage` as the paths list) and `GET
/api/recordings/segments` (a stream's files, MediaMTX's `/v3/recordings/get`;
`limit`/`offset` and a `Link` header) answer from two new methods of the
`Catalog` trait, `streams` and `segments`, held by a test over an in-memory
catalog. The catalog over the store (`oxrtc-recstore`'s `Store`, F19S3) is
not written yet: until it is, the binary's catalog is `NoRecordings` and
these routes answer an empty list.

## What is not built yet

| Step | What it adds |
|---|---|
| F19S (`crates/recstore`, `crates/mp4`, `crates/mpegts`) | the on-disk format itself (identical to MediaMTX's, so each reads the other's tree) and the store that lists and opens it |
| F19W (`crates/record`) | the recorder: `record:` config, `Manager::reconcile`, codec coverage |
| F19P2 (the catalog) | `oxrtc-playback::Catalog` over the store (waits for F19S3's `Store`): the routes above and `/list` answer real files |
| F19P3, F19P4 | `get` in fMP4 (seek, concatenate) and in progressive MP4 (ranges, `mp4=flac`) |
| F19P5, F19P6 | MPEG-TS playback; HLS VOD of a range |
| F19P7 | stills (`frame.jpeg` over a recording), downloads, deletion and `keep` |
| F19P8 | the limits above, proven against a hostile client and a hostile store |
| F19B3 | the web interface's Recordings page |

Until F19S and F19P2 land there is nothing to record or to list: this page
names no example a request could run, so as not to describe a server that is
not there yet (`docs/CONFIGURATION.md`'s page is held to the parser by its own
test; this one is not, being a skeleton).

## Where this is better than go2rtc and MediaMTX, once built

- go2rtc has no recorder and no playback server at all: an operator records
  with an external FFmpeg process today (`bench/servers/ffmpeg_seg.py`), which
  keeps no index and answers no `list`.
- MediaMTX's own HLS is live only; F19P6 serves HLS of a recorded range, which
  neither go2rtc nor MediaMTX does.
- MediaMTX's playback server has no stills, no download helper beyond the raw
  file, and no `keep` sidecar; F19P7 adds all three.

See `docs/PARITY.md`'s "Playback" row once F19B6 fills it with the measured
rest.
