---
name: save-plan-impl
description: Write a Markdown record of how a plan was implemented to .claude/plan_impl_notes/ at the project root. Use immediately after finishing the implementation of a plan.
---

# Save plan implementation notes

After implementing a plan, write a record of what was actually done to
`.claude/plan_impl_notes/<slug>.md` at the project root.

- **File name:** use the plan's file name in `.claude/plans/`, number included (e.g. `01-a-plan.md`).
  If the plan was never saved there, use the next unused two-digit number across both folders plus a short kebab-case slug.
- **Existing file:** if notes for this plan already exist, update them; don't create a duplicate.

## Contents

Write only what actually happened. Don't copy the plan back in.

```markdown
# <Plan title>: implementation notes

- **Plan:** `.claude/plans/<slug>.md`
- **Date:** YYYY-MM-DD

## Summary
Two or three sentences: what was built and its current state.

## Files changed
- `path/to/file`: what changed and why.

## Deviations from the plan
What differs from the plan and why. Write "None" if nothing.

## Key decisions
Choices made during implementation that the plan didn't settle, and the reason for each.

## Verification
Commands run and their actual results, including failures. Say what was not verified.

## Follow-ups / known issues
- [ ] **high**: <open item, risk or TODO>
- [ ] **low**: <...>
```

Write every follow-up, including anything you planned to verify but did not, as a checkbox with a severity: **high**, **medium** or **low**. See `.claude/rules/open-issues.md` for what each severity means. If nothing is open, write "None". When updating an existing file, tick items that are now addressed (`[x]`, plus a short note on how) and never delete them.

Finish by telling the user the saved path in one line.
