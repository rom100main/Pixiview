#!/usr/bin/env python3
"""Validate signed release bundles and generate the Pixiview updater manifest."""

import argparse
import base64
from collections import Counter
from datetime import datetime, timezone
import json
from pathlib import Path
import re
import subprocess
import tempfile

PUBLIC_KEY = Path(__file__).with_name("public-key.txt")
STABLE_TAG = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")
UPDATER_SUFFIXES = (".AppImage", ".app.tar.gz", "-setup.exe", ".sig")


def bundles(version):
    return {
        "macos-aarch64": (f"pixiview_{version}_aarch64.app.tar.gz", "app"),
        "windows-x86_64": (f"pixiview_{version}_x64-setup.exe", "nsis"),
        "windows-aarch64": (f"pixiview_{version}_arm64-setup.exe", "nsis"),
        "linux-x86_64": (f"pixiview_{version}_x86_64.AppImage", "appimage"),
        "linux-aarch64": (f"pixiview_{version}_aarch64.AppImage", "appimage"),
    }


def read_public_key(public_key=PUBLIC_KEY):
    for line in public_key.read_text(encoding="utf-8").splitlines():
        stripped = line.strip()
        if stripped and not stripped.startswith("#"):
            return stripped
    raise ValueError(
        f"No updater public key configured in {public_key}. "
        "Generate a minisign keypair and commit the base64 public key."
    )


def gh_json(*args):
    return json.loads(subprocess.check_output(["gh", *args], text=True))


def latest_signed_release(releases):
    candidates = []
    for release in releases:
        match = STABLE_TAG.fullmatch(release["tag_name"])
        if not match or release["draft"] or release["prerelease"]:
            continue
        if not any(asset["name"].endswith(".sig") for asset in release["assets"]):
            continue
        version = tuple(map(int, match.groups()))
        candidates.append((version, release))
    return max(candidates, key=lambda item: item[0])[1] if candidates else None


def verify_signature(bundle, encoded_signature, public_key=PUBLIC_KEY):
    encoded_key = read_public_key(public_key)
    with tempfile.TemporaryDirectory() as temporary:
        key = Path(temporary) / "key.pub"
        signature = Path(temporary) / "bundle.sig"
        key.write_bytes(base64.b64decode(encoded_key, validate=True))
        decoded_signature = base64.b64decode(encoded_signature, validate=True)
        lines = decoded_signature.decode("utf-8").splitlines()
        if len(lines) < 3 or not lines[2].endswith(f"\tfile:{bundle.name}"):
            raise ValueError(f"Signature filename mismatch: {bundle.name}")
        signature.write_bytes(decoded_signature)
        subprocess.run(
            ["minisign", "-V", "-q", "-p", str(key), "-m", str(bundle), "-x", str(signature)],
            check=True,
        )


def validate_and_build(version, pub_date, assets_by_name, directory, public_key=PUBLIC_KEY):
    expected = bundles(version)
    required = {name + suffix for name, _ in expected.values() for suffix in ("", ".sig")}
    counts = Counter(assets_by_name.keys())
    for name in sorted(required):
        if counts[name] != 1:
            raise ValueError(f"Expected {name}, found {counts[name]}")
    for name in sorted(counts):
        if name.endswith(UPDATER_SUFFIXES) and name not in required:
            raise ValueError(f"Unexpected updater asset: {name}")

    platforms = {}
    for platform, (name, format_name) in expected.items():
        bundle = directory / name
        if not bundle.is_file():
            raise FileNotFoundError(bundle)
        expected_size = assets_by_name[name]["size"]
        actual_size = bundle.stat().st_size
        if actual_size != expected_size or actual_size == 0:
            raise ValueError(f"Asset size mismatch: {name}")
        signature = (directory / f"{name}.sig").read_text(encoding="utf-8").strip()
        verify_signature(bundle, signature, public_key)
        platforms[platform] = {
            "url": assets_by_name[name]["browser_download_url"],
            "signature": signature,
            "format": format_name,
        }
    return {"version": version, "pub_date": pub_date, "platforms": platforms}


def generate_from_local(repository, tag, directory, public_key=PUBLIC_KEY):
    if not STABLE_TAG.fullmatch(tag):
        raise ValueError(f"Tag does not match vX.Y.Z: {tag}")
    version = tag.removeprefix("v")
    assets_by_name = {
        path.name: {
            "size": path.stat().st_size,
            "browser_download_url": f"https://github.com/{repository}/releases/download/{tag}/{path.name}",
        }
        for path in directory.iterdir()
        if path.is_file()
    }
    pub_date = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    return validate_and_build(version, pub_date, assets_by_name, directory, public_key)


def generate_from_release(release, directory, public_key=PUBLIC_KEY):
    version = release["tag_name"].removeprefix("v")
    counts = Counter(asset["name"] for asset in release["assets"])
    for name, count in counts.items():
        if name.endswith(UPDATER_SUFFIXES) and count != 1:
            raise ValueError(f"Duplicate updater asset: {name}")
    assets_by_name = {asset["name"]: asset for asset in release["assets"]}
    return validate_and_build(version, release["published_at"], assets_by_name, directory, public_key)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--tag", help="Validate local assets for this release tag")
    parser.add_argument("--assets", type=Path, help="Directory containing release assets")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()

    if args.tag:
        if args.assets is None:
            parser.error("--tag requires --assets")
        manifest = generate_from_local(args.repository, args.tag, args.assets)
    else:
        pages = gh_json("api", "--paginate", "--slurp", f"repos/{args.repository}/releases?per_page=100")
        releases = [release for page in pages for release in page]
        release = latest_signed_release(releases)
        if release is None:
            manifest = {"version": "0.0.0", "platforms": {}}
        else:
            with tempfile.TemporaryDirectory() as temporary:
                directory = args.assets or Path(temporary)
                if args.assets is None:
                    subprocess.run(
                        [
                            "gh", "release", "download", release["tag_name"],
                            "--repo", args.repository,
                            "--dir", str(directory),
                            "--pattern", "*.AppImage",
                            "--pattern", "*.app.tar.gz",
                            "--pattern", "*-setup.exe",
                            "--pattern", "*.sig",
                        ],
                        check=True,
                    )
                manifest = generate_from_release(release, directory)

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
