#!/usr/bin/env python3
"""Fails if personal details are about to become public.

Usage: check-personal.py
           The tracked files, and the commits up to HEAD. With BASE set, only the
           commits since BASE. On a pull request, also its title and description.
       check-personal.py --packages PATH...
           What is going to be handed out: files or folders, searched for the
           folder paths of whoever built them.

No address or name is written here. It looks for the shape of one. What it
finds is not printed either, since the logs of a public repository are public.
"""
import json
import os
import re
import subprocess
import sys

# Mail that people get for themselves.
MAIL = re.compile(
    rb"[\w.+-]+@(gmail|googlemail|outlook|hotmail|live|icloud|me|mac|yahoo|proton|"
    rb"protonmail|aol|gmx)\.[a-z]{2,}(?:\.[a-z]{2})?\b",
    re.IGNORECASE,
)
# A home folder, with the name of whose it is.
HOME = re.compile(
    rb"(?:/Users/|/home/|[A-Za-z]:\\{1,2}Users\\{1,2}|/mnt/[a-z]/Users/)"
    rb"([A-Za-z0-9_][\w.-]*)"
)
# Made-up names used in examples and tests.
EXAMPLES = {"a", "me", "name", "someone", "user", "you"}
# The accounts that GitHub's own machines build under.
BUILDERS = {"runner", "runneradmin"}
# The addresses a commit may carry.
NO_REPLY = ("@users.noreply.github.com", "noreply@github.com", "noreply@anthropic.com")


def found(data, names_allowed, mail=True):
    """The kinds of personal detail in some bytes, each with its line."""
    problems = []
    if mail:
        for match in MAIL.finditer(data):
            problems.append((data.count(b"\n", 0, match.start()) + 1, "a personal email address"))
    for match in HOME.finditer(data):
        name = match.group(1).decode("utf-8", "replace").rstrip(".").lower()
        if name not in names_allowed:
            problems.append((data.count(b"\n", 0, match.start()) + 1, "somebody's home folder path"))
    return problems


def git(*arguments):
    return subprocess.run(["git", *arguments], check=True, capture_output=True).stdout


def read(path):
    with open(path, "rb") as file:
        return file.read()


def check_repository():
    problems = []
    for name in git("ls-files", "-z").split(b"\0"):
        path = os.fsdecode(name)
        if not os.path.isfile(path) or os.path.islink(path):
            continue
        # Other people's licence notices carry their authors' addresses.
        mail = not path.startswith("assets/licences/")
        for line, what in found(read(path), EXAMPLES | BUILDERS, mail):
            problems.append(f"{path}:{line}: {what}")
        for _, what in found(name, EXAMPLES | BUILDERS):
            problems.append(f"{path}: the file's name holds {what}")

    base = os.environ.get("BASE")
    commits = f"{base}..HEAD" if base else "HEAD"
    log = git("log", "-z", "--format=%H%x01%ae%x01%ce%x01%B", commits)
    for entry in filter(None, log.split(b"\0")):
        commit, author, committer, message = entry.split(b"\x01", 3)
        short = commit.decode()[:9]
        for role, address in (("author", author), ("committer", committer)):
            if not address.decode("utf-8", "replace").lower().endswith(NO_REPLY):
                problems.append(
                    f"commit {short}: the {role}'s address is not a no-reply one. "
                    "See https://github.com/settings/emails"
                )
        for _, what in found(message, EXAMPLES | BUILDERS):
            problems.append(f"commit {short}: the message holds {what}")

    event = os.environ.get("GITHUB_EVENT_PATH")
    if event:
        with open(event, encoding="utf-8") as file:
            pull = json.load(file).get("pull_request")
        if pull:
            text = f"{pull.get('title') or ''}\n{pull.get('body') or ''}".encode()
            for _, what in found(text, EXAMPLES | BUILDERS):
                problems.append(f"the pull request's title or description holds {what}")
    return problems


def check_packages(paths):
    problems = []
    files = []
    for path in paths:
        if os.path.isdir(path):
            for folder, _, names in os.walk(path):
                files.extend(os.path.join(folder, name) for name in names)
        elif os.path.isfile(path):
            files.append(path)
        else:
            problems.append(f"{path}: not there, so it was not checked")
    for path in files:
        if not os.path.islink(path):
            # Libraries made elsewhere carry their makers' addresses in their
            # licence notes, so only paths are looked for.
            count = len(found(read(path), EXAMPLES | BUILDERS, mail=False))
            if count:
                problems.append(f"{path}: somebody's home folder path, {count} times")
    return problems


def main():
    if sys.argv[1:2] == ["--packages"]:
        problems = check_packages(sys.argv[2:])
    else:
        problems = check_repository()
    for problem in dict.fromkeys(problems):
        print(problem)
    if problems:
        sys.exit("Personal details found. Take them out before this goes any further.")
    print("No personal details found.")


if __name__ == "__main__":
    main()
