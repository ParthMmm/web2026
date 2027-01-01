# AGENTS.md

Personal site: Astro + React on Cloudflare, deployed with Alchemy. Bun, TypeScript 7 (`tsrs`), Ultracite (Oxlint + Oxfmt).

## Map

- `src/`: site pages, components, layouts and content
- `workers/now-playing/`: now-playing Worker
- `apps/api/`: photo API Worker, a Bun workspace with its own stack
- `apps/desktop/`: Rust desktop app; read `apps/desktop/AGENTS.md`
- `tests/`: site and Worker tests
- `tools/`: check scripts
- `alchemy.run.ts`: site infrastructure; `alchemy.state.ts` picks the state store for both stacks

## Commands

| Command             | Use                                 |
| ------------------- | ----------------------------------- |
| `bun run dev`       | Start the dev server                |
| `bun run check`     | Lint and check doc paths            |
| `bun run fix`       | Fix lint and format issues          |
| `bun run typecheck` | Type-check the site, tests, Workers |
| `bun run test`      | Run tests                           |
| `bun run build`     | Build the site                      |

`bun run deploy` deploys both stacks to prod, and `bun run plan` shows what it would change. Run either only when asked. Never add `--yes` to a production script.

For Effect code, use the `effect` skill or `effect-solutions`.

## Docs

The code is the source of truth. A PR that makes a doc wrong corrects or deletes that doc in the same PR. Add no spec, plan, audit or module map to the repo: put a spec or plan in Linear and research in the Forge vault. `bun run check` runs `tools/check-doc-paths.ts`, which fails when a tracked Markdown file names a repo path that does not exist; write paths from the repo root.

## Linear

- Issues: Linear team Pallas, project web2026. See `docs/agents/issue-tracker.md`.
- Triage labels: see `docs/agents/triage-labels.md`.
- Domain docs: one root context. See `docs/agents/domain.md`.
