import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

import { MAX_OBJECT_BYTES } from "../src/photos/domain.ts";
import { writePhotoFixture } from "./photo-fixture.ts";

// Larger than the most the Worker takes in one request, so only a direct upload can send it.
const ORIGINAL_BYTES = MAX_OBJECT_BYTES + 1;

const dir = mkdtempSync(path.join(tmpdir(), "photo-smoke-"));

await writePhotoFixture(dir, ORIGINAL_BYTES);

const env = {
  ...process.env,
  OWNER_TOKEN: crypto.randomUUID().repeat(2),
  PORT: "0",
};

const server = Bun.spawn(["bun", "scripts/serve.ts"], {
  env,
  stderr: "inherit",
  stdout: "pipe",
});

const timeout = setTimeout(() => {
  server.kill();
}, 300_000);

try {
  const reader = server.stdout.getReader();
  const first = await reader.read();
  const output = new TextDecoder().decode(first.value);
  process.stdout.write(output);
  reader.releaseLock();
  void (async () => {
    for await (const chunk of server.stdout) {
      process.stdout.write(chunk);
    }
  })();

  const url = /http:\/\/127\.0\.0\.1:\d+\//u.exec(output)?.[0];

  if (url === undefined) {
    throw new Error(`Server did not start: ${output}`);
  }

  const client = Bun.spawn(
    [
      "cargo",
      "run",
      "--locked",
      "--manifest-path",
      "client/Cargo.toml",
      "--",
      url,
      dir,
    ],
    { env, stderr: "inherit", stdout: "inherit" }
  );

  if ((await client.exited) !== 0) {
    throw new Error("Rust HTTP smoke failed");
  }
} finally {
  clearTimeout(timeout);
  server.kill();
  await server.exited;
  rmSync(dir, { force: true, recursive: true });
}
