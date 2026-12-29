---
name: publish-branch
description: Stage, commit, and push the current git branch with a short commit message, then write the PR title and body for that branch. Use whenever the user asks to commit and push, publish or push the branch, ship or push their work, or asks for PR content or a PR description for the branch, even if they don't name this skill. Does not run tests or code review.
---

# Publish branch

Stage the working tree, commit it with a short message, push the branch to `origin`, and draft the pull request content for it. Base branch for the PR is `main`.

This skill does not run tests, linters, or code review. Don't add those steps unless the user asks.

## Arguments

- `/publish-branch`: stage, commit, push, and draft the PR text. Don't open the PR.
- `/publish-branch merge`: do the same, then open the PR against `main`, watch its checks, merge it if it is clean, and delete the remote branch once the merge is confirmed (step 7).

The argument is the single word `merge`, in any case. For any other argument, stop and ask the user what it means.

## 1. Check the starting state

- Run `git branch --show-current`.
  - Empty output means detached HEAD. Stop and ask the user which branch to use.
  - If the branch is `main`, don't commit to it. Create a feature branch with `git switch -c <name>`. Name it in kebab-case from the change, e.g. `add-market-routes`, and tell the user the name you chose.
- Run `git status --short`. If nothing is changed and there are no unpushed commits (`git log origin/<branch>..HEAD` is empty), report that there is nothing to publish and stop.

Then follow `.claude/rules/open-issues.md`. Offer the user the unchecked items from `.claude/plan_impl_notes/` that are relevant to this change, plus all open high items. Do this before staging.

## 2. Check for files that must not be published

Before staging, look at the changed and untracked files and the diff for secrets. Do not stage:

- Env and credential files: `.env`, `.env.*`, `*.pem`, `*.key`, `credentials*`, `*secret*`, token files.
- Build output and caches: `target/`, `__pycache__/`, `node_modules/`, `.venv/`. If these show up as untracked, leave them out and tell the user they probably belong in `.gitignore`.

If a diff contains an actual secret value (an API key, password, or token, not just a variable name such as `ALPACA_SECRET`), stop and ask the user before committing. Never commit a secret value to get the push through.

## 3. Stage

Run `git add -A`, then unstage anything from step 2 with `git reset -q -- <path>`. Confirm the result with `git status --short`.

## 4. Commit with a short message

Write a subject line plus an optional body, and end with the attribution trailer.

- **Subject:** imperative mood ("Add", "Split", "Fix"), 72 characters or fewer, no trailing period. Name the change at the level a reader scanning history needs, not the file names.
- **Body:** optional. Add one to three lines only when the reason for the change isn't obvious from the subject. Wrap at 72 characters.

Pass the message on stdin so line breaks survive:

```bash
git commit -F - <<'EOF'
Split engine into Cargo workspace with core, broker, and server crates

EOF
```

Examples of good subjects:

- `Add broker API layer and engine DB scaffolding`
- `Move account and market routes behind the orchestrator`
- `Fix broker config so paper mode comes from ALPACA_IS_PAPER`

## 5. Push

Run `git push -u origin <branch>`. The `-u` sets the upstream and is harmless if it is already set.

- Never force-push unless the user explicitly asks for it.
- If the push is rejected as non-fast-forward, stop and report it. Don't pull, rebase, or merge on your own.

## 6. Write the PR content

Read the branch's full scope, not just the latest commit:

```bash
git log --oneline main..HEAD
git diff --stat main...HEAD
```

Read the diff for any file whose purpose isn't clear from the stat and commit subjects.

**Title:** 70 characters or fewer. It describes what the whole branch does. If the branch has a single commit, the title can match its subject.

**Body:** use these sections, in this order.

```markdown
## Summary
- 1 to 3 bullets: what this branch changes and why, stated as behavior or architecture, not as file lists.

## Changes
- One bullet per meaningful change, grouped by area (for example `engine-core`, `py-broker`, `server`, `.claude`).
- Skip trivial edits such as formatting or renames that come with a larger change.

## Notes for reviewers
- Breaking changes, deleted modules, new or renamed environment variables, required setup, and follow-ups that are not done yet.
- Omit this section if there is nothing to say.
```

- Don't add a test plan section unless the user asks for one.
- End the body with the footer above. If the system reminder gives an attribution line for PR descriptions, put it after the footer.
- Describe the change for someone who has not seen the work. Keep sentences short, and use the same term for the same concept throughout.

## 7. Merge (only with `merge`)

Skip this step unless the argument is `merge`.

1. **Open the PR.** If a PR for this branch already exists (`gh pr view <branch> --json number`), use it. Otherwise run `gh pr create --base main --head <branch> --title "<title>" --body-file <file>`, where `<file>` holds the body from step 6, written to the scratchpad directory.
2. **Watch the checks.** Run `gh pr checks <number> --watch --interval 30`. If that runs past the Bash timeout, run it in the background and read its result when it finishes. A PR with no checks configured returns at once.
3. **Decide whether it is clean.** Run `gh pr view <number> --json state,mergeable,mergeStateStatus,reviewDecision,statusCheckRollup`. The PR is clean only when `state` is `OPEN`, `mergeable` is `MERGEABLE` and `mergeStateStatus` is `CLEAN`. If it is not, stop. Report what blocks it: failing checks, conflicts, a required review, or branch protection. Don't fix code, rebase, or bypass the checks.
4. **Merge.** When it is clean, run `gh pr merge <number> --merge`. Use a merge commit, which matches the history of this repo. Don't use `--admin` or `--squash`. Then run `git fetch origin main` and confirm the merge commit is on `origin/main`.
5. **Delete the remote branch.** Only if step 4 confirmed the merge, run `git push origin --delete <branch>`. Never delete `main`. If the merge or the confirmation failed, keep the branch and report it. Don't use `--delete-branch` on `gh pr merge`, because it deletes before the merge is confirmed.

The `merge` argument is the user's authorization to merge this PR and delete its remote branch. Never merge a PR without it.

## 8. Report back

Give the user, in this order:

1. The branch name and the commit SHA and subject.
2. The push result, with the PR link GitHub prints (`https://github.com/<owner>/<repo>/pull/new/<branch>`).
3. The PR title and body, in a fenced `markdown` block so they can paste it.
4. With `merge` only: the PR number and link, the checks result, either the merge commit SHA or the reason the PR was left unmerged, and whether the remote branch was deleted.

Without `merge`, don't open the PR. With `merge`, step 7 opens it, and the PR link is then the PR's own URL.
