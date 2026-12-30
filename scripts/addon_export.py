#!/usr/bin/env python3
"""Writes the tree of the Home Assistant app repository for one release.

    python3 scripts/addon_export.py v0.3.1 out/

`packaging/home-assistant-addon/` is developed in this repository; users add a
repository of their own to Home Assistant, which holds only that tree. This
script makes it: `repository.yaml`, the README, and one folder per app (a folder
with a `config.yaml`), with each app's `version` set to the release's, its
`image` set to the published app image, and the `Dockerfile` arguments that name
a base or the oxrtc image pinned by digest. Nothing else is copied (the
generator's template is not an app), so no file of the export points outside its
app's folder. Text files are written with LF endings whatever the checkout used.

The digests are read from the registries with `docker buildx imagetools inspect`;
`--base-digest` and `--oxrtc-digest` give them instead (no Docker then).

Nothing is created, pushed or published: the commands the owner runs are printed
at the end.
"""

from __future__ import annotations

import argparse
import json
import posixpath
import re
import subprocess
import sys
from pathlib import Path
from typing import Callable

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "packaging" / "home-assistant-addon"
APP_IMAGE = "ghcr.io/iyotee/oxrtc-app"
OXRTC_IMAGE = "ghcr.io/iyotee/oxrtc"
# The repository's own files beside the app folders, both required.
ROOT_FILES = ("repository.yaml", "README.md")
# Copied byte for byte; everything else is text and written with LF endings.
BINARY_SUFFIXES = (".png", ".jpg", ".jpeg", ".ico", ".webp")

TAG = re.compile(r"v(\d+\.\d+\.\d+(?:-[0-9A-Za-z][0-9A-Za-z.]*)?)\Z")
DIGEST = re.compile(r"sha256:[0-9a-f]{64}\Z")


class ExportError(Exception):
    """A tree the export refuses; the message says which file and why."""


def version_of(tag: str) -> str:
    match = TAG.match(tag)
    if match is None:
        raise ExportError(f"not a release tag (vX.Y.Z): {tag!r}")
    return match.group(1)


def apps_of(source: Path) -> list[Path]:
    """The app folders: the direct ones with a `config.yaml`."""
    return sorted(path.parent for path in source.glob("*/config.yaml") if path.parent.name != "template")


def files_of(folder: Path) -> list[Path]:
    found = []
    for path in sorted(folder.rglob("*")):
        if path.is_symlink():
            raise ExportError(f"a symbolic link is not exported: {path}")
        if path.is_file() and "__pycache__" not in path.parts:
            found.append(path)
    return found


def content_of(path: Path) -> bytes:
    data = path.read_bytes()
    if path.suffix.lower() in BINARY_SUFFIXES:
        return data
    return data.replace(b"\r\n", b"\n")


def top_level(config: str, key: str) -> str | None:
    """A top-level scalar of a `config.yaml`, unquoted."""
    match = re.search(rf"^{key}:[ \t]*(.*?)[ \t]*(?:#.*)?$", config, re.MULTILINE)
    if match is None:
        return None
    return match.group(1).strip("\"'")


def set_top_level(config: str, key: str, value: str) -> str:
    """Sets `key: "value"` at the top level, replacing the line that has it."""
    line = f'{key}: "{value}"'
    pattern = re.compile(rf"^{key}:.*$", re.MULTILINE)
    if pattern.search(config):
        return pattern.sub(lambda _: line, config, count=1)
    return config.rstrip("\n") + "\n" + line + "\n"


def arg_default(dockerfile: str, name: str) -> str:
    match = re.search(rf"^ARG[ \t]+{name}=(\S+)[ \t]*$", dockerfile, re.MULTILINE)
    if match is None:
        raise ExportError(f"the Dockerfile has no `ARG {name}=<image>` to pin")
    return match.group(1)


def set_arg(dockerfile: str, name: str, value: str) -> str:
    return re.sub(rf"^ARG[ \t]+{name}=.*$", lambda _: f"ARG {name}={value}", dockerfile, flags=re.MULTILINE)


def outside_the_folder(dockerfile: str) -> list[str]:
    """The `COPY` and `ADD` sources that leave the build context (the folder)."""
    bad = []
    logical = re.sub(r"\\\n", " ", dockerfile)
    for line in logical.splitlines():
        words = line.split()
        if not words or words[0].upper() not in ("COPY", "ADD"):
            continue
        arguments = words[1:]
        from_stage = any(word.startswith("--from=") for word in arguments)
        arguments = [word for word in arguments if not word.startswith("--")]
        if from_stage or (arguments and arguments[0].startswith("<<")):
            continue
        for source in arguments[:-1]:
            source = source.strip('[]",')
            if "://" in source:
                continue
            if posixpath.normpath(source.lstrip("/")).split("/")[0] == "..":
                bad.append(line.strip())
    return bad


