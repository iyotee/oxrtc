#!/bin/bash
# old_hass_source.sh -- go2rtc 1.9.15's `hass://` source (the legacy camera/web_rtc_offer) against the old Home Assistant that
# `old_release.py up` started: prints how long a reader of that go2rtc waits for the first video packet. The token never leaves
# the work folder (git-ignored) and is masked in what is printed.
W=${OXRTC_OLD_WORK:-$(dirname "$0")/.rig-old}
PY=${PYTHON:-python}
$PY - "$W" <<'PYEOF'
import json, socket, sys
w = sys.argv[1] + "/"
state = json.load(open(w + "state.json"))
token = json.load(open(w + "ha-token.json"))["long_lived"]
def free():
    while True:
        t = socket.socket(); t.bind(("127.0.0.1", 0)); p = t.getsockname()[1]; t.close()
        u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            u.bind(("127.0.0.1", p)); u.close(); return p
        except OSError:
            pass
api, rtsp, web = free(), free(), free()
open(w + "g2h.yaml", "w").write(
    f'api:\n  listen: "127.0.0.1:{api}"\nrtsp:\n  listen: "127.0.0.1:{rtsp}"\nwebrtc:\n  listen: "127.0.0.1:{web}"\n'
    f'streams:\n  hasscam: hass://127.0.0.1:{state["ports"]["ha"]}?entity_id=camera.cam2&token={token}\n')
json.dump({"rtsp": rtsp}, open(w + "g2h.json", "w"))
PYEOF
GO2RTC=${OXRTC_GO2RTC:-K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe}
FFPROBE=${OXRTC_FFPROBE:-C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffprobe.exe}
"$GO2RTC" -config "$W/g2h.yaml" > "$W/g2h.log" 2>&1 &
G=$!
sleep 3
R=$($PY -c "import json,sys;print(json.load(open(sys.argv[1]+'/g2h.json'))['rtsp'])" "$W")
S=$(date +%s%N)
timeout "${1:-30}" "$FFPROBE" -v error -rtsp_transport tcp -show_entries stream=codec_name,width,height -of csv=p=0 "rtsp://127.0.0.1:$R/hasscam" 2>&1 | tail -3
echo "first answer after $(( ($(date +%s%N) - S) / 1000000 )) ms (the timeout ends the wait)"
sed -E 's/token=[^& ]*/token=<token>/g' "$W/g2h.log" | tail -3 | cut -c1-200
kill $G
