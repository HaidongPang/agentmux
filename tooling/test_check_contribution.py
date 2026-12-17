"""Exercise the hook and CI checker against a Git repository."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


class ContributionChecks(unittest.TestCase):
    def setUp(self):
        workspace = tempfile.TemporaryDirectory()
        self.addCleanup(workspace.cleanup)
        self.repo = Path(workspace.name)
        self.git("init", "--quiet", "--initial-branch=master")
        self.git("config", "user.name", "AgentMux Test")
        self.git("config", "user.email", "test@example.com")
        self.git("config", "commit.gpgSign", "false")
        self.git("config", "core.hooksPath", ".git/hooks")
        (self.repo / ".gitignore").write_text("/openspec/\n/target/\n", encoding="utf-8")
        self.git("add", ".gitignore")
        self.git("commit", "-qm", "Legacy initial commit")
        self.base = self.revision()
        self.git("update-ref", "refs/remotes/origin/master", self.base)

    def git(self, *args, check=True):
        return subprocess.run(
            ["git", *args], cwd=self.repo, capture_output=True, text=True, check=check
        )

    def revision(self):
        return self.git("rev-parse", "HEAD").stdout.strip()

    def check(self, name, payload):
        event = self.repo / "event.json"
        event.write_text(json.dumps(payload), encoding="utf-8")
        return subprocess.run(
            [sys.executable, str(ROOT / "tooling/check_contribution.py"), "ci"],
            cwd=self.repo,
            env=dict(os.environ, GITHUB_EVENT_NAME=name, GITHUB_EVENT_PATH=str(event)),
            capture_output=True,
            text=True,
        )

    def push(self, branch, before=None):
        return self.check(
            "push",
            {"ref": f"refs/heads/{branch}", "before": before or self.base, "after": self.revision()},
        )

    def release(self):
        return subprocess.run(
            [sys.executable, str(ROOT / "tooling/check_contribution.py"), "release"],
            cwd=self.repo,
            capture_output=True,
            text=True,
        )

    def test_hook_and_ci_validate_the_same_commit_subject(self):
        (self.repo / "tooling").mkdir()
        (self.repo / ".githooks").mkdir()
        shutil.copy2(ROOT / "tooling/check_contribution.py", self.repo / "tooling")
        shutil.copy2(ROOT / ".githooks/commit-msg", self.repo / ".githooks")
        self.git("config", "core.hooksPath", ".githooks")
        denied = self.git("commit", "--allow-empty", "-m", "Fix it", check=False)
        self.assertNotEqual(denied.returncode, 0)
        self.assertIn("Conventional Commit", denied.stderr)
        self.git("commit", "--allow-empty", "-qm", "fix(cli): restore the session")
        checked = self.push("fix/restore-session", "0" * 40)
        self.assertEqual(checked.returncode, 0, checked.stderr)
        checked = self.push("fix/Restore-Session", "0" * 40)
        self.assertNotEqual(checked.returncode, 0)
        self.assertIn("branch name", checked.stderr)
        self.git("commit", "--allow-empty", "--no-verify", "-qm", "Fix it")
        checked = self.push("fix/restore-session")
        self.assertNotEqual(checked.returncode, 0)
        self.assertIn("Conventional Commit", checked.stderr)

    def test_openspec_is_allowed_in_development_and_rejected_in_master_history(self):
        self.git("switch", "-qc", "develop")
        spec = self.repo / "openspec" / "design.md"
        spec.parent.mkdir()
        spec.write_text("# Design\n", encoding="utf-8")
        self.git("add", "-f", "openspec")
        self.git("commit", "-qm", "docs(spec): describe the design")
        development = self.push("develop", "0" * 40)
        self.assertEqual(development.returncode, 0, development.stderr)
        self.git("rm", "openspec/design.md")
        self.git("commit", "-qm", "chore(spec): remove the design")
        self.assertEqual(self.git("ls-tree", "HEAD", "--", "openspec").stdout, "")
        master = self.push("master")
        self.assertNotEqual(master.returncode, 0)
        self.assertIn("tree and history", master.stderr)
        release = self.push("release/v0.2.0", "0" * 40)
        self.assertNotEqual(release.returncode, 0)
        self.assertIn("tree and history", release.stderr)
        tag = self.release()
        self.assertNotEqual(tag.returncode, 0)
        self.assertIn("on master", tag.stderr)
        self.git("update-ref", "refs/remotes/origin/master", self.revision())
        tag = self.release()
        self.assertNotEqual(tag.returncode, 0)
        self.assertIn("tree and history", tag.stderr)

    def test_tracked_build_output_is_rejected(self):
        output = self.repo / "target" / "agentmux"
        output.parent.mkdir()
        output.write_text("Build output", encoding="utf-8")
        self.git("add", "-f", "target")
        self.git("commit", "-qm", "build: stage an executable")
        checked = self.push("build/stage-executable")
        self.assertNotEqual(checked.returncode, 0)
        self.assertIn("match .gitignore", checked.stderr)

    def test_release_pull_request_validates_target_branch_title_and_body(self):
        self.git("switch", "-qc", "release/v0.2.0-rc.1")
        self.git("commit", "--allow-empty", "-qm", "build(release): prepare version 0.2.0")
        pr = {
            "title": "build(release): prepare version 0.2.0",
            "body": (
                "## Summary\nPrepare version 0.2.0.\n## Related issue\n\n"
                "## Validation\nWorkspace tests passed.\n## OpenSpec and docs\n\n## Compatibility\n"
            ),
            "head": {"ref": "release/v0.2.0-rc.1", "sha": self.revision()},
            "base": {"ref": "master", "sha": self.base},
        }
        checked = self.check("pull_request", {"pull_request": pr})
        self.assertEqual(checked.returncode, 0, checked.stderr)
        pr["title"] = "Prepare release"
        checked = self.check("pull_request", {"pull_request": pr})
        self.assertNotEqual(checked.returncode, 0)
        self.assertIn("Conventional Commit", checked.stderr)
        pr["title"] = "build(release): prepare version 0.2.0"
        pr["body"] = pr["body"].replace("Workspace tests passed.", "<!-- Results -->")
        checked = self.check("pull_request", {"pull_request": pr})
        self.assertNotEqual(checked.returncode, 0)
        self.assertIn("Validation", checked.stderr)
        pr["head"]["ref"] = "develop"
        checked = self.check("pull_request", {"pull_request": pr})
        self.assertNotEqual(checked.returncode, 0)
        self.assertIn("release/v", checked.stderr)

    def test_issue_forms_require_real_content(self):
        issue = {
            "title": "Bug: The session observer reconnects twice",
            "body": (
                "### Environment\nAgentMux 0.1.0 on Linux\n"
                "### Steps to reproduce\nClose and reopen the socket.\n"
                "### Expected behavior\nReconnect once.\n"
                "### Observed behavior\nTwo reconnect events.\n"
            ),
        }
        checked = self.check("issues", {"issue": issue})
        self.assertEqual(checked.returncode, 0, checked.stderr)
        issue["body"] = issue["body"].replace("Reconnect once.", "_No response_")
        checked = self.check("issues", {"issue": issue})
        self.assertNotEqual(checked.returncode, 0)
        self.assertIn("Expected behavior", checked.stderr)
        issue = {
            "title": "Proposal: Add a session summary",
            "body": (
                "### Problem or goal\nShow the latest state.\n"
                "### Proposed change\nAdd a summary column.\n"
                "### Acceptance criteria\nThe table displays it.\n"
            ),
        }
        checked = self.check("issues", {"issue": issue})
        self.assertEqual(checked.returncode, 0, checked.stderr)


if __name__ == "__main__":
    unittest.main()
