"""Write user-facing notes from commit subjects or Changelog: trailers."""
import argparse
from pathlib import Path
import re
import subprocess

VERSION = re.compile(r"v(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-[A-Za-z0-9]+(?:[.-][A-Za-z0-9]+)*)?")
GROUPS = {"feat": "新增", "fix": "修复", "perf": "性能", "docs": "文档", "other": "更新"}


def git(*args):
    return subprocess.check_output(["git", *args]).decode("utf-8").strip()


def notes(ref, version):
    commit = git("rev-parse", "--verify", ref + "^{commit}")
    tags = {}
    for tag in git("tag", "--sort=version:refname", "--list", "v*").splitlines():
        if VERSION.fullmatch(tag) and ("-" not in tag or "-" in version):
            tags[git("rev-parse", "--verify", tag + "^{commit}")] = tag
    previous = next((tags[sha] for sha in git("rev-list", "--first-parent", commit).splitlines()[1:]
                     if sha in tags), None)
    revision = f"{previous}..{commit}" if previous else commit
    sections = {kind: [] for kind in GROUPS}
    for record in git("log", "--reverse", "--no-merges", "--format=%s%x00%b%x1e", revision).split("\x1e"):
        if "\x00" not in record:
            continue
        subject, body = record.strip("\n").split("\x00", 1)
        match = re.fullmatch(r"(feat|fix|perf|docs)(?:\([^)]+\))?!?: (.+)", subject)
        explicit = re.findall(r"(?im)^changelog:[ \t]*([^\r\n]+)", body)
        entries = sections[match[1] if match else "other"]
        for line in explicit or ([match[2]] if match else []):
            line = line.strip()
            if line and line.lower() != "skip":
                line = re.sub(r"([\\<>`@\[\]])", r"\\\1", line)
                if line not in entries:
                    entries.append(line)
    lines = [f"# JadeMarkdown {version}", "", f"提交：`{commit[:12]}`"]
    if previous:
        lines.append(f"对比版本：`{previous}`")
    for kind, entries in sections.items():
        if entries:
            lines += ["", f"## {GROUPS[kind]}", "", *[f"- {line}" for line in entries]]
    if not any(sections.values()):
        lines += ["", "没有带公开更新说明的变更。"]
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--ref", default="HEAD")
    parser.add_argument("--version", required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.version != "preview":
        if not VERSION.fullmatch(args.version):
            parser.error("expected preview or vMAJOR.MINOR.PATCH[-prerelease]")
        if git("rev-parse", "--verify", args.version + "^{commit}") != git(
            "rev-parse", "--verify", args.ref + "^{commit}"
        ):
            parser.error("tag does not point to the build commit")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(notes(args.ref, args.version), encoding="utf-8", newline="\n")
