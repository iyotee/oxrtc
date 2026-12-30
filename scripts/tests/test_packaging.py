"""The container images' and the release workflow's contracts with the tree:
what the Dockerfile unpacks is what release_local.py names, the bases are
pinned, nothing runs as root, every image is run before it is pushed, and every
asset is signed.

Run: python -m unittest discover -s scripts/tests   (from the repository root)
"""

from __future__ import annotations

import re
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import release_local as release  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
DOCKERFILE = (ROOT / "Dockerfile").read_text(encoding="utf-8")
RELEASE = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")


class Dockerfile(unittest.TestCase):
    def test_each_architecture_unpacks_the_archive_release_local_names(self):
        mapping = dict(re.findall(r"^\s+(\w+)\)\s+platform=(linux-\w+) ;;", DOCKERFILE, re.MULTILINE))
        self.assertEqual(mapping, {"amd64": "linux-amd64", "arm64": "linux-arm64", "armv7": "linux-armv7", "armv6": "linux-armv6"})
        for platform in mapping.values():
            self.assertIn(platform, release.PLATFORMS)

    def test_the_images_are_built_for_the_architectures_the_bases_have(self):
        # distroless/cc has no arm/v6: the release archive exists, the image does not.
        match = re.search(r"platforms: (linux/amd64,\S+)", RELEASE)
        self.assertIsNotNone(match)
        self.assertEqual(match.group(1).split(","), ["linux/amd64", "linux/arm64", "linux/arm/v7"])
        smoke = re.search(r"platform: \[(.*?)\]", RELEASE)
        self.assertEqual([p.strip() for p in smoke.group(1).split(",")], ["linux/amd64", "linux/arm64", "linux/arm/v7"])

    def test_the_bases_are_pinned_by_digest(self):
        for argument in ("DISTROLESS", "DEBIAN"):
            self.assertRegex(DOCKERFILE, rf"ARG {argument}=\S+@sha256:[0-9a-f]{{64}}", argument)

    def test_the_archive_is_checked_against_the_checksums_before_it_is_unpacked(self):
        checked = DOCKERFILE.index("sha256sum -c -")
        self.assertLess(checked, DOCKERFILE.index("tar -xzf"))
        self.assertIn("SHA256SUMS", DOCKERFILE)

    def test_the_unpacking_runs_on_the_builders_own_architecture(self):
        self.assertIn("FROM --platform=$BUILDPLATFORM ${DEBIAN} AS unpack", DOCKERFILE)

    def test_both_images_run_as_an_unprivileged_user_from_the_config_directory(self):
        for stage in ("ffmpeg", "plain"):
            body = DOCKERFILE.split(f" AS {stage}\n", 1)[1].split("\nFROM ", 1)[0]
            self.assertIn("USER 65532:65532", body, stage)
            self.assertIn('CMD ["-config", "/config/oxrtc.yaml"]', body, stage)
            self.assertIn('ENTRYPOINT ["/usr/local/bin/oxrtc"]', body, stage)
            self.assertIn("EXPOSE 1984/tcp 8554/tcp 8555/tcp 8555/udp", body, stage)
            self.assertIn("oxrtc-exec", body, stage)

    def test_the_plain_image_is_last_so_that_a_build_with_no_target_is_the_plain_one(self):
        stages = re.findall(r"^FROM .* AS (\w+)", DOCKERFILE, re.MULTILINE)
        self.assertEqual(stages, ["unpack", "ffmpeg", "plain"])

    def test_the_context_is_the_release_assets_and_nothing_else(self):
        ignore = (ROOT / ".dockerignore").read_text(encoding="utf-8").splitlines()
        self.assertIn("*", ignore)
        self.assertIn("!dist/", ignore)

    def test_the_default_ports_are_the_ones_the_configuration_documents(self):
        document = (ROOT / "docs/CONFIGURATION.md").read_text(encoding="utf-8")
        self.assertIn("1984", document)
        self.assertIn("8554", document)
        self.assertIn("8555", document)


