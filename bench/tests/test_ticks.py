"""The probe's bounded record of getStats() readings (clients/ticks.js, SK2).

The script is run under Node with node:vm, as the page would run it. Run:
python -m unittest discover -s bench/tests   (from the repository root)
"""

from __future__ import annotations

import json
import subprocess
import sys
import unittest
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

from common import binary  # noqa: E402

TICKS = BENCH / "clients" / "ticks.js"
PROBE = BENCH / "clients" / "whep_probe.mjs"

DRIVER = (
    "const vm=require('node:vm');const fs=require('node:fs');"
    "const ctx={};vm.createContext(ctx);"
    f"vm.runInContext(fs.readFileSync({json.dumps(str(TICKS))},'utf8'),ctx);"
    "const {cap,ticks}=JSON.parse(fs.readFileSync(0,'utf8'));"
    "const k=ctx.benchTicks.createTickKeeper(cap);"
    "for(const t of ticks) k.add([{kind:'video',n:t},{kind:'audio',n:t}]);"
    "console.log(JSON.stringify({flat:k.flat(),stride:k.stride,seen:k.seen}));"
)


class TickKeeperTest(unittest.TestCase):
    def keep(self, cap: int, ticks: int) -> dict:
        node = binary("node")
        if node is None:
            self.skipTest("node not found (OXRTC_NODE)")
        done = subprocess.run([node, "-e", DRIVER], input=json.dumps({"cap": cap, "ticks": list(range(ticks))}),
                              capture_output=True, text=True, timeout=60, check=True)
        return json.loads(done.stdout)

    @staticmethod
    def ticks_of(out: dict) -> list[int]:
        video = [r["n"] for r in out["flat"] if r["kind"] == "video"]
        audio = [r["n"] for r in out["flat"] if r["kind"] == "audio"]
        assert video == audio, "a tick's readings are kept or dropped together"
        return video

    def test_a_short_run_keeps_every_reading(self):
        out = self.keep(cap=100, ticks=60)
        self.assertEqual(self.ticks_of(out), list(range(60)))
        self.assertEqual(out["stride"], 1)

    def test_a_long_run_is_bounded_and_evenly_spaced(self):
        out = self.keep(cap=100, ticks=100_000)
        kept = self.ticks_of(out)
        self.assertEqual(out["seen"], 100_000)
        self.assertLessEqual(len(kept), 101)  # the cap, plus the newest tick when thinning dropped it
        self.assertGreaterEqual(len(kept), 50)
        body = kept[:-1]  # the last one is the newest tick, not on the grid
        gaps = {b - a for a, b in zip(body, body[1:])}
        self.assertEqual(gaps, {out["stride"]})
        self.assertEqual(body[0], 0)

    def test_the_newest_reading_is_always_kept(self):
        for ticks in (99, 100, 101, 250, 1000, 4097):
            kept = self.ticks_of(self.keep(cap=100, ticks=ticks))
            self.assertEqual(kept[-1], ticks - 1, ticks)
            self.assertEqual(kept, sorted(set(kept)), "in time order, none twice")

    def test_a_day_of_ten_viewers_fits_in_a_string(self):
        # 24 h at one reading a second, the default cap: what the probe keeps per viewer.
        out = self.keep(cap=3600, ticks=86_400)
        self.assertLessEqual(len(self.ticks_of(out)), 3601)
        self.assertEqual(out["stride"], 32)

    def test_the_probe_uses_the_keeper(self):
        text = PROBE.read_text(encoding="utf-8")
        self.assertIn("ticksJs", text)
        self.assertIn("createTickKeeper", text)
        self.assertNotIn("record.stats.push", text, "an unbounded record would be back")


if __name__ == "__main__":
    unittest.main()
