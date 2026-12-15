"""release_paths.py: a binary or an archive that names a path of the machine
that built it is refused.

Run: python -m unittest discover -s scripts/tests   (from the repository root)
"""

from __future__ import annotations

import contextlib
import io
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import release_paths as paths  # noqa: E402

HOME_LINUX = {"HOME": "/home/runner", "CARGO_HOME": "/home/runner/.cargo", "GITHUB_WORKSPACE": "/home/runner/work/oxrtc/oxrtc"}
HOME_WINDOWS = {"USERPROFILE": "C:\\Users\\someone", "HOME": "C:\\Users\\someone"}


class Candidates(unittest.TestCase):
    def test_the_home_the_workspace_and_cargos_directory_are_looked_for(self):
        found = paths.candidates(HOME_LINUX)
        for expected in ("/home/runner", "/home/runner/.cargo", "/home/runner/work/oxrtc/oxrtc", "/home/runner/.rustup"):
            self.assertIn(expected, found)

    def test_a_windows_path_is_looked_for_in_both_separators(self):
        found = paths.candidates(HOME_WINDOWS)
        self.assertIn("C:\\Users\\someone", found)
        self.assertIn("C:/Users/someone", found)

    def test_a_directory_every_binary_may_name_is_not_a_needle(self):
        # Root's home, /tmp: a needle every file would hold says nothing.
        self.assertEqual([c for c in paths.candidates({"HOME": "/root", "CARGO_HOME": "/usr", "RUSTUP_HOME": "/tmp"}) if c in ("/root", "/usr", "/tmp")], [])
        self.assertFalse([c for c in paths.candidates({"HOME": "/", "CARGO_HOME": "", "RUSTUP_HOME": ""}) if len(c) < 6])


class Find(unittest.TestCase):
    def test_a_path_in_the_middle_of_the_bytes_is_found(self):
        data = b"\0\0panicked at /home/runner/.cargo/registry/src/x/lib.rs:1\0"
        self.assertEqual(paths.find(data, ["/home/runner"]), ["/home/runner"])

    def test_the_case_does_not_matter(self):
        self.assertEqual(paths.find(b"c:\\users\\Someone\\x", ["C:\\Users\\someone"]), ["C:\\Users\\someone"])

    def test_a_remapped_path_is_clean(self):
        self.assertEqual(paths.find(b"/cargo/registry/src/x/lib.rs /oxrtc/crates/api/src/lib.rs", ["/home/runner"]), [])


class Scan(unittest.TestCase):
    def test_a_file_a_tar_gz_and_a_zip_are_each_read(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            clean, dirty = root / "clean", root / "dirty"
            clean.write_bytes(b"nothing")
            dirty.write_bytes(b"x /home/runner/y")
            tar = root / "a.tar.gz"
            with tarfile.open(tar, "w:gz") as archive:
                for name, content in (("top/oxrtc", b"fine"), ("top/oxrtc-exec", b"/home/runner/work")):
                    info = tarfile.TarInfo(name)
                    info.size = len(content)
                    archive.addfile(info, io.BytesIO(content))
            zipped = root / "a.zip"
            with zipfile.ZipFile(zipped, "w") as archive:
                archive.writestr("top/oxrtc.exe", b"C:\\Users\\someone\\x")
            needles = ["/home/runner", "C:\\Users\\someone"]
            self.assertEqual(paths.scan(clean, needles), {})
            self.assertEqual(paths.scan(dirty, needles), {"dirty": ["/home/runner"]})
            self.assertEqual(paths.scan(tar, needles), {"top/oxrtc-exec": ["/home/runner"]})
            self.assertEqual(paths.scan(zipped, needles), {"top/oxrtc.exe": ["C:\\Users\\someone"]})

    def test_the_command_exits_one_on_a_leak_and_zero_without(self):
        with tempfile.TemporaryDirectory() as directory:
            leak = Path(directory) / "leak"
            leak.write_bytes(b"built in /srv/secret-build-dir/x")
            clean = Path(directory) / "clean"
            clean.write_bytes(b"built nowhere")
            with contextlib.redirect_stderr(io.StringIO()) as errors, contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(paths.main(["--needle", "/srv/secret-build-dir", str(leak)]), 1)
                self.assertEqual(paths.main(["--needle", "/srv/secret-build-dir", str(clean)]), 0)
                self.assertEqual(paths.main([]), 2)
            self.assertIn("names /srv/secret-build-dir", errors.getvalue())


if __name__ == "__main__":
    unittest.main()
