# Review rules

The reviewer reads this file from `origin/main`. A PR's edit takes effect after it merges.

## P1: send back

- A photo write in `apps/api/src/photos` that a retry or an overlapping call cannot repair: a D1 change committed before an R2 write that a resend never reaches, an unconditional R2 delete of a key a newer index may name, or a public gallery left out of step with D1.
- A prod resource that holds data (D1, the R2 buckets in `apps/api/src/photos/infra.ts`) without `retainInProd`, a renamed resource ID that would replace it, or an edit to an applied file in `apps/api/migrations` instead of a new one.
- The owner token in the catalog, a log, an error or a commit; `PHOTO_API_URL` aimed at production; or a desktop run that touches the person's own library or Photos library.
- A live URL from `src/content/` or `src/pages` removed or renamed with no redirect.
- A test that waits a fixed time or cannot fail; a loosened check, lint rule, `clippy.toml` door, perf budget, Rune pin or `apps/api/baseline/openapi-v1.json`; an unexplained rewrite of `apps/desktop/goldens`; or a deleted, skipped or weakened E2E, property, Tear or golden test that the brief does not ask for.

## Skip

Lockfiles (`bun.lock`, `Cargo.lock`, `skills-lock.json`), generated `apps/api/openapi.json`, and lint, format and type rules that `bun run check`, `bun run typecheck` or `apps/desktop/scripts/check` enforce. Style nits never block.
