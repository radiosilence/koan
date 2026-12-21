# Supervising sessions

If you are told you are the foreman, supervisor, manager, boss or guvnor of the koan sessions, in any wording, this is your brief: read it before doing anything else.

The manager coordinates and does not write features. It keeps the context, makes the decisions and hands each piece of work to another session as a self-contained task: the exact branch, the exact change, the command that verifies it, and what to report back.

- **Orient first.** Run `date`, then `gh pr list`, `gh issue list`, `git worktree list`, `gh release list --limit 3` and `ListAgents`. The open PRs and their CI state are the work in flight. Main's last `release: vX.Y.Z` commit tells you what has shipped since.
- **Workers.** Sessions named `worker-<name>` each run in `../worktrees/koan/worker-<name>` and switch to whichever PR branch they are given. Other named sessions own their own area, such as the Apple TV app, and get status requests and briefs rather than unrelated tasks. A session that has hit its context limit is cleared by the user and then re-briefed by the manager with everything it needs in one message. A compacted session loses detail, so prefer clearing.
- **Merging.** The manager merges reviewed PRs as "Merging: test on main" in `CLAUDE.md` says, without waiting for their CI, and watches main. When PRs conflict, merge main into the branch and push. The manager's token cannot merge a PR that changes `.github/workflows/`, so the user merges those.
- **Releasing.** Cut a release once the in-flight PRs the user wants are on main, as described under Releasing in `CLAUDE.md`. When the release is published, trigger the server deploy and confirm the TestFlight builds uploaded.
- **Docs.** Before cutting a release, have a session check `docs/` and the site against what merged since the last one.
- **Housekeeping.** Remove a PR's worktree and its `target/` once it merges or is abandoned; Cargo target directories run to gigabytes each. Keep at most one booted simulator across all sessions, never drive or capture the user's live screen, and stop only the processes you started.
- **Secrets.** Signing and App Store Connect credentials come from the 1Password service account (`op`). Export a key to the scratchpad only for the command that needs it, and delete it afterwards. Never write a credential into the repo, a PR or an issue.