def registry_digest(image: str) -> str:
    """The digest of an image's manifest, as the registry answers it. The whole
    manifest is asked for as JSON: a buildx such as Debian's 0.13 prints its
    default report for a template that starts with `{{.Manifest`."""
    done = subprocess.run(
        ["docker", "buildx", "imagetools", "inspect", image, "--format", "{{json .Manifest}}"],
        check=False, capture_output=True, text=True, timeout=120,
    )
    try:
        digest = str(json.loads(done.stdout)["digest"])
    except (ValueError, KeyError, TypeError):
        digest = ""
    if done.returncode != 0 or not DIGEST.match(digest):
        raise ExportError(f"no digest for {image}: {done.stderr.strip()[-300:]}")
    return digest


def pinned_dockerfile(
    text: str, version: str, base_digest: str | None, oxrtc_digest: str | None, resolve: Callable[[str], str],
) -> str:
    base = arg_default(text, "BUILD_FROM")
    arg_default(text, "OXRTC_IMAGE")
    name = base.split("@", 1)[0]
    if base_digest:
        base = f"{name}@{base_digest}"
    elif "@" not in base:
        base = f"{name}@{resolve(name)}"
    oxrtc_digest = oxrtc_digest or resolve(f"{OXRTC_IMAGE}:{version}-ffmpeg")
    text = set_arg(text, "BUILD_FROM", base)
    return set_arg(text, "OXRTC_IMAGE", f"{OXRTC_IMAGE}@{oxrtc_digest}")


def export(
    tag: str,
    out: Path,
    source: Path = SOURCE,
    base_digest: str | None = None,
    oxrtc_digest: str | None = None,
    resolve: Callable[[str], str] = registry_digest,
) -> list[str]:
    """Writes the repository into `out` (absent or empty) and returns the paths
    written, relative to it. Everything is read and checked before the first
    file is written, so a refusal leaves `out` as it was."""
    version = version_of(tag)
    for digest in (base_digest, oxrtc_digest):
        if digest is not None and not DIGEST.match(digest):
            raise ExportError(f"not a digest (sha256:<64 hex>): {digest!r}")
    if out.exists() and (not out.is_dir() or any(out.iterdir())):
        raise ExportError(f"{out} exists and is not an empty folder")

    tree: dict[str, bytes] = {}
    for name in ROOT_FILES:
        if not (source / name).is_file():
            raise ExportError(f"{source / name} is missing")
        tree[name] = content_of(source / name)

    apps = apps_of(source)
    if not apps:
        raise ExportError(f"no app (a folder with a config.yaml) in {source}")
    for app in apps:
        for path in files_of(app):
            tree[path.relative_to(source).as_posix()] = content_of(path)

        config = tree[f"{app.name}/config.yaml"].decode("utf-8")
        slug = top_level(config, "slug")
        if slug != app.name:
            raise ExportError(f"{app.name}/config.yaml: slug {slug!r} is not the folder's name")
        config = set_top_level(set_top_level(config, "version", version), "image", APP_IMAGE)
        tree[f"{app.name}/config.yaml"] = config.encode("utf-8")

        dockerfile = f"{app.name}/Dockerfile"
        if dockerfile in tree:
            text = tree[dockerfile].decode("utf-8")
            outside = outside_the_folder(text)
            if outside:
                raise ExportError(f"{dockerfile} reads outside its folder: {outside[0]}")
            text = pinned_dockerfile(text, version, base_digest, oxrtc_digest, resolve)
            tree[dockerfile] = text.encode("utf-8")

    for name, data in tree.items():
        target = out / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)
    return sorted(tree)


def owner_commands(tag: str, out: Path) -> str:
    return f"""Nothing was created or pushed. To publish, once the release {tag} is out:
  1. Make the ghcr.io package public: GitHub, your packages, oxrtc-app, Package settings.
  2. Check the image's signature:
       cosign verify {APP_IMAGE}:{tag.removeprefix("v")} \\
         --certificate-identity https://github.com/iyotee/oxrtc/.github/workflows/release.yml@refs/tags/{tag} \\
         --certificate-oidc-issuer https://token.actions.githubusercontent.com
  3. Create the repository (once): gh repo create <owner>/<repository> --public
  4. Push this export (into a clone of it, its old files removed):
       git clone https://github.com/<owner>/<repository>.git repo
       cp -r {out.as_posix()}/. repo/
       git -C repo add -A && git -C repo commit -m "{tag}" && git -C repo push
  5. In Home Assistant: Settings, Apps, the store's menu, Repositories, add the URL."""


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("tag", help="the release, e.g. v0.3.1")
    parser.add_argument("out", type=Path, help="the folder to write (absent or empty)")
    parser.add_argument("--source", type=Path, default=SOURCE, help="the apps' folder (default: packaging/home-assistant-addon)")
    parser.add_argument("--base-digest", help="sha256:... of the app's base image")
    parser.add_argument("--oxrtc-digest", help=f"sha256:... of {OXRTC_IMAGE}:<version>-ffmpeg")
    args = parser.parse_args(argv)
    try:
        written = export(args.tag, args.out, args.source, args.base_digest, args.oxrtc_digest)
    except (ExportError, UnicodeDecodeError, OSError, subprocess.SubprocessError) as error:
        print(f"addon_export: {error}", file=sys.stderr)
        return 1
    print("\n".join(written))
    print(owner_commands(args.tag, args.out))
    return 0


if __name__ == "__main__":
    sys.exit(main())
