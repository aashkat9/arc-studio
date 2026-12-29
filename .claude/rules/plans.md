# Plans

## Before and while planning

Before writing or finalizing a plan:

1. Always research the best known methods and established patterns for the problem being solved (including real-time safety, architecture, and platform constraints where relevant).
2. Always research existing crates that could help with the implementation rather than reinventing the wheel. Check maintenance status, licensing, platform support, and fit with the workspace architecture (and note any trade-offs in the plan when choosing or rejecting a crate).

## Splitting large plans

If an implementation plan turns out to be too big:

1. Split it into multiple smaller plans using best judgement, and inform the user so they can create separate individual plans for each smaller plan.
2. Give the split plan its own appropriately named folder in both `.claude/plans/` and `.claude/plan_impl_notes/`.
3. Put the master plan file (containing the overall context and breakdown of the smaller plans) inside that folder with `00` numbering (e.g., `00-<name>.md`), with the smaller plans numbered sequentially after it (`01-...`, `02-...`, etc.).

## After planning

After finishing a plan, invoke the `save-plan` skill to save it to `.claude/plans/`.

## After implementing a plan

After completing a plan implementation:

1. Invoke the `save-plan-impl` skill to record what was implemented in `.claude/plan_impl_notes/`.
2. Update `docs/architecture.md` with any necessary changes so it stays accurate with the latest changes of the project.
3. Update `README.md` if the changes affect what it says, such as features, install or build steps, names, commands or project layout.
