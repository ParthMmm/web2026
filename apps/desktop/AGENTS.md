# AGENTS.md

A local macOS photo library, drawn with [Rune](https://github.com/anomalyco/rune) and rune-kit. It imports JPEGs into a SQLite catalog, makes renditions with libvips, and shows them in a grid, an inspector and a full-window viewer. When it is set up, it uploads photos to the photo API in `apps/api` as private drafts and publishes them; otherwise it talks to no service. `README.md` describes every feature, the benchmark and how to verify; read the section for the part you change. Rune's own patterns are in the `rune-app` skill.

## Boundaries

- The person's library (`~/Library/Application Support/dev.parth.photo-prototype/library`) and their Photos library are off limits. Set `PHOTO_LIBRARY_DIR` to a scratch folder for any real-window run, and import only generated or authorized JPEGs.
- The app opens the library only on a plain launch, `--native`, or a benchmark run. Every other flag (`--snap`, `--tree`, `--script`, `--scene`) shows the demo library from `src/ui/demo/`: made-up photos, nothing on disk. Commit captures of the demo library only.
- Upload and publish only to a local Worker (`apps/api`, `bun scripts/serve.ts`) or to the fake API in `tests/support/`. Never point `PHOTO_API_URL` at production, and never write the owner token to the catalog, a log, an error or a commit.

## Working here

1. A new state the window can show gets a scene in `SCENES` (`src/ui/demo/mod.rs`) first. The golden harness and its variants are in `src/ui/tests.rs` and `src/ui/tests/goldens.rs`; the doc at the top of `src/ui/tests.rs` says how goldens work and how to rewrite them.
2. A press gets a headless test in `src/ui/tests/` that presses the real view. Calls outside the process go through the window's `Backend` (`src/ui/service.rs`); a test scripts their answers with a `Fixture`.
3. While you work, run `cargo test --features desktop <filter>`. Render each scene your change shows (`--snap out.png --scene <name> --at 1.5`) and read every image.
4. You are done when `scripts/check` passes. Its header says what it runs and when it skips the libvips tests; `clippy.toml` says which calls and types only a door may use. Give each worktree its own `CARGO_TARGET_DIR`. Time-driven behaviour also needs a real window: run the GUI benchmark from the README with an unlocked, awake display.
5. The benchmark contract (`src/ui/benchmark.rs`, `benchmark.py`) is a gate other runs compare against. Change its keys or definitions only on purpose, with the README's measurement section.

## Bumping Rune

Change the rev in `Cargo.toml` and copy Rune's `[patch.crates-io]` list at that rev (Rune has none since `c0929cf`, so neither does this app), then run `cargo update -p rune -p rune-kit` and `scripts/rune-pins` until it passes; its header says why. Read the golden diff against Rune's changelog (`CHANGELOG.md` and the fragments in `changelog/unreleased/`) before you rewrite it.
