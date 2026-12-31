---
name: bump-version
description: Bump Arc Studio to a new version number in every file that states it, write the changelog entry, and keep the list of those files up to date. Use when the user asks to bump, raise, set or change the repo version, or to prepare a release of a given version.
argument-hint: "[version | major | feature | minor]"
---

# Bump version

The argument is `$ARGUMENTS`. If it is empty, ask the user for it. It is a version such as `0.2.0`, or one of these words, which raises one number of the current version and zeroes those after it:

| Word | From 1.2.3 |
|---|---|
| `major` | 2.0.0 |
| `feature` | 1.3.0 |
| `minor` | 1.2.4 |

Below, `<new>` is the version that step 0 prints, never the word itself.

## 0. Check the input

The argument is whatever the user typed, so it may be wrong. Run this from the repo root, with each word the user supplied as its own single-quoted argument (no argument if they supplied none). If a word holds a quote, refuse it without running anything.

```sh
git fetch --tags --quiet origin    # offline: go on, and say the release tags may be stale
fish .claude/scripts/check-version-input.fish '<argument>'
```

- `OK`: go on.
- `REFUSE`: change nothing. Tell the user why and what a valid input would be. Never correct the input yourself, even when the fix looks obvious (`v0.2.0`, `0.2`): suggest it and wait.
- `ASK`: change nothing until the user confirms.

The old version is the one in `Cargo.toml`. Also check these before editing:

- **A file in the first table states another version** (an earlier bump stopped half way; `fish .claude/scripts/check-version-files.fish "<old>"` lists them): tell the user which files disagree, and ask.
- **The old version was never released** (it is above the last `v*` tag): rename its `CHANGELOG.md` section to the new version and add to it, rather than adding a second section.
- **`CHANGELOG.md` already has a section for the new version**: add to that one.

## 1. Look for files missing from this skill

Do this before editing, while the old version is still in place:

```sh
# Every file that states the old version, untracked ones included.
git grep --untracked -n -F "<old>" -- ':!.claude/skills/bump-version'
# Files added since the last release. They may state the version in another form.
git diff --name-only --diff-filter=A "v<old>"   # if that tag is missing: origin/main
git ls-files --others --exclude-standard
```

A file needs a bump if it states the project's own current version. If one is not in either table below, update it with the others and add a row for it to the first table, then tell the user. A file that only mentions the version (history, a test fixture, a dependency that happens to share the number) goes in the second table, so that it is not checked again.

If a file in the first table no longer exists or no longer states the version, fix its row.

## 2. Update these files

| File | What to change |
|---|---|
| `Cargo.toml` | `version` under `[workspace.package]` |
| `Cargo.lock` | The `daw-*` packages. Do not edit by hand: run `cargo update --workspace --offline` after `Cargo.toml` |
| `packaging/arch/PKGBUILD` | `pkgver=` |
| `README.md` | The version in the `**Status:**` line |
| `CHANGELOG.md` | A `## <new>` section at the top. See below |

Leave these alone:

| File | Why it mentions a version |
|---|---|
| `packaging/ci-plan-test.sh` | Test fixtures with made-up versions |
| `.claude/scripts/check-version-input-test.fish` | Test fixtures with made-up versions |
| `README.md`, "Releases after ..." line | Says which release first had checksums |
| `.claude/rules/project-rules.md` | Explains the changelog rule |
| `README.md`, "Projects saved by ..." line | Says which releases wrote the older project format |
| `docs/architecture.md` | Says which releases wrote the older project format |
| Older sections of `CHANGELOG.md` | History |

## 3. Changelog

Bring the section for `<new>` in `CHANGELOG.md` up to date, before anything is staged, committed or pushed:

1. List what changed since the last release: `git log v<last>..HEAD`, `git diff v<last>` and the untracked files. `<last>` is the newest `v*` tag.
2. Compare that with the section. Add each change a user would notice that is missing, and correct or remove any line that no longer matches the code. Leave out internal work.
3. If nothing needs changing, leave the file as it is and say so.

For a new major version, first follow the Changelog rule in `.claude/rules/project-rules.md`.

This step also applies on its own. When the check in step 0 refuses only because the repo is already at that version and it is not released yet, skip steps 1 and 2, do this one, and run step 4 without the last command.

## 4. Check

```sh
bash packaging/release-notes.sh "v<new>"                   # prints the new section
fish .claude/scripts/check-version-files.fish "<new>"      # every file agrees
git grep --untracked -n -F "<old>" -- ':!.claude/skills/bump-version'
```

Only files from the second table may show up in the last command, plus dependencies in `Cargo.lock`. Do not commit or push unless asked.
