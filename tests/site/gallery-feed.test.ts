import { expect, test } from "bun:test";

import { createFeed } from "../../src/lib/gallery-feed";
import { bucketOf, ids, sourceOf } from "./gallery-bucket";

test("start reads the index and only the first page, and each `more` reads the next page, until the last", async () => {
  const { reads, source } = sourceOf(bucketOf("abcdefg"));
  const feed = createFeed(source);

  expect(await feed.start()).toBe(true);
  expect(reads).toEqual(["index", "page-1-abc"]);
  expect(ids(feed.photos)).toBe("abc");
  expect(feed.photoCount).toBe(7);
  expect(feed.complete).toBe(false);

  expect(ids((await feed.more()) ?? [])).toBe("def");
  expect(reads).toEqual(["index", "page-1-abc", "page-2-def"]);
  expect(ids((await feed.more()) ?? [])).toBe("g");
  expect(feed.complete).toBe(true);

  expect(await feed.more()).toEqual([]);
  expect(reads).toHaveLength(4);
  expect(ids(feed.photos)).toBe("abcdefg");
});

test("an empty gallery starts with no photos and reads no page", async () => {
  const { reads, source } = sourceOf(bucketOf(""));
  const feed = createFeed(source);

  expect(await feed.start()).toBe(true);
  expect(reads).toEqual(["index"]);
  expect(feed.photos).toEqual([]);
  expect(feed.complete).toBe(true);
});

test("two `more` calls during one load share it, so the page is read and added once", async () => {
  const { reads, source } = sourceOf(bucketOf("abcdefg"));
  const feed = createFeed(source);
  await feed.start();

  const [first, second] = await Promise.all([feed.more(), feed.more()]);

  expect(first).toBe(second);
  expect(reads).toEqual(["index", "page-1-abc", "page-2-def"]);
  expect(ids(feed.photos)).toBe("abcdef");
});

test("a page that is gone makes the feed read the index again, past the cache, and go on without repeating a photo", async () => {
  const { reads, source, state } = sourceOf(bucketOf("abcdefg"));
  const feed = createFeed(source);
  await feed.start();

  // A newer photo is published first in the gallery; every later page moves and gets a new path.
  state.bucket = bucketOf("nabcdefg");
  const added = await feed.more();

  expect(reads).toEqual([
    "index",
    "page-1-abc",
    "page-2-def",
    "index (fresh)",
    "page-2-cde",
  ]);
  expect(ids(added ?? [])).toBe("de");
  expect(ids(feed.photos)).toBe("abcde");
  expect(feed.photoCount).toBe(8);
});

test("a photo removed before the loaded point moves later photos back a page, and the feed still shows each one once", async () => {
  const { reads, source, state } = sourceOf(bucketOf("abcdefg"));
  const feed = createFeed(source);
  await feed.start();

  // `b` is unpublished, so `d` moves back onto the first page.
  state.bucket = bucketOf("acdefg");
  const added = await feed.more();

  expect(reads).toEqual([
    "index",
    "page-1-abc",
    "page-2-def",
    "index (fresh)",
    "page-2-efg",
    "page-1-acd",
  ]);
  expect(ids(added ?? [])).toBe("defg");
  expect(ids(feed.photos)).toBe("abcdefg");
  expect(feed.complete).toBe(true);
  expect(await feed.more()).toEqual([]);
});

for (const missing of ["page-1-acd", "page-2-efg"]) {
  test(`a read-back that fails on ${missing} fails the load, and the next \`more\` reads the index again and skips no photo`, async () => {
    const { reads, source, state } = sourceOf(bucketOf("abcdefg"));
    const feed = createFeed(source);
    await feed.start();

    const newer = bucketOf("acdefg");
    const pages = new Map(newer.pages);
    pages.delete(missing);
    state.bucket = { ...newer, pages };

    expect(await feed.more()).toBeNull();
    expect(ids(feed.photos)).toBe("abc");
    expect(feed.complete).toBe(false);

    state.bucket = newer;
    reads.length = 0;

    expect(ids((await feed.more()) ?? [])).toBe("defg");
    expect(reads[0]).toBe("index (fresh)");
    expect(ids(feed.photos)).toBe("abcdefg");
    expect(feed.complete).toBe(true);
  });
}

test("a failed read-back against a smaller index leaves the feed incomplete, so the next `more` shows the photo that moved back", async () => {
  const { source, state } = sourceOf(bucketOf("abcdefg"));
  const feed = createFeed(source);
  await feed.start();
  await feed.more();

  // `b` and `f` are unpublished: pages `acd`, `eg`. The read-back fails first.
  const newer = bucketOf("acdeg");
  state.bucket = { ...newer, pages: new Map() };

  expect(await feed.more()).toBeNull();
  expect(feed.complete).toBe(false);

  state.bucket = newer;

  expect(ids((await feed.more()) ?? [])).toBe("g");
  expect(ids(feed.photos)).toBe("abcdefg");
  expect(feed.complete).toBe(true);
});

test("a photo published at the front while another is removed shows after the photos already shown, not among them", async () => {
  const { source, state } = sourceOf(bucketOf("abcdefg"));
  const feed = createFeed(source);
  await feed.start();

  // `n` is published first and `b` and `c` are unpublished: pages `nad`, `efg`.
  state.bucket = bucketOf("nadefg");

  expect(ids((await feed.more()) ?? [])).toBe("defg");
  expect(ids(feed.photos)).toBe("abcdefg");
  expect(feed.complete).toBe(true);
});

test("an index that shrinks below the loaded point ends the feed without a photo shown twice", async () => {
  const { source, state } = sourceOf(bucketOf("abcdefg"));
  const feed = createFeed(source);
  await feed.start();
  await feed.more();

  state.bucket = bucketOf("bd");

  expect(await feed.more()).toEqual([]);
  expect(ids(feed.photos)).toBe("abcdef");
  expect(feed.complete).toBe(true);
});

test("an index that is empty after the reread ends the feed", async () => {
  const { source, state } = sourceOf(bucketOf("abcdefg"));
  const feed = createFeed(source);
  await feed.start();

  state.bucket = bucketOf("");

  expect(await feed.more()).toEqual([]);
  expect(feed.complete).toBe(true);
});

test("a page that still fails after a fresh index fails the load and keeps the photos already loaded", async () => {
  const { source, state } = sourceOf(bucketOf("abcdefg"));
  const feed = createFeed(source);
  await feed.start();

  state.bucket = { ...bucketOf("abcdefg"), pages: new Map() };

  expect(await feed.more()).toBeNull();
  expect(ids(feed.photos)).toBe("abc");
  expect(feed.complete).toBe(false);
});

test("an index that fails to load fails the start and reads no page", async () => {
  const reads: string[] = [];

  const feed = createFeed({
    index: async () => {
      reads.push("index");

      return await Promise.resolve(null);
    },
    page: async (path) => {
      reads.push(path);

      return await Promise.resolve(null);
    },
  });

  expect(await feed.start()).toBe(false);
  expect(reads).toEqual(["index"]);
});
