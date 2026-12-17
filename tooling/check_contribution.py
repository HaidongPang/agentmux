"""Check contribution conventions from the commit hook and GitHub Actions."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys


COMMIT_SUBJECT = re.compile(
    r"(?:feat|fix|docs|refactor|perf|test|build|ci|chore|revert)"
    r"(?:\([a-z0-9]+(?:-[a-z0-9]+)*\))?!?: \S(?:[^\r\n]*\S)?"
)
WORK_BRANCH = re.compile(
    r"(?:feature|fix|docs|refactor|perf|test|build|ci|chore|revert)/"
    r"[a-z0-9]+(?:-[a-z0-9]+)*"
)
RELEASE_BRANCH = re.compile(
    r"release/v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)"
    r"(?:-[a-z0-9]+(?:[.-][a-z0-9]+)*)?"
)
PR_SECTIONS = ("Summary", "Related issue", "Validation", "OpenSpec and docs", "Compatibility")
ISSUE_SECTIONS = {
    "Bug": ("Environment", "Steps to reproduce", "Expected behavior", "Observed behavior"),
    "Proposal": ("Problem or goal", "Proposed change", "Acceptance criteria"),
}


class PolicyError(Exception):
    pass


def git(*args, input_text=None):
    return subprocess.check_output(["git", *args], input=input_text, text=True)


def ref_exists(ref):
    return subprocess.run(
        ["git", "cat-file", "-e", f"{ref}^{{commit}}"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    ).returncode == 0


def check_subject(subject, label):
    if not COMMIT_SUBJECT.fullmatch(subject):
        raise PolicyError(
            f"{label} must use a Conventional Commit subject such as fix(cli): resume sessions"
        )


def check_message(message, label):
    lines = message.rstrip("\n").splitlines()
    check_subject(lines[0] if lines else "", label)
    if len(lines) > 1 and lines[1]:
        raise PolicyError(f"Leave a blank line before the body of {label}.")


def check_commits(base, head):
    fields = git("log", "--reverse", "-z", "--format=%h%x00%B", f"{base}..{head}").split("\0")
    for revision, message in zip(fields[::2], fields[1::2]):
        check_message(message, f"Commit {revision}")


def check_branch(branch):
    if branch not in ("master", "develop") and not (
        WORK_BRANCH.fullmatch(branch) or RELEASE_BRANCH.fullmatch(branch)
    ):
        raise PolicyError("Use a branch name from CONTRIBUTING.md, such as feature/add-event-subscriptions.")


def check_no_openspec(revision):
    files = git("ls-tree", "-r", "--name-only", revision, "--", "openspec")
    history = git("log", "--full-history", "-1", "--format=%H", revision, "--", "openspec")
    if files or history:
        raise PolicyError("Keep openspec/ out of the tree and history of master and release branches.")


def check_tracked_files():
    ignored = git("ls-files", "-ci", "--exclude-per-directory=.gitignore", "--", ".", ":(exclude)openspec")
    if ignored:
        raise PolicyError("Remove tracked files that match .gitignore. OpenSpec has separate branch rules.")


def sections(body):
    markdown = re.sub(r"<!--.*?-->", "", (body or "").replace("\r\n", "\n"), flags=re.DOTALL)
    parts = re.split(r"^#{2,3}[ \t]+(.+?)[ \t]*$", markdown, flags=re.MULTILINE)
    return {heading.strip(): text.strip() for heading, text in zip(parts[1::2], parts[2::2])}


def check_sections(body, headings, required, label):
    fields = sections(body)
    missing = [heading for heading in headings if heading not in fields]
    empty = [
        heading for heading in required if fields.get(heading, "") in ("", "No response", "_No response_")
    ]
    if missing or empty:
        names = ", ".join(dict.fromkeys(missing + empty))
        raise PolicyError(f"Complete the {label.lower()} template. Check these sections: {names}")


def check_issue(issue):
    kind, _, summary = issue["title"].partition(": ")
    if kind not in ISSUE_SECTIONS or not summary.strip() or summary != summary.strip():
        raise PolicyError("Start the issue title with Bug: or Proposal: followed by a summary.")
    headings = ISSUE_SECTIONS[kind]
    check_sections(issue["body"], headings, headings, "Issue")


def check_pull_request(pr):
    branch = pr["head"]["ref"]
    target = pr["base"]["ref"]
    check_branch(branch)
    if target == "master" and not RELEASE_BRANCH.fullmatch(branch):
        raise PolicyError("Open pull requests to master from a release/v<version> branch.")
    if target == "develop" and branch != "master" and not WORK_BRANCH.fullmatch(branch):
        raise PolicyError("Open pull requests to develop from a working branch or synchronize from master.")
    check_subject(pr["title"], "Pull request title")
    check_sections(pr["body"], PR_SECTIONS, ("Summary", "Validation"), "Pull request")
    head = pr["head"]["sha"]
    if target == "master":
        check_no_openspec(head)
    check_commits(pr["base"]["sha"], head)


def check_push(event):
    if event.get("deleted"):
        return
    branch = event["ref"][len("refs/heads/"):]
    check_branch(branch)
    head = event["after"]
    if branch == "master" or RELEASE_BRANCH.fullmatch(branch):
        check_no_openspec(head)
    base = event["before"]
    if base == "0" * len(base):
        base = "origin/master"
        if WORK_BRANCH.fullmatch(branch) and ref_exists("origin/develop"):
            base = "origin/develop"
    elif not ref_exists(base):
        git("fetch", "--no-tags", "origin", base)
    check_commits(base, head)


def check_release():
    if subprocess.run(["git", "merge-base", "--is-ancestor", "HEAD", "origin/master"]).returncode:
        raise PolicyError("Create release tags from commits on master.")
    check_no_openspec("HEAD")
    check_tracked_files()


def check_ci():
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text(encoding="utf-8"))
    name = os.environ["GITHUB_EVENT_NAME"]
    if name == "push":
        check_push(event)
        if not event.get("deleted"):
            check_tracked_files()
    elif name == "pull_request":
        check_pull_request(event["pull_request"])
        check_tracked_files()
    elif name == "issues":
        check_issue(event["issue"])
    else:
        raise PolicyError("The contribution checker does not support this GitHub event.")


def main():
    args = sys.argv[1:]
    if len(args) == 2 and args[0] == "commit-message":
        message = Path(args[1]).read_text(encoding="utf-8")
        clean = git("stripspace", "--strip-comments", input_text=message)
        check_message(clean, "Commit")
    elif args == ["ci"]:
        check_ci()
    elif args == ["release"]:
        check_release()
    else:
        raise PolicyError("Usage: check_contribution.py commit-message FILE | ci | release")


if __name__ == "__main__":
    try:
        main()
    except PolicyError as error:
        raise SystemExit(str(error)) from None
