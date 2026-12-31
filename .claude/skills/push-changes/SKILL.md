---
name: push-changes
description: Check the version bump, then commit every change on the current branch, push it (never main), and open a pull request or update its description. Use when the user asks to push, commit and push, publish or ship their changes.
---

# Push changes

Work in the repo whose changes are being pushed. Stop at the first step that fails and tell the user why.

## 1. Branch

`git branch --show-current`. If it prints `main` or nothing (detached HEAD), stop: nothing is ever committed to or pushed to `main`. Ask the user for a branch name.

If there are no uncommitted changes and no unpushed commits, say there is nothing to push and stop.

## 2. Version

```sh
fish .claude/scripts/check-push-version.fish
```

On `STOP`, show the reasons and stop. Do not commit, push or fix anything. Suggest `/bump-version <version>`.

If the branch has never been pushed (`git ls-remote --exit-code --heads origin <branch>` finds nothing) and has no PR, and the check needed a version, ask the user which version to use before going on. If they name a different one from the repo's, stop and suggest `/bump-version`.

## 3. Commit

If the check needed a version, first bring `CHANGELOG.md` up to date by following step 3 of `.claude/skills/bump-version/SKILL.md`, and tell the user what you added.

Commit every change on the branch: `git add -A`.

The exception is a secret (a key, token, password, `.env` or `.pem` file) or build output. Unstage it, tell the user, and ask before going on.

The message is one short subject line in the imperative, at most 72 characters:

```sh
git commit -m "Add the typing keyboard"
```

Check with `git log origin/main..HEAD --format=%B`. If a hook added anything to the new commit, amend it out. If an older commit on the branch holds more than its subject, tell the user before pushing, and rewrite it only if they say so.

## 4. Push

```sh
git push -u origin <branch>
```

Never force-push. If the push is rejected, stop and report it. Do not pull, rebase or merge on your own.

## 5. Pull request

`gh pr list --head <branch> --state open --json number,title,body` shows whether there is one.

If there is, update its body to match everything the branch now changes (`git log origin/main..HEAD` and `git diff origin/main...HEAD`). Keep what is still true, including anything a person wrote, add what is missing and drop what no longer holds. Change the title only if it no longer fits. If nothing needs changing, leave it.

```sh
gh pr edit <number> --body "<body>"
```

If there is none, open one against `main`:

```sh
gh pr create --base main --head <branch> --title "<short title>" --body "<body>"
```

The body, new or updated, says what changed and why, in a few bullets, plus anything a reviewer must know (breaking changes, setup, what was not tested). It contains nothing else.

Describe the change for someone who has not seen the work. Keep sentences short, and use the same term for the same concept throughout.

## 6. Report

Give the branch, the commit subject and the PR link.
