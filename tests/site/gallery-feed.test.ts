import { expect, test } from "bun:test";

import type { GalleryIndex, Photo } from "../../src/lib/gallery";
import { createFeed } from "../../src/lib/gallery-feed";
import type { GallerySource } from "../../src/lib/gallery-feed";

const PAGE_SIZE = 3;

const photo = (name: string): Photo => {
  const id = name.repeat(64).slice(0, 64);
  const size = { height: 320, path: `photos/${id}/w480-x.webp`, width: 480 };
  return {
    id,
    publishedAt: "2026-11-10T18:04:00.000Z",
    sizes: { w1200: size, w2400: size, w480: size },
  };
};

/** A bucket at one moment: the index and the pages it names, keyed by a
    path that names the page's photos, as a content hash would. */
const bucketOf = (names: string) => {
  const photos = [...names].map(photo);
  const pages = new Map<string, Photo[]>();
  for (let start = 0; start < photos.length; start += PAGE_SIZE) {
    const page = photos.slice(start, start + PAGE_SIZE);
    pages.set(
      `page-${start / PAGE_SIZE + 1}-${page.map((p) => p.id[0]).join("")}`,
      page
    );
  }
  const index: GalleryIndex = {
    pageSize: PAGE_SIZE,
    pages: [...pages.keys()],
    photoCount: photos.length,
  };
  return { index, pages };
};

/** Serves `bucket`, which a test may replace, and records every read. */
const sourceOf = (initial: ReturnType<typeof bucketOf>) => {
  const reads: string[] = [];
  const state = { bucket: initial };
  const source: GallerySource = {
    index: (fresh) => {
      reads.push(fresh ? "index (fresh)" : "index");
      return Promise.resolve(state.bucket.index);
    },
    page: (path) => {
      reads.push(path);
      return Promise.resolve(state.bucket.pages.get(path) ?? null);
    },
  };
  return { reads, source, state };
};

const ids = (photos: readonly Photo[]) => photos.map((p) => p.id[0]).join("");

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
    index: () => {
      reads.push("index");
      return Promise.resolve(null);
    },
    page: (path) => {
      reads.push(path);
      return Promise.resolve(null);
    },
  });

  expect(await feed.start()).toBe(false);
  expect(reads).toEqual(["index"]);
});
