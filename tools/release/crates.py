"""Verify staged crate contents or publish from the explicitly enabled CI job."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tarfile
import time
import tomllib
from urllib.error import HTTPError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[2]
MAIN = "jade-markdown"
LINUX = "jade-markdown-accesskit-unix"
WINDOWS = "jade-markdown-accesskit-windows"
MANIFESTS = {
    MAIN: ROOT / "Cargo.toml",
    LINUX: ROOT / "platform/linux/vendor/accesskit_unix/Cargo.toml",
    WINDOWS: ROOT / "platform/windows/vendor/accesskit_windows/Cargo.toml",
}


def read_manifests():
    packages = {name: tomllib.loads(path.read_text(encoding="utf-8"))["package"]
                for name, path in MANIFESTS.items()}
    for name, package in packages.items():
        if package["name"] != name or package.get("publish") != ["crates-io"]:
            raise SystemExit(f"{name}: unexpected package identity or publish registry")
    if packages[MAIN].get("license") != "MIT" or not (ROOT / "LICENSE").is_file():
        raise SystemExit("JadeMarkdown requires the approved MIT LICENSE.")
    tag = os.environ.get("GITHUB_REF", "")
    if tag.startswith("refs/tags/") and tag != f"refs/tags/v{packages[MAIN]['version']}":
        raise SystemExit("Git tag must match the JadeMarkdown package version.")
    return {name: item["version"] for name, item in packages.items()}


def verify_archives(directory, versions):
    manifests = {MAIN: {}, LINUX: {}, WINDOWS: {}}
    metadata = {"Cargo.toml", "Cargo.toml.orig", "Cargo.lock", ".cargo_vcs_info.json", "README.md",
                "LICENSE", "LICENSE.marknative", "LICENSE-APACHE", "LICENSE-MIT",
                "LICENSE.chromium", "PATCH.md", "PATCHES.md"}
    native_sources = ("platform/linux/accessibility/", "platform/windows/accessibility/")
    native_files = {"platform/mod.rs", "platform/linux/mod.rs", "platform/windows/mod.rs",
                    "platform/windows/clipboard.rs", "examples/code-samples.md"}
    for name, version in versions.items():
        prefix = f"{name}-{version}/"
        archive = directory / f"{name}-{version}.crate"
        with tarfile.open(archive, "r:gz") as crate:
            files = set()
            for item in crate:
                path = item.name.removeprefix(prefix)
                allowed = path in metadata or (path.startswith("src/") and path.endswith(".rs"))
                if name == MAIN:
                    allowed |= (path in native_files or path == "src/core/README.md"
                                or (path.startswith(native_sources) and path.endswith(".rs")))
                if (not item.name.startswith(prefix) or not item.isfile()
                        or ".." in Path(path).parts or not allowed):
                    raise SystemExit(f"Unexpected {name} archive entry: {item.name}")
                files.add(path)
            required = {"Cargo.toml", "Cargo.lock", "src/lib.rs"}
            required |= {"LICENSE", "LICENSE.marknative"} if name == MAIN else {"LICENSE-MIT", "LICENSE-APACHE"}
            if not required <= files:
                raise SystemExit(f"Missing {name} archive files: {required - files}")
            manifests[name] = tomllib.loads(crate.extractfile(prefix + "Cargo.toml").read().decode())
        print(f"Verified {archive.name}: {len(files)} files")
    for target, alias, package in (
        ('cfg(windows)', "accesskit_windows", WINDOWS),
        ('cfg(target_os = "linux")', "accesskit_unix", LINUX),
    ):
        dep = manifests[MAIN]["target"][target]["dependencies"][alias]
        if (dep.get("package"), dep.get("version"), dep.get("path")) != (
                package, "=" + versions[package], None):
            raise SystemExit(f"Unexpected registry binding for {alias}: {dep}")


def indexed(name, version):
    url = f"https://index.crates.io/{name[:2]}/{name[2:4]}/{name}"
    try:
        with urlopen(Request(url, headers={"Cache-Control": "no-cache"}), timeout=20) as response:
            entries = [json.loads(line) for line in response]
    except HTTPError as error:
        if error.code == 404:
            return False
        raise
    for entry in entries:
        if entry["vers"] == version:
            if entry["yanked"]:
                raise SystemExit(f"{name}@{version} is yanked; use an approved new version.")
            return True
    return False


def wait_index(name, version):
    for _ in range(18):
        if indexed(name, version):
            return
        time.sleep(10)
    raise SystemExit(f"Timed out waiting for crates.io index: {name}@{version}")


def publish_ci(name, versions):
    # Manual first registration uses an ephemeral local token outside this workflow.
    if (os.environ.get("GITHUB_REPOSITORY") != "JadeViewDocs/JadeMarkdown"
            or os.environ.get("GITHUB_REF") != f"refs/tags/v{versions[MAIN]}"
            or os.environ.get("JADE_CRATES_TRUSTED_PUBLISHING") != "true"
            or not os.environ.get("CARGO_REGISTRY_TOKEN")):
        raise SystemExit("Only an enabled JadeMarkdown release tag with a Trusted Publishing token may publish here.")
    if name == MAIN:
        for fork in (WINDOWS, LINUX):
            wait_index(fork, versions[fork])
    if indexed(name, versions[name]):
        print(f"Already indexed: {name}@{versions[name]}")
        return
    cmd = ["cargo", "publish", "--locked", "--registry", "crates-io", "-p", name]
    if name == MAIN:
        cmd += ["--features", "prebuilt-only,linux-accessibility"]
    subprocess.run(cmd, cwd=ROOT, check=True)
    wait_index(name, versions[name])


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--verify-archives", type=Path)
    group.add_argument("--publish-ci", choices=MANIFESTS)
    args = parser.parse_args()
    versions = read_manifests()
    if args.verify_archives:
        verify_archives(args.verify_archives, versions)
    elif args.publish_ci:
        publish_ci(args.publish_ci, versions)
