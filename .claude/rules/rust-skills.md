# Rust skills

Before you plan or implement Rust code, use the `rust-skills` pack that matches the task.

The pack lives in `~/.agents/skills/rust-skills/`. Its `SKILL.md` has a task-to-category table, and each rule is one file in `rules/`.

## How to use it

1. Read `~/.agents/skills/rust-skills/SKILL.md` (or invoke the `rust-skills` skill if it is listed).
2. Find the task's row in the table. Use every row the task touches. A new public API that returns errors uses the "New struct or public API" row and the "Error handling" row.
3. For each category the table names, read the index entries under that category in `SKILL.md`. Open the `rules/<id>.md` file for each rule that bears on the code.
4. Apply the rules. When two rules conflict, the higher impact wins: CRITICAL, then HIGH, MEDIUM, LOW.
5. In the plan, list the categories you chose. When reviewing, cite each finding by its rule id.

## Scope

- Applies to planning and implementing Rust under `crates/`, and to reviewing Rust changes.
- Skip for SQL, the Python broker, and docs.
- The rules shape the code. `architecture.md` still decides which crate a change belongs in, and `coding-standards.md` still decides how it reads.
- If `~/.agents/skills/rust-skills/` is missing, say so once in your reply and continue with `architecture.md` and `coding-standards.md`.
