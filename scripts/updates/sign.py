#!/usr/bin/env python3
"""Prepare and sign the updater bundle produced on this release runner."""

import argparse
import os
from pathlib import Path
import subprocess
import tarfile

from generate_manifest import bundles


def normalize_bundle(directory, canonical_name):
    """Move cargo-packager's `<stem>-app_...` output to the canonical `<stem>_...` filename."""
    stem, sep, rest = canonical_name.partition("_")
    bundle = directory / canonical_name
    if not sep:
        return bundle
    packaged = directory / f"{stem}-app_{rest}"
    if packaged.is_file():
        if bundle.exists():
            bundle.unlink()
        packaged.rename(bundle)
    return bundle


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True)
    parser.add_argument("--platform", required=True)
    parser.add_argument("--tag", default=os.environ.get("PIXIVIEW_RELEASE_TAG"))
    args = parser.parse_args()
    if not args.tag:
        parser.error("Provide --tag or set PIXIVIEW_RELEASE_TAG")

    version = args.tag.removeprefix("v")
    name, _ = bundles(version)[args.platform]
    directory = Path("target") / args.target / "release"

    if args.platform.startswith("macos-"):
        bundle = directory / name
        app_bundle = directory / "Pixiview.app"
        if not app_bundle.is_dir():
            raise FileNotFoundError(app_bundle)
        with tarfile.open(bundle, "w:gz") as archive:
            archive.add(app_bundle, arcname="Pixiview.app")
    else:
        bundle = normalize_bundle(directory, name)

    if not bundle.is_file():
        raise FileNotFoundError(bundle)
    subprocess.run(["cargo", "packager", "signer", "sign", str(bundle)], check=True)


if __name__ == "__main__":
    main()
