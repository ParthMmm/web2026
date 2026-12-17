import { createHash } from "node:crypto";

import { afterAll, beforeAll, expect, it } from "vitest";

import gallery from "../../fixtures/gallery-v2.json" with { type: "json" };
import { bundleWorker, startWorkerd } from "../../scripts/workerd.ts";

const TOKEN = "t".repeat(48);
let workerd: Awaited<ReturnType<typeof startWorkerd>>;

beforeAll(async () => {
  workerd = await startWorkerd(await bundleWorker(), { OWNER_TOKEN: TOKEN });
}, 120_000);

afterAll(async () => {
  await workerd?.dispose();
});

const UNKNOWN = `/v1/photos/${"a".repeat(64)}`;

it("runtime init with only runtime bindings answers an anonymous request with 401", async () => {
  const response = await workerd.dispatchFetch(`http://photos.test${UNKNOWN}`);
  expect(response.status).toBe(401);
  expect(await response.json()).toEqual({ _tag: "Unauthorized" });
});

it("an authenticated request for an unknown photo is a 404", async () => {
  const response = await workerd.dispatchFetch(`http://photos.test${UNKNOWN}`, {
    headers: { authorization: `Bearer ${TOKEN}` },
  });

  expect(response.status).toBe(404);
  expect(await response.json()).toMatchObject({ _tag: "PhotoNotFound" });
});

it("the bundled Worker serves the gallery index without a token, with no pages before the first publish", async () => {
  const response = await workerd.dispatchFetch(
    "http://photos.test/gallery/v2/index.json"
  );

  expect(response.status).toBe(200);
  expect(response.headers.get("access-control-allow-origin")).toBe("*");
  expect(await response.json()).toMatchObject({
    lists: { all: { pageCount: 0, pages: [], photoCount: 0 } },
    version: 2,
  });
});

it("the bundled Worker serves the index and each page it names from the public bucket, and a page as immutable", async () => {
  const bucket = await workerd.getR2Bucket("Public");
  // The fixture's page path names the SHA-256 of the page as the API encodes it.
  const page = JSON.stringify(gallery.page);
  const [path] = gallery.index.lists.all.pages;
  expect(path).toBe(
    `v2/all/page-1-${createHash("sha256").update(page).digest("hex")}.json`
  );
  await bucket.put(path ?? "", page);
  await bucket.put("v2/index.json", JSON.stringify(gallery.index));

  const served = await workerd.dispatchFetch(
    "http://photos.test/gallery/v2/index.json"
  );

  expect(served.headers.get("cache-control")).toBe("public, max-age=60");
  expect(await served.json()).toEqual(gallery.index);
  const named = path ?? "";

  const pageResponse = await workerd.dispatchFetch(
    `http://photos.test/gallery/${named}`
  );

  expect(pageResponse.status).toBe(200);
  expect(pageResponse.headers.get("cache-control")).toBe(
    "public, max-age=31536000, immutable"
  );
  expect(await pageResponse.json()).toEqual(gallery.page);

  const stale = await workerd.dispatchFetch(
    `http://photos.test/gallery/v2/all/page-1-${"0".repeat(64)}.json`
  );

  expect(stale.status).toBe(404);

  await bucket.delete([path ?? "", "v2/index.json"]);
});
