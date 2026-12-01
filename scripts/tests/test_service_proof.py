"""scripts/service_proof.py: what runs without a service control manager."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import service_proof as proof  # noqa: E402


class Pure(unittest.TestCase):
    def test_the_configuration_listens_on_loopback_on_the_ports_given_behind_a_credential(self):
        text = proof.configuration(4001, 4002, "pw")
        self.assertIn('listen: "127.0.0.1:4001"', text)
        self.assertIn('listen: "127.0.0.1:4002"', text)
        self.assertIn('password: "pw"', text)
        self.assertNotIn("0.0.0.0", text)

    def test_a_shell_that_is_not_an_administrator_is_refused_before_anything_is_installed(self):
        if sys.platform == "win32" and proof.is_administrator():
            self.skipTest("this shell is elevated")
        self.assertEqual(proof.main(["no-such-oxrtc.exe"]), 2)


if __name__ == "__main__":
    unittest.main()
