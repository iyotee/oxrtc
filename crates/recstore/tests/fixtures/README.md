# Recordings written by MediaMTX 1.21.3

`rec/<stream>/` holds what MediaMTX 1.21.3 itself recorded on Windows 11, on
2026-12-08, in a zone one hour east of UTC. FFmpeg 8.0.1 published three
streams to it over RTSP for 5 seconds: `testsrc2` at 128x96 and 5 frames a
second, and a 440 Hz sine.

| Stream | Video | Audio | `recordFormat` |
|---|---|---|---|
| `h264aac` | H.264 (`libx264`, GOP 10, 30 kb/s) | AAC 16 kHz mono | `fmp4` |
| `mjpegg711` | M-JPEG (`-q:v 24 -huffman default`) | G.711 A-law 8 kHz mono | `fmp4` |
| `tsavc` | H.264 | AAC | `mpegts` |

Server keys that matter: `recordPath:
./rec/%path/%Y-%m-%d_%H-%M-%S-%f_%z`, `recordPartDuration: 1s`,
`recordSegmentDuration: 3s`; each stream gave two segments. Publisher, for the
first:

```sh
ffmpeg -re -f lavfi -i testsrc2=size=128x96:rate=5 \
  -re -f lavfi -i sine=frequency=440:sample_rate=16000 -t 5 \
  -c:v libx264 -preset veryfast -pix_fmt yuv420p -g 10 -bf 0 -b:v 30k \
  -c:a aac -b:a 16k -f rtsp -rtsp_transport tcp rtsp://127.0.0.1:PORT/h264aac
```

The files are as MediaMTX wrote them. Do not edit them: they are what this
crate, and the readers that follow it, must read.
