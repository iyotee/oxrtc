"""scripts/addon_export.py: the tree of the app repository for a release, on a
made-up source tree, and on packaging/home-assistant-addon when it is there.
No Docker and no network: the digests are given.

Run: python -m unittest discover -s scripts/tests   (from the repository root)
"""

from __future__ import annotations

import contextlib
import io
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import addon_export  # noqa: E402

BASE = "sha256:" + "a" * 64
OXRTC = "sha256:" + "b" * 64
PNG = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\r\n"
DOCKERFILE = """ARG BUILD_FROM=ghcr.io/home-assistant/base-debian:trixie
ARG OXRTC_IMAGE=ghcr.io/iyotee/oxrtc:0.0.0-ffmpeg
FROM ${OXRTC_IMAGE} AS oxrtc
FROM ${BUILD_FROM}
COPY --from=oxrtc /usr/local/bin/oxrtc \\
    /usr/local/bin/oxrtc-exec /usr/bin/
COPY rootfs /
"""


def config(slug: str) -> str:
    return f'name: {slug}\nslug: {slug}\nversion: "0.0.0"  # set by the export\narch:\n  - amd64\noptions:\n  version: keep\n'


def source_tree(root: Path, dockerfile: str = DOCKERFILE) -> Path:
    source = root / "source"
    files = {
        "repository.yaml": b"name: oxrtc\r\n",
        "README.md": b"# oxrtc\n",
        "NOTES.md": b"not part of the repository\n",
        "template/config.yaml": b"name: a template is not an app\n",
        "oxrtc/icon.png": PNG,
        "oxrtc/rootfs/etc/s6-overlay/s6-rc.d/oxrtc/run": b"#!/usr/bin/with-contenv bashio\r\nexec oxrtc\r\n",
    }
    for name, data in files.items():
        (source / name).parent.mkdir(parents=True, exist_ok=True)
        (source / name).write_bytes(data)
    for slug in ("oxrtc", "oxrtc-isolated"):
        (source / slug).mkdir(exist_ok=True)
        (source / slug / "config.yaml").write_text(config(slug), encoding="utf-8")
        (source / slug / "Dockerfile").write_text(dockerfile, encoding="utf-8")
    return source


def no_registry(image: str) -> str:
    raise AssertionError(f"the registry was asked for {image}")


