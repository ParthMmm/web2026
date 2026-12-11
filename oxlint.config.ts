import { antipattern, correctness } from "@effect/tsgo/oxlint-presets";
import { defineConfig } from "oxlint";
import antiSlop from "ultracite/oxlint/anti-slop";
import astro from "ultracite/oxlint/astro";
import core from "ultracite/oxlint/core";

const testFiles = ["tests/**", "apps/api/tests/**", "**/*.test.ts"];
const effectPlugins = [
  { name: "effect", specifier: "oxlint-plugin-effect/plugin" },
  { name: "enfect", specifier: "@enfect/oxlint" },
];
const effectTsgoPlugins = correctness.plugins ?? [];

export default defineConfig({
  extends: [core, astro, antiSlop],
  // shadcn owns src/components/ui; `shadcn add` overwrites local edits there.
  ignorePatterns: [...(core.ignorePatterns ?? []), "src/components/ui/**"],
  jsPlugins: effectPlugins,
  options: { typeAware: true },
  overrides: [
    {
      files: [
        "src/components/**/*.astro",
        "src/icons/**/*.astro",
        "src/layouts/**/*.astro",
      ],
      rules: {
        // Astro components are PascalCase by convention, and the name is the
        // import name. Kebab-case stays allowed.
        "unicorn/filename-case": [
          "error",
          { cases: { kebabCase: true, pascalCase: true } },
        ],
      },
    },
    {
      files: ["**/*.ts", "**/*.tsx"],
      plugins: effectTsgoPlugins,
      rules: {
        ...correctness.rules,
        ...antipattern.rules,
        // Effect 4.1.2 ships HttpApi, HttpRouter, SqlClient, Digest, and @effect/vitest as unstable APIs.
        // package.json and apps/api/package.json pin `effect` exactly, so an upgrade is a deliberate PR.
        "effecttsgo/unstable-api-usage": "off",
      },
    },
    {
      excludeFiles: testFiles,
      files: ["**/*.ts", "**/*.tsx"],
      plugins: effectTsgoPlugins,
      rules: {
        "effect/noAliasTestLayer": "error",
        "effect/noEagerAcquire": "error",
        "effect/noManagedRuntimeInEffect": "error",
        "effect/noPerCallCacheConstruction": "error",
        "effect/noRunCollectOnUnboundedStream": "error",
        "effect/noSequentialEffectAll": "error",
        "effect/noSharedTestHome": "error",
        "effect/noSilentCatchAll": "error",
        "effect/preferCatchTag": "error",
        "effect/requireForceKillAfter": "error",
        "effecttsgo/abort-controller-in-effect": "error",
        "effecttsgo/global-timers-in-effect": "error",
        "effecttsgo/missing-concurrency-option": "error",
        "effecttsgo/promise-all-in-effect": "error",
        "effecttsgo/promise-race-in-effect": "error",
        "enfect/avoid-option-getorthrow": "error",
        "enfect/no-cause-in-http-response": "error",
        "enfect/prefer-redacted-config": "error",
      },
    },
    {
      files: testFiles,
      rules: {
        "effect/noRepoTempDirectory": "error",
        "effect/noSharedTestHome": "error",
        "effect/noTimeoutDieInTests": "error",
        "enfect/avoid-expect-in-if": "error",
      },
    },
    {
      // Tests, scripts and the Worker entry point each build and provide their own layers.
      files: [
        "apps/api/tests/**",
        "apps/api/scripts/**",
        "apps/api/src/worker.ts",
      ],
      plugins: effectTsgoPlugins,
      rules: {
        "effecttsgo/strict-effect-provide": "off",
      },
    },
    {
      files: [
        "apps/api/src/photos/internal/webp.ts",
        "apps/api/tests/support/fixture.ts",
      ],
      rules: {
        // These files read and write WebP header bit fields, so bitwise
        // operators are the format, not a typo for && or ||.
        "no-bitwise": "off",
      },
    },
    {
      files: ["src/lib/gallery-manifest.ts"],
      rules: {
        // This file is the parser at the boundary these rules ask for: it
        // turns the fetched manifest into typed photos. Effect Schema would
        // add about 24 kB gzipped to a page that ships no Effect otherwise.
        "anti-slop/no-runtime-typeof": "off",
        "anti-slop/no-unknown-parameters": "off",
        "anti-slop/no-unsafe-dictionary-type": "off",
      },
    },
    {
      files: ["apps/api/src/photos/blobs.ts", "apps/api/src/photos/domain.ts"],
      rules: {
        // Effect schemas export a value and its type under one name. The
        // core rule does not know types and values are separate namespaces.
        "no-redeclare": "off",
      },
    },
  ],
});
