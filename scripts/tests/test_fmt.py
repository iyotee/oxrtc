"""scripts/fmt.py formats every crate of the workspace, and fuzz/."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import fmt


class Fmt(unittest.TestCase):
    def test_one_run_for_each_crate_and_one_for_fuzz(self):
        runs = fmt.commands(["oxrtc", "oxrtc-core"], check=True)
        self.assertEqual(runs["oxrtc-core"], ["cargo", "fmt", "-p", "oxrtc-core", "--", "--check"])
        self.assertEqual(list(runs), ["oxrtc", "oxrtc-core", "fuzz"])
        self.assertNotIn("--check", fmt.commands(["oxrtc"], check=False)["oxrtc"])

    def test_an_unknown_argument_is_refused(self):
        self.assertEqual(fmt.main(["--chek"]), 2)


if __name__ == "__main__":
    unittest.main()
