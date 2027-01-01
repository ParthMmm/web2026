import { antipattern, correctness } from "@effect/tsgo/oxlint-presets";
import { defineConfig } from "oxlint";
import antiSlop from "ultracite/oxlint/anti-slop";
import astro from "ultracite/oxlint/astro";
import core from "ultracite/oxlint/core";
import typedJavascript from "ultracite/oxlint/typed-javascript";

const testFiles = ["tests/**", "apps/api/tests/**", "**/*.test.ts"];

const effectPlugins = [
  { name: "effect", specifier: "oxlint-plugin-effect/plugin" },
  { name: "enfect", specifier: "@enfect/oxlint" },
];

const effectTsgoPlugins = correctness.plugins ?? [];

export default defineConfig({
  extends: [core, typedJavascript, astro, antiSlop],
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
        // Effect 4.2.2 ships HttpApi, HttpRouter, SqlClient, Digest, and @effect/vitest as unstable APIs.
        // package.json and apps/api/package.json pin `effect` exactly, so an upgrade is a deliberate PR.
        "effecttsgo/unstable-api-usage": "off",
        "effecttsgo/acquire-release-disposable": "error",
        "effecttsgo/catch-all-tag-dispatch-to-catch-tag": "error",
        "effecttsgo/catch-die-to-or-die": "error",
        "effecttsgo/catch-if-tag-to-catch-tag": "error",
        "effecttsgo/catch-to-ignore": "error",
        "effecttsgo/catch-to-or-else-succeed": "error",
        "effecttsgo/effect-map-flatten": "error",
        "effecttsgo/effect-map-void": "error",
        "effecttsgo/effect-succeed-with-undefined": "error",
        "effecttsgo/effect-succeed-with-void": "error",
        "effecttsgo/extends-native-error": "error",
        "effecttsgo/flat-map-identity-to-flatten": "error",
        "effecttsgo/flat-map-to-map": "error",
        "effecttsgo/flat-map-to-tap": "error",
        "effecttsgo/global-random-in-effect": "error",
        "effecttsgo/map-const-to-as": "error",
        "effecttsgo/missing-effect-service-dependency": "error",
        "effecttsgo/multiple-catch-tag": "error",
        "effecttsgo/nested-effect-gen-yield": "error",
        "effecttsgo/process-env-in-effect": "error",
        "effecttsgo/provide-layer-succeed-to-provide-service": "error",
        "effecttsgo/race-first-with-sleep-to-timeout": "error",
        "effecttsgo/redundant-or-die": "error",
        "effecttsgo/redundant-schema-tag-identifier": "error",
        "effecttsgo/result-match-to-from-result": "error",
        "effecttsgo/run-of-exit-to-run-exit": "error",
        "effecttsgo/schema-struct-with-tag": "error",
        "effecttsgo/schema-union-of-literals": "error",
        "effecttsgo/suspend-fail-to-fail-sync": "error",
        "effecttsgo/sync-to-succeed": "error",
        "effecttsgo/timeout-catch-tag-to-timeout-or-else": "error",
        "effecttsgo/unnecessary-pipe": "error",
        "effecttsgo/unnecessary-pipe-chain": "error",
        "effect/noDynamicImports": "error",
        "effect/noLocaleCompare": "error",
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
        "tests/infra/**",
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
