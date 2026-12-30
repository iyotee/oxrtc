"""The probe's result leaves the page in pieces (clients/drain.mjs, SK2).

A page that stands for the browser runs the functions drain() sends it and records
what each call returned. Run: python -m unittest discover -s bench/tests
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

DRAIN = BENCH / "clients" / "drain.mjs"

DRIVER = (
    f"import {{ drain }} from {json.dumps(DRAIN.as_uri())}\n"
    "import { readFileSync } from 'node:fs'\n"
    "const { viewers, chunk, stop } = JSON.parse(readFileSync(0, 'utf8'))\n"
    "globalThis.window = stop ? { __benchStop: () => ({ viewers, clockSkewEndMs: 3 }) } : {}\n"
    "const sizes = []\n"
    "const page = { evaluate: async (fn, arg) => { const r = fn(arg); if (typeof r === 'string') {\n"
    "  const v = JSON.parse(r); sizes.push(Array.isArray(v) ? v.length\n"
    "    : v.viewers.reduce((n, x) => n + x.frames.length + x.stats.length, 0)) } return r } }\n"
    "console.log(JSON.stringify({ out: await drain(page, chunk), sizes }))\n"
)


class DrainTest(unittest.TestCase):
    def drain(self, viewers: list, chunk: int, stop: bool = True) -> dict:
        node = binary("node")
        if node is None:
            self.skipTest("node not found (OXRTC_NODE)")
        done = subprocess.run([node, "--input-type=module", "-e", DRIVER],
                              input=json.dumps({"viewers": viewers, "chunk": chunk, "stop": stop}),
                              capture_output=True, text=True, timeout=60, check=True)
        return json.loads(done.stdout)

    def test_the_result_arrives_whole_and_no_call_carries_more_than_a_slice(self):
        viewers = [{"label": f"cam{v}", "frames": [[i, -1, i] for i in range(n)],
                    "stats": [{"wall": i, "kind": "video"} for i in range(n // 2)], "attempts": [{"ok": True}]}
                   for v, n in enumerate((2500, 1000, 0))]
        got = self.drain(viewers, 1000)
        self.assertEqual(got["out"], {"viewers": viewers, "clockSkewEndMs": 3})
        self.assertEqual(got["sizes"][0], 0, "the head carries none of the long lists")
        self.assertLessEqual(max(got["sizes"]), 1000)

    def test_a_viewer_with_no_list_gets_an_empty_one_and_a_page_never_set_up_gives_nothing(self):
        got = self.drain([{"label": "cam0"}], 10)
        self.assertEqual(got["out"]["viewers"], [{"label": "cam0", "frames": [], "stats": []}])
        self.assertIsNone(self.drain([], 10, stop=False)["out"])

    def test_the_probe_reads_its_result_through_drain(self):
        probe = (BENCH / "clients" / "whep_probe.mjs").read_text(encoding="utf-8")
        self.assertIn("await drain(page)", probe)
        self.assertNotIn("page.evaluate(() => (window.__benchStop", probe)


if __name__ == "__main__":
    unittest.main()
