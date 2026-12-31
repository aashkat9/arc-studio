---
name: update-branch
description: Use when the current branch was started from another branch that has its own pull request into main, and it needs main's latest changes. Also use when the user asks to update, sync or catch up the current branch and local main.
---

# Update branch

Bring the latest `origin/main` into local `main` and into the current branch. Stop at the first step that fails and tell the user why.

## 1. Branch

`git branch --show-current`. If it prints nothing (detached HEAD), stop and ask the user which branch to update.

## 2. Local main

```sh
git fetch origin
git fetch origin main:main
```

The second command moves local `main` forward without checking it out. On `main` itself, run `git pull --ff-only origin main` instead, then skip to step 5.

If either refuses, local `main` has commits of its own or is checked out in another worktree. Stop and report it. Never force or reset `main`.

## 3. Base pull request

`gh pr list --base main --state open --json number,headRefName`. For each other branch listed, `git merge-base --is-ancestor origin/<headRefName> HEAD` succeeds if the current branch contains it. If one does, tell the user that pull request is not merged yet, so `main` does not have its changes. Carry on.

## 4. Current branch

```sh
git merge --no-edit --no-log main
```

Merge, never rebase: the branch may already be pushed.

Uncommitted changes stay where they are. If Git refuses because the merge would overwrite them, stop and list the files. Do not stash, commit or discard them unasked.

On conflicts, list the conflicted files with what each side changed, and ask whether to resolve them or run `git merge --abort`.

## 5. Report

Say what came into local `main` and into the branch (commit count, or already up to date). Do not push; suggest `/push-changes`.
