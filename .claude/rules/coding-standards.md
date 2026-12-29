# Coding standards

## Clarity

Write simple, explicit code. Choose clarity over brevity.

- Reduce unnecessary complexity and nesting. Prefer early returns over deep indentation.
- Eliminate redundant code and abstractions.
- Use clear, descriptive variable and function names so the code explains itself.
- Consolidate related logic in one place.
- Remove comments that restate obvious code. Keep comments that explain why, not what.
- Never nest ternary operators. Use a `switch` statement or an if/else chain when there are multiple conditions.
- Prefer explicit code over compact code.

## Maintain balance

Do not over-simplify. Avoid changes that:

- Reduce clarity or maintainability.
- Produce clever solutions that are hard to understand.
- Combine too many concerns in a single function or component.
- Remove helpful abstractions that keep the code organized.
- Trade readability for fewer lines (nested ternaries, dense one-liners).
- Make the code harder to debug or extend.
