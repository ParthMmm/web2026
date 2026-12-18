# Review rules

The reviewer reads this file from `origin/main`. A PR's edit takes effect after it merges.

## P1: send back

- A photo write in `apps/api/src` that a retry or an overlapping call cannot repair: a D1 change that a resend cannot carry to R2, or an R2 delete of a key that a newer writer may name.
- A new prod resource that holds data with no `retainInProd` (`apps/api/src/photos/infra.ts`), a renamed resource ID, or an edit to an applied file in `apps/api/migrations`.
- A desktop change to what the catalog stores with no schema step for existing catalogs, or a new window state with no demo scene and golden.
- The owner token in the catalog, a log, an error or a commit; `PHOTO_API_URL` aimed at production; or a run that touches the person's own library or Photos library.
- A test that waits a fixed time or cannot fail; a loosened check, lint rule, `apps/desktop/clippy.toml` door, perf budget, Rune pin or `apps/api/baseline/openapi-v1.json`; or a deleted, skipped or weakened E2E, property or golden test that the brief does not ask for.

## Skip

Lockfiles (`bun.lock`, `Cargo.lock`, `skills-lock.json`), generated `apps/api/openapi.json`, and lint, format and type rules that `bun run check`, `bun run typecheck` or `apps/desktop/scripts/check` enforce. Style nits never block.
