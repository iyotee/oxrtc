"""A stand-in for ffprobe in bench/tests/test_arrivals.py: packets at a pace, then the streams, as ffprobe's JSON.

Usage: fake_ffprobe.py <packets a second> <seconds>
"""

import json
import sys
import time

fps, seconds = float(sys.argv[1]), float(sys.argv[2])
n = int(fps * seconds)
sys.stdout.write('{\n    "packets": [\n')
began = time.monotonic()
for i in range(n):
    comma = "," if i < n - 1 else ""
    sys.stdout.write('        {\n            "codec_type": "video",\n            "stream_index": 0\n        }' + comma + "\n")
    sys.stdout.flush()
    time.sleep(max(0.0, began + (i + 1) / fps - time.monotonic()))  # an exact pace, whatever the timer's step
streams = [{"codec_name": "h264", "codec_type": "video", "width": 160, "height": 120, "nb_read_packets": str(n)},
           {"codec_name": "aac", "codec_type": "audio", "nb_read_packets": "7"}]
sys.stdout.write('    ],\n    "programs": [],\n    "streams": ' + json.dumps(streams) + "\n}\n")