class Workflow(unittest.TestCase):
    def test_every_action_is_pinned_by_commit(self):
        for line in RELEASE.splitlines():
            if "uses:" in line:
                self.assertRegex(line, r"uses: [\w./-]+@[0-9a-f]{40} # v[\d.]+", line)

    def test_the_assets_and_the_images_are_signed_keylessly(self):
        self.assertIn("cosign sign-blob --yes --bundle", RELEASE)
        self.assertIn('cosign sign --yes', RELEASE)
        self.assertEqual(RELEASE.count("id-token: write"), 3, "the three jobs that sign, and no other")
        self.assertNotIn("--key", RELEASE)
        self.assertNotIn("COSIGN_PRIVATE_KEY", RELEASE)

    def test_every_archive_and_the_checksums_get_a_bundle(self):
        step = RELEASE.split("- name: Sign\n", 1)[1].split("- uses: actions/upload-artifact", 1)[0]
        for pattern in ("oxrtc-*.tar.gz", "oxrtc-*.zip", "SHA256SUMS"):
            self.assertIn(pattern, step)

    def test_the_release_is_made_last_so_that_a_failed_image_leaves_the_tag_re_runnable(self):
        # guard leaves a tag that has a release alone: a release made before the
        # images were pushed and signed would make a failure of theirs final.
        release = RELEASE.split("\n  release:\n", 1)[1]
        self.assertRegex(release, r"needs: \[guard, publish, images, app\]")
        # A skipped app passes only when the tag holds none: a failed or skipped
        # build of an app that is there makes no release.
        self.assertIn("needs.guard.outputs.app != 'true' && needs.app.result == 'skipped'", release)
        self.assertIn("needs.publish.result == 'success' && needs.images.result == 'success'", release)
        self.assertIn("gh release create", release)
        self.assertEqual(RELEASE.count("gh release create"), 1)
        self.assertNotIn("gh release create", RELEASE.split("\n  release:\n", 1)[0])
        publish = RELEASE.split("\n  publish:\n", 1)[1].split("\n  smoke:\n", 1)[0]
        self.assertNotIn("contents: write", publish)

    def test_the_app_image_runs_on_both_architectures_before_it_is_pushed(self):
        smoke = RELEASE.split("\n  app-smoke:\n", 1)[1].split("\n  app:\n", 1)[0]
        self.assertIn("arch: [amd64, arm64]", smoke)
        self.assertIn("scripts/addon_smoke.sh", smoke)
        self.assertNotIn("push: true", smoke)
        # A platform set before setup-qemu makes it run its helper for a
        # machine it has not registered yet (exec format error).
        self.assertGreater(smoke.index("DOCKER_DEFAULT_PLATFORM:"), smoke.index("docker/setup-qemu-action"))
        app = RELEASE.split("\n  app:\n", 1)[1].split("\n  release:\n", 1)[0]
        self.assertIn("needs: [checksums, app-smoke, images]", app)
        self.assertIn("needs.app-smoke.result == 'success'", app)

    def test_a_manual_run_publishes_no_app_image(self):
        # The registry is the job's own unless a tag was pushed, and the login
        # and the attestation go with the tag; the signature is verified either
        # way, against this workflow's identity.
        app = RELEASE.split("\n  app:\n", 1)[1].split("\n  release:\n", 1)[0]
        self.assertIn("PUBLISH: ${{ github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v') }}", app)
        self.assertIn("base=localhost:5000/oxrtc", app)
        for action in ("docker/login-action", "actions/attest"):
            step = app[: app.index(action)].rsplit("\n      - ", 1)[-1] + app[app.index(action) :].split("\n      - ", 1)[0]
            self.assertIn("if: env.PUBLISH == 'true'", step, action)
        self.assertIn('cosign verify "$SIGNED"', app)
        self.assertIn('--certificate-identity "https://github.com/$GITHUB_WORKFLOW_REF"', app)

    def test_the_images_are_pushed_only_after_every_image_has_run(self):
        images = RELEASE.split("\n  images:\n", 1)[1].split("\n  app-smoke:\n", 1)[0]
        self.assertRegex(images, r"needs: \[checksums, smoke\]")
        self.assertIn("github.event_name == 'push'", images)
        smoke = RELEASE.split("\n  smoke:\n", 1)[1].split("\n  images:\n", 1)[0]
        self.assertIn("scripts/smoke_image.py", smoke)
        self.assertIn("load: true", smoke)
        self.assertIn("push: true", images)
        self.assertNotIn("push: true", smoke)

    def test_a_stable_version_is_also_latest_and_a_pre_release_is_not(self):
        tags = RELEASE.split("- name: Tags\n", 1)[1].split("- name: Build and push", 1)[0]
        self.assertRegex(tags, r"\*-\*\) ;;")
        self.assertIn("latest", tags)
        self.assertIn("-ffmpeg", tags)

    def test_the_32_bit_arm_builds_go_through_zig_and_the_others_do_not(self):
        matrix = dict(re.findall(r"- platform: (\S+)\n\s+os: \S+\n\s+target: \S+\n\s+builder: (\S+)", RELEASE))
        self.assertEqual(matrix, {"linux-amd64": "cargo", "linux-arm64": "cargo", "linux-armv7": "zigbuild",
                                  "linux-armv6": "zigbuild", "linux-386": "zigbuild", "windows-amd64": "cargo",
                                  "windows-386": "cargo", "windows-arm64": "cargo", "macos-arm64": "cargo",
                                  "macos-amd64": "cargo"})

    def test_the_zig_and_zigbuild_versions_are_release_local_s(self):
        documented = release.__doc__ or ""
        script = Path(release.__file__).read_text(encoding="utf-8")
        for tool in ("cargo-zigbuild", "ziglang", "ninja"):
            workflow_versions = re.findall(rf"{tool}(?:@|==)([\d.]+)", RELEASE)
            script_versions = re.findall(rf"{tool}(?:@|==)([\d.]+)", documented + script)
            self.assertTrue(workflow_versions, tool)
            self.assertEqual(set(workflow_versions), set(script_versions[:1]), tool)

    def test_the_archives_are_scanned_for_the_runner_s_paths_before_they_are_uploaded(self):
        build = RELEASE.split("\n  checksums:\n", 1)[0]
        self.assertLess(build.index("scripts/release_paths.py"), build.index("actions/upload-artifact"))


class SystemdDocTests(unittest.TestCase):
    def test_a_port_under_1024_needs_the_bounding_set_as_well_as_the_ambient_one(self):
        # The unit empties CapabilityBoundingSet: an ambient capability outside it
        # is dropped, so the documented drop-in must name both (measured under
        # systemd 257: the ambient line alone leaves the bind refused).
        unit = (ROOT / "packaging/systemd/oxrtc.service").read_text(encoding="utf-8")
        self.assertRegex(unit, r"(?m)^CapabilityBoundingSet=\s*$")
        docs = (ROOT / "docs/PACKAGING.md").read_text(encoding="utf-8")
        line = docs.split("- ports under 1024:", 1)[1].split("\n\n", 1)[0]
        self.assertIn("CapabilityBoundingSet=CAP_NET_BIND_SERVICE", line)
        self.assertIn("AmbientCapabilities=CAP_NET_BIND_SERVICE", line)


if __name__ == "__main__":
    unittest.main()
