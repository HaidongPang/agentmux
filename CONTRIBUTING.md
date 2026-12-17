# Contributing to AgentMux

Follow this guide for all code and documentation contributions. Write repository content, commits, issues, and pull requests in English. See [AGENTS.md](AGENTS.md) for architecture, API, and implementation rules.

## Set up the commit hook

Run this once in your checkout.

```sh
git config --local core.hooksPath .githooks
```

The `commit-msg` hook uses Python 3 to check the proposed message before Git records it. GitHub Actions applies the same rules to pushed commits and pull requests. Use the repository's CI results when reviewing a contribution.

## Branches

| Branch | Purpose | Start from | Pull request target |
| --- | --- | --- | --- |
| `master` | Stable source and releases | | |
| `develop` | Ongoing integration of code and OpenSpec | `master` | |
| `feature/<slug>` | New functionality | `develop` | `develop` |
| `fix/<slug>` | Bug fixes | `develop` | `develop` |
| `docs/<slug>`, `refactor/<slug>`, `perf/<slug>`, `test/<slug>`, `build/<slug>`, `ci/<slug>`, `chore/<slug>`, `revert/<slug>` | Focused maintenance | `develop` | `develop` |
| `release/v<major>.<minor>.<patch>` | Reviewed code for a release | `master` | `master` |

Use lowercase words separated by hyphens. You can use the GitHub issue number as a prefix. Examples include `feature/42-event-subscriptions`, `fix/57-session-reconnect`, and `docs/update-contribution-guide`. A prerelease branch can use a suffix such as `release/v0.2.0-rc.1`.

AgentMux is a public repository. OpenSpec can be tracked on `develop` and working branches based on it. Git ignores new files in `openspec/` by default. Stage each spec you intend to publish explicitly, for example with `git add -f -- openspec/changes/add-events/proposal.md`. Keep `openspec/` out of the files and history of `master` and release branches. Keep binaries and local build output out of Git.

## Commit messages

Use [Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/).

```text
<type>(<scope>): <imperative summary>
```

Use `feat`, `fix`, `docs`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, or `revert`. Scope is optional. Choose a lowercase component such as `cli`, `rest`, `mcp-app`, or `release`. Separate a longer explanation from the summary with a blank line. For a breaking change, use `!` before the colon or a `BREAKING CHANGE:` footer and explain how callers should migrate.

```text
feat(events): add project event subscriptions
fix(cli): resume event streams after a disconnect
docs: describe the contribution workflow
refactor(api)!: rename the session history resource
```

Use this format for merge and revert messages as well. When squashing a pull request, use its title as the commit subject.

## Issues

Use the GitHub issue forms.

- **Bug** titles start with `Bug: `. Include your AgentMux version and environment, steps to reproduce, expected behavior, and observed behavior.
- **Proposal** titles start with `Proposal: `. Explain the problem or goal, the proposed change, and the acceptance criteria.

## Pull requests

Use the commit subject format for the title and fill in the pull request template. Keep a pull request focused on one change. Explain the change in **Summary** and record the commands you ran and their results in **Validation**. Use the other sections for the related issue, OpenSpec or documentation, and compatibility. Link related issues with `Refs #42`. Use `Closes #42` on a pull request targeting `master` when that merge resolves the issue. [Issue linking on GitHub](https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/linking-a-pull-request-to-an-issue)

Run the checks for the part of the project you changed. For a Rust change, prepare the embedded assets on a fresh checkout before building or testing.

```sh
python3 tooling/prepare-assets.py
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --locked --workspace
```

Check the generated Rust SDK with `tooling/generate-sdk.sh --check` when the published REST contract changes. Check the MCP App with `npm --prefix mcp-app run check` when its views change.

## Promote a release

1. Create a release branch from `origin/master`. Cherry-pick reviewed code-only commits from `develop`. Recreate the code portion of mixed code and OpenSpec commits on the release branch.
2. Check the candidate tree and history. Both commands must print nothing.

   ```sh
   git ls-tree -r --name-only HEAD -- openspec
   git log --full-history --oneline HEAD -- openspec
   ```

3. Open the release pull request against `master`. Tag the resulting `master` commit with the `v<version>` matching the workspace version in `Cargo.toml`. The [release workflow](.github/workflows/release.yml) checks the tag's source and builds the release.
4. Merge `master` back into `develop` with a Conventional Commit message so development includes the released changes.

## Continuous integration

GitHub Actions checks branch names, commit messages, issue and pull request formats, tracked files, and the OpenSpec boundary. It runs formatting, Clippy, the workspace tests, and the MCP App check on pull requests and on pushes to `develop` or `master`. Require the **Contribution conventions** and **Workspace validation** checks in GitHub branch protection for those branches.
