"""The pure half of the web interface's JavaScript, run by Node with no browser.

`crates/api/tests/browser/whip_parts.mjs` holds the publish page's offer reorder
(`OXWhip.reorderOffer`, the fallback for a browser whose transceivers have no
`setCodecPreferences`) to written cases and 20,000 generated offers. The `scripts`
job runs it on a runner that has Node; a machine without Node skips it, and where
OXRTC_NO_SKIP is set (CI) a missing Node is a failure.

Run: python -m unittest discover -s scripts/tests   (from the repository root)
"""

from __future__ import annotations

import os
import shutil
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BROWSER_TESTS = ROOT / "crates/api/tests/browser"


class PublishPage(unittest.TestCase):
    def test_the_offer_reorder_holds_on_written_and_generated_offers(self):
        node = shutil.which("node")
        if node is None:
            if os.environ.get("OXRTC_NO_SKIP"):
                self.fail("node is not installed, and a skip is a failure where OXRTC_NO_SKIP is set")
            self.skipTest("node is not installed")
        run = subprocess.run(
            [node, str(BROWSER_TESTS / "whip_parts.mjs")],
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=300,
            check=False,
        )
        said = run.stdout + run.stderr
        self.assertEqual(run.returncode, 0, said)
        self.assertIn("20000 generated offers hold", said)


class PagesPureParts(unittest.TestCase):
    """The pure halves of webrtc.html and of the player's Talk control, with node."""

    def test_the_magic_page_and_the_talk_control_read_their_cases(self):
        node = shutil.which("node")
        if node is None:
            if os.environ.get("OXRTC_NO_SKIP"):
                self.fail("node is not installed, and a skip is a failure where OXRTC_NO_SKIP is set")
            self.skipTest("node is not installed")
        for name in ("webrtc_parts", "talk_parts"):
            run = subprocess.run(
                [node, str(BROWSER_TESTS / f"{name}.mjs")],
                capture_output=True,
                text=True,
                encoding="utf-8",
                timeout=300,
                check=False,
            )
            said = run.stdout + run.stderr
            self.assertEqual(run.returncode, 0, said)
            self.assertIn(f"{name}: all cases hold", said)


if __name__ == "__main__":
    unittest.main()
