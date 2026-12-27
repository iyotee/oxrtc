"""The netem lab's script (bench/netem/lab.sh) and its README.

What is checked without Linux: the script names only what it created (the
oxn- prefix), holds nothing that could reach another distribution, another
interface or a process, binds no port, and the README names the distributions
the lab never touches. What is checked on Linux as root, with the tools: the
lab comes up, shapes both ends, is idempotent, and goes down leaving nothing.

Run: python -m unittest discover -s bench/tests   (from the repository root)
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
import unittest
from pathlib import Path

LAB = Path(__file__).resolve().parent.parent / "netem"
SCRIPT = LAB / "lab.sh"
README = LAB / "README.md"

# What the lab must never be able to do: unregister or stop a distribution,
# flush a ruleset it does not own, kill by name, or touch the machine's own
# interface.
FORBIDDEN = [
    r"\bwsl(\.exe)?\b",
    r"--unregister",
    r"\bnft\s+flush\b",
    r"\biptables\b",
    r"\bkill(all)?\b",
    r"\bpkill\b",
    r"\beth0\b",
    r"\bdocker0\b",
    r"\bnc\b|\bsocat\b|\blisten\b",
]


def code_lines() -> list[str]:
    """The script without its comment lines."""
    return [
        line
        for line in SCRIPT.read_text(encoding="utf-8").splitlines()
        if not line.lstrip().startswith("#")
    ]


class StaticChecks(unittest.TestCase):
    def test_script_has_no_nul_and_unix_line_ends(self) -> None:
        raw = SCRIPT.read_bytes()
        self.assertNotIn(b"\x00", raw)
        self.assertNotIn(b"\r", raw)

    def test_script_syntax_is_valid(self) -> None:
        bash = shutil.which("bash")
        if bash is None:
            self.skipTest("no bash")
        done = subprocess.run([bash, "-n", str(SCRIPT)], capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)

    def test_script_cannot_reach_anything_but_its_own_objects(self) -> None:
        text = "\n".join(code_lines())
        for pattern in FORBIDDEN:
            self.assertIsNone(re.search(pattern, text), pattern)

    def test_every_object_it_creates_is_prefixed(self) -> None:
        text = "\n".join(code_lines())
        for var in ("NS", "SIDE_S", "SIDE_V"):
            match = re.search(rf"^{var}=(\S+)", text, re.M)
            self.assertIsNotNone(match, var)
            self.assertTrue(match.group(1).startswith("oxn-"), var)
        match = re.search(r"^TABLE=(\S+)", text, re.M)
        self.assertIsNotNone(match)
        self.assertTrue(match.group(1).startswith("oxn_"))

    def test_deletions_name_only_its_own_variables(self) -> None:
        # Every `ip link del`, `ip netns del`, `nft delete table` and `tc qdisc
        # del` in the script takes one of its own names (a variable), never a
        # literal that could be another interface.
        for line in code_lines():
            if re.search(r"\b(link del|netns del|delete table|qdisc del)\b", line):
                self.assertRegex(line, r"\$\{?(NS|SIDE_S|SIDE_V|TABLE|probe)\b|oxn-pa\$\$|_probe\$\$", line)

    def test_readme_names_what_it_never_touches(self) -> None:
        text = README.read_text(encoding="utf-8")
        for name in ("ivr-test", "Ubuntu-20.04", "docker-desktop"):
            self.assertIn(name, text)


@unittest.skipUnless(
    sys.platform.startswith("linux") and hasattr(os, "geteuid") and os.geteuid() == 0
    and shutil.which("ip") and shutil.which("tc"),
    "needs Linux, root, ip and tc",
)
class LiveLab(unittest.TestCase):
    def lab(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["bash", str(SCRIPT), *args], capture_output=True, text=True, timeout=60
        )

    def setUp(self) -> None:
        if self.lab("status").stdout.startswith("namespace: oxn-viewer"):
            self.skipTest("a lab is already up (another run's): not touched")
        if self.lab("check").returncode != 0:
            self.skipTest("the kernel lacks a feature the lab needs")
        self.addCleanup(self.lab, "down")

    def test_up_shape_clear_down_leave_nothing(self) -> None:
        self.assertEqual(self.lab("up").returncode, 0)
        self.assertEqual(self.lab("up").returncode, 0, "up is idempotent")
        shaped = self.lab("shape", "delay", "20ms", "loss", "1%")
        self.assertEqual(shaped.returncode, 0, shaped.stderr)
        status = self.lab("status").stdout
        self.assertEqual(status.count("netem"), 2, status)
        self.assertEqual(self.lab("clear").returncode, 0)
        self.assertNotIn("netem", self.lab("status").stdout)
        self.assertEqual(self.lab("down").returncode, 0)
        self.assertEqual(self.lab("down").returncode, 0, "down is idempotent")
        links = subprocess.run(["ip", "-o", "link"], capture_output=True, text=True).stdout
        self.assertNotIn("oxn-", links)
        self.assertTrue(self.lab("status").stdout.startswith("namespace: absent"))

    def test_shape_before_up_is_refused(self) -> None:
        self.assertNotEqual(self.lab("shape", "delay", "1ms").returncode, 0)


if __name__ == "__main__":
    unittest.main()
