# Fixtures

`mediamtx-1.21.3/` holds pages MediaMTX 1.21.3 itself wrote at `/metrics`,
recorded by `record_mediamtx.py` (run it with a Python 3 that can launch
`mediamtx.exe` and FFmpeg; every port is chosen free, only the processes it
starts are stopped): FFmpeg publishes a test pattern with sound over RTSP and
four FFmpeg readers take it over RTSP, RTMP, SRT and HLS. `scrape-empty*.txt`
were taken before any session, `scrape-full.txt` with all of them,
`scrape-q-*.txt` with the query their name says, `headers.txt` is the
response head (`Content-Type: text/plain; charset=utf-8`, chunked, no
compression, even to a client sending `Accept-Encoding: gzip`).

They are facts about the reference, not code: `tests/compat_fixture.rs` reads
each page back and renders it again.
