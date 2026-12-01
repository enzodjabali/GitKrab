import re
import subprocess
import sys

GROUPS = (("feat", "Features"), ("fix", "Bug Fixes"))
SUBJECT = re.compile(r"^(feat|fix)\(#(\d+)\): (.+)$")
EMPTY = "_No feature or fix in this release._"


def git(*arguments):
    return subprocess.run(["git", *arguments], capture_output=True, text=True, check=True).stdout


def previous_version(tag):
    result = subprocess.run(
        ["git", "describe", "--tags", "--abbrev=0", "--match", "[0-9]*", f"{tag}^"],
        capture_output=True,
        text=True,
    )
    return result.stdout.strip() if result.returncode == 0 else None


def notes(tag):
    previous = previous_version(tag)
    revisions = f"{previous}..{tag}" if previous else tag
    entries = {kind: [] for kind, _ in GROUPS}
    for subject in git("log", "--reverse", "--merges", "--format=%s", revisions).splitlines():
        match = SUBJECT.match(subject)
        if match:
            kind, ticket, title = match.groups()
            entries[kind].append(f"- {title[:1].upper()}{title[1:]} (#{ticket})")
    sections = [f"## {heading}\n\n" + "\n".join(entries[kind]) for kind, heading in GROUPS if entries[kind]]
    return "\n\n".join(sections) if sections else EMPTY


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: release-notes.py <tag>")
    print(notes(sys.argv[1]))
