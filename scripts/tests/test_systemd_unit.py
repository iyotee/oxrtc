"""packaging/systemd/oxrtc.service: the hardening the documents promise is in
the unit, and the unit starts what the archives ship.

Run: python -m unittest discover -s scripts/tests   (from the repository root)
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
UNIT = ROOT / "packaging/systemd/oxrtc.service"


def settings() -> dict[str, list[str]]:
    """Every `Key=value` of the unit, comments left out (a key may repeat)."""
    found: dict[str, list[str]] = {}
    for line in UNIT.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith(("#", "[")):
            continue
        key, _, value = line.partition("=")
        found.setdefault(key, []).append(value)
    return found


class Unit(unittest.TestCase):
    def test_the_service_runs_as_a_user_that_exists_for_the_run_only_with_no_privilege(self):
        s = settings()
        self.assertEqual(s["DynamicUser"], ["yes"])
        self.assertEqual(s["NoNewPrivileges"], ["yes"])
        self.assertEqual(s["CapabilityBoundingSet"], [""])
        self.assertEqual(s["AmbientCapabilities"], [""])
        self.assertNotIn("User", s)

    def test_the_file_system_is_read_only_but_the_service_s_own_directory(self):
        s = settings()
        self.assertEqual(s["ProtectSystem"], ["strict"])
        self.assertEqual(s["ProtectHome"], ["yes"])
        self.assertEqual(s["PrivateTmp"], ["yes"])
        self.assertEqual(s["StateDirectory"], ["oxrtc"])
        self.assertEqual(s["ReadWritePaths"], ["/var/lib/oxrtc"])

    def test_the_kernel_and_the_network_are_narrowed(self):
        s = settings()
        for key in ("ProtectKernelTunables", "ProtectKernelModules", "ProtectKernelLogs", "ProtectControlGroups",
                    "ProtectClock", "ProtectHostname", "RestrictNamespaces", "RestrictRealtime", "RestrictSUIDSGID",
                    "LockPersonality", "MemoryDenyWriteExecute", "PrivateDevices"):
            self.assertEqual(s[key], ["yes"], key)
        families = set(s["RestrictAddressFamilies"][0].split())
        self.assertEqual(families, {"AF_INET", "AF_INET6", "AF_UNIX", "AF_NETLINK"})
        self.assertEqual(s["SystemCallFilter"], ["@system-service"])
        self.assertEqual(s["SystemCallArchitectures"], ["native"])

    def test_the_configuration_is_a_credential_the_service_reads(self):
        # The file stays root's (mode 600, passwords in it): a dynamic user
        # cannot open it, so systemd hands the service a copy.
        s = settings()
        self.assertEqual(s["LoadCredential"], ["oxrtc.yaml:/etc/oxrtc/oxrtc.yaml"])
        self.assertEqual(s["ExecStart"], ["/usr/local/bin/oxrtc -config ${CREDENTIALS_DIRECTORY}/oxrtc.yaml"])

    def test_a_configuration_that_cannot_start_is_not_restarted_for_ever(self):
        s = settings()
        self.assertEqual(s["Restart"], ["on-failure"])
        # 1: cannot start (configuration, a port in use); 2: usage.
        self.assertEqual(sorted(s["RestartPreventExitStatus"][0].split()), ["1", "2"])

    def test_the_unit_names_the_install_path_the_documents_give(self):
        packaging = (ROOT / "docs/PACKAGING.md").read_text(encoding="utf-8")
        self.assertIn("/usr/local/bin/", packaging)
        self.assertIn("/etc/oxrtc/oxrtc.yaml", packaging)
        self.assertTrue(re.search(r"install -m 644 packaging/systemd/oxrtc.service /etc/systemd/system/", packaging))


if __name__ == "__main__":
    unittest.main()