class Export(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.out = self.root / "out"

    def export(self, source: Path, tag: str = "v1.2.3", **more) -> list[str]:
        arguments = {"base_digest": BASE, "oxrtc_digest": OXRTC, "resolve": no_registry} | more
        return addon_export.export(tag, self.out, source, **arguments)

    def test_the_repository_holds_the_apps_and_nothing_else(self):
        written = self.export(source_tree(self.root))
        self.assertEqual(
            written,
            sorted([
                "repository.yaml", "README.md",
                "oxrtc/Dockerfile", "oxrtc/config.yaml", "oxrtc/icon.png",
                "oxrtc/rootfs/etc/s6-overlay/s6-rc.d/oxrtc/run",
                "oxrtc-isolated/Dockerfile", "oxrtc-isolated/config.yaml",
            ]),
        )
        on_disk = sorted(p.relative_to(self.out).as_posix() for p in self.out.rglob("*") if p.is_file())
        self.assertEqual(on_disk, written)

    def test_each_app_takes_the_release_version_and_the_published_image(self):
        self.export(source_tree(self.root))
        for slug in ("oxrtc", "oxrtc-isolated"):
            text = (self.out / slug / "config.yaml").read_text(encoding="utf-8")
            self.assertIn('\nversion: "1.2.3"\n', text)
            self.assertIn('image: "ghcr.io/iyotee/oxrtc-app"', text)
            self.assertEqual(addon_export.top_level(text, "version"), "1.2.3")
            # An option of the same name is not the app's version.
            self.assertIn("\n  version: keep\n", text)

    def test_the_bases_are_pinned_by_digest(self):
        self.export(source_tree(self.root))
        text = (self.out / "oxrtc/Dockerfile").read_text(encoding="utf-8")
        self.assertIn(f"ARG BUILD_FROM=ghcr.io/home-assistant/base-debian:trixie@{BASE}\n", text)
        self.assertIn(f"ARG OXRTC_IMAGE=ghcr.io/iyotee/oxrtc@{OXRTC}\n", text)

    def test_digests_not_given_are_read_from_the_registry_at_the_release(self):
        asked = []

        def resolve(image: str) -> str:
            asked.append(image)
            return BASE

        self.export(source_tree(self.root), base_digest=None, oxrtc_digest=None, resolve=resolve)
        self.assertEqual(
            sorted(set(asked)),
            ["ghcr.io/home-assistant/base-debian:trixie", "ghcr.io/iyotee/oxrtc:1.2.3-ffmpeg"],
        )

    def test_text_is_written_with_lf_and_pictures_byte_for_byte(self):
        self.export(source_tree(self.root))
        run = (self.out / "oxrtc/rootfs/etc/s6-overlay/s6-rc.d/oxrtc/run").read_bytes()
        self.assertNotIn(b"\r", run)
        self.assertNotIn(b"\r", (self.out / "repository.yaml").read_bytes())
        self.assertEqual((self.out / "oxrtc/icon.png").read_bytes(), PNG)

    def test_a_dockerfile_that_reads_outside_its_folder_is_refused_and_nothing_is_written(self):
        for line in ("COPY ../LICENSE /usr/share/doc/", "ADD rootfs/../../dist /dist", 'COPY ["..", "/x"]'):
            with self.subTest(line=line):
                source = source_tree(self.root, DOCKERFILE + line + "\n")
                with self.assertRaisesRegex(addon_export.ExportError, "outside its folder"):
                    self.export(source)
                self.assertFalse(self.out.exists())

    def test_what_is_refused(self):
        source = source_tree(self.root)
        for tag in ("1.2.3", "v1.2", "main"):
            with self.subTest(tag=tag), self.assertRaisesRegex(addon_export.ExportError, "not a release tag"):
                self.export(source, tag=tag)
        with self.assertRaisesRegex(addon_export.ExportError, "not a digest"):
            self.export(source, base_digest="latest")
        self.out.mkdir()
        (self.out / "kept").write_text("mine", encoding="utf-8")
        with self.assertRaisesRegex(addon_export.ExportError, "not an empty folder"):
            self.export(source)
        self.assertEqual((self.out / "kept").read_text(encoding="utf-8"), "mine")

    def test_a_folder_not_named_as_its_slug_is_refused(self):
        source = source_tree(self.root)
        (source / "oxrtc/config.yaml").write_text(config("other"), encoding="utf-8")
        with self.assertRaisesRegex(addon_export.ExportError, "slug"):
            self.export(source)

    def test_a_missing_part_is_refused(self):
        source = source_tree(self.root, DOCKERFILE.replace("ARG OXRTC_IMAGE=", "ARG OTHER="))
        with self.assertRaisesRegex(addon_export.ExportError, "ARG OXRTC_IMAGE"):
            self.export(source)
        (source / "repository.yaml").unlink()
        with self.assertRaisesRegex(addon_export.ExportError, "repository.yaml is missing"):
            self.export(source)

    def test_the_digest_is_read_from_the_manifest_as_json(self):
        # A template starting with `{{.Manifest` made Debian's buildx 0.13 print
        # its default report instead of the digest.
        answered = subprocess.CompletedProcess([], 0, f'{{"mediaType": "x", "digest": "{BASE}"}}\n', "")
        with mock.patch.object(addon_export.subprocess, "run", return_value=answered) as run:
            self.assertEqual(addon_export.registry_digest("an/image:1"), BASE)
        self.assertEqual(run.call_args.args[0][-1], "{{json .Manifest}}")
        refused = subprocess.CompletedProcess([], 1, "", "denied")
        with mock.patch.object(addon_export.subprocess, "run", return_value=refused):
            with self.assertRaisesRegex(addon_export.ExportError, "no digest for an/image:1: denied"):
                addon_export.registry_digest("an/image:1")

    def test_the_command_line_reports_a_refusal_and_exits_1(self):
        errors = io.StringIO()
        with contextlib.redirect_stderr(errors):
            code = addon_export.main(["main", str(self.out)])
        self.assertEqual(code, 1)
        self.assertIn("not a release tag", errors.getvalue())


@unittest.skipUnless(addon_export.apps_of(addon_export.SOURCE), "packaging/home-assistant-addon has no app")
class TheTreeItself(unittest.TestCase):
    def test_the_apps_of_this_repository_export(self):
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder) / "out"
            written = addon_export.export("v1.2.3", out, base_digest=BASE, oxrtc_digest=OXRTC, resolve=no_registry)
            apps = {name.split("/")[0] for name in written if "/" in name}
            self.assertEqual(apps, {app.name for app in addon_export.apps_of(addon_export.SOURCE)})
            for name in written:
                if name.endswith((".sh", "/run", "/finish", ".yaml")):
                    self.assertNotIn(b"\r\n", (out / name).read_bytes(), name)


if __name__ == "__main__":
    unittest.main()
