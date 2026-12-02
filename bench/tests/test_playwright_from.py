"""Where the browser probes find Playwright when a clone sits in a lane's own folder."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from common import binary  # noqa: E402

BENCH = Path(__file__).resolve().parent.parent
CLIENTS = BENCH / "clients"
PROBES = ("hls_probe", "jpeg_probe", "stream_probe", "whep_probe")


def resolve(node: str, here: Path, env: dict[str, str]) -> str:
    script = ("import('" + (CLIENTS / "playwright_from.mjs").as_uri() + "').then(m=>"
              "process.stdout.write(m.playwrightFrom(process.argv[1], JSON.parse(process.argv[2]))))")
    out = subprocess.run([node, "-e", script, str(here), json.dumps(env)], capture_output=True, text=True,
                         timeout=60, check=True, env={k: v for k, v in os.environ.items()
                                                      if k != "OXRTC_PLAYWRIGHT_FROM"})
    return out.stdout


class PlaywrightFrom(unittest.TestCase):
    def setUp(self):
        self.node = binary("node")
        if self.node is None:
            self.skipTest("node not found (OXRTC_NODE)")

    def test_the_environment_wins(self):
        self.assertEqual(resolve(self.node, Path("/nowhere"), {"OXRTC_PLAYWRIGHT_FROM": "/x/package.json"}),
                         "/x/package.json")

    def test_a_clone_in_a_lane_folder_finds_the_sibling_openivr(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            package = root / "openIVR" / "frontend" / "package.json"
            package.parent.mkdir(parents=True)
            package.write_text("{}", encoding="utf-8")
            here = root / "oxrtc-lanes" / "f-mp4" / "bench" / "clients"
            here.mkdir(parents=True)
            self.assertEqual(Path(resolve(self.node, here, {})), package)

    def test_the_main_clone_finds_it_too(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            package = root / "openIVR" / "frontend" / "package.json"
            package.parent.mkdir(parents=True)
            package.write_text("{}", encoding="utf-8")
            here = root / "oxrtc" / "bench" / "clients"
            here.mkdir(parents=True)
            self.assertEqual(Path(resolve(self.node, here, {})), package)

    def test_none_found_falls_back_to_the_historical_path(self):
        with tempfile.TemporaryDirectory() as tmp:
            here = Path(tmp) / "a" / "bench" / "clients"
            here.mkdir(parents=True)
            expected = Path(os.path.normpath(here / ".." / ".." / ".." / "openIVR" / "frontend" / "package.json"))
            self.assertEqual(Path(resolve(self.node, here, {})), expected)

    def test_every_probe_asks_the_helper(self):
        for name in PROBES:
            text = (CLIENTS / f"{name}.mjs").read_text(encoding="utf-8")
            self.assertIn("playwrightFrom(here)", text, name)
            self.assertNotIn("'openIVR'", text, name)


if __name__ == "__main__":
    unittest.main()
