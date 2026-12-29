---
name: save-plan
description: Save the plan Claude most recently created to .claude/plans/ at the project root. Use immediately after finishing a plan, or when the user asks to save a plan.
---

# Save plan

Save the most recent plan you created in this conversation to `.claude/plans/` at the project root.

1. **Find the plan.** Use the plan file you wrote most recently. In plan mode, that is the plan file
   path given in the plan-mode system message (usually under `~/.claude/plans/`). If the plan only
   exists as text in the conversation, use that text.
2. **Name the file** `NN-<slug>.md`: `NN` is the next two-digit number after the highest one in
   `.claude/plans/` (files sort by creation order), and the slug is short kebab-case, e.g.
   `18-api-layer.md`. An earlier version of the same plan keeps its number.
   Never reuse the random plan-mode file name.
3. **Don't overwrite a different plan.** If `.claude/plans/<slug>.md` already exists and is an
   earlier version of this same plan, overwrite it. If it's a different plan, choose another slug.
4. **Write the plan's full content unchanged.** Don't summarize or rewrite it.
5. **Tell the user** the saved path in one line.

Don't ask the user whether or where to save. Just save it.
