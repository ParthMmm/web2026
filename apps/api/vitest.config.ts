import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    exclude: ["tests/workerd/**", "node_modules/**"],
    include: ["tests/**/*.test.ts"],
    // The test files share one module graph per worker. No file mocks modules, stubs globals or env,
    // or keeps module-level state, so nothing leaks between them.
    isolate: false,
  },
});
