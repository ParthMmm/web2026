import { expect, test } from "bun:test";

import { createFeed } from "../../src/lib/gallery-feed";
import { createPager } from "../../src/lib/gallery-pager";
import { bucketOf, ids, sourceOf } from "./gallery-bucket";

/** What the test's watcher holds: the pager's "near" call, and the tile it
    watches, if any. */
interface TestWatcher {
  near: () => Promise<boolean>;
  watching: string | null;
}

/** A pager over `names` whose tiles are photo letters, with a watcher the
    test reports "near" through, as the browser's scroll would. */
const pagerOf = (names: string) => {
  const { reads, source, state } = sourceOf(bucketOf(names));
  const feed = createFeed(source);
  const tiles: string[] = [];

  const watcher: TestWatcher = {
    near: async () => await Promise.resolve(false),
    watching: null,
  };

  const failures: boolean[] = [];

  const pager = createPager<string>({
    addTiles: () => {
      tiles.push(...ids(feed.photos.slice(tiles.length)).split(""));

      return tiles.at(-1) ?? null;
    },
    feed,
    showFailed: (failed) => {
      failures.push(failed);
    },
    watcher: (near) => {
      watcher.near = near;

      return {
        stop: () => {
          watcher.watching = null;
        },
        watch: (target) => {
          watcher.watching = target;
        },
      };
    },
  });

  return { failures, pager, reads, state, tiles, watcher };
};

test("at mount the pager reads the index and only the first page, and the next page once the last tile comes near", async () => {
  const { pager, reads, tiles, watcher } = pagerOf("abcdefg");

  expect(await pager.start()).toBe(true);
  expect(reads).toEqual(["index", "page-1-abc"]);
  expect(tiles.join("")).toBe("abc");
  expect(watcher.watching).toBe("c");

  // The reader scrolls: the last tile comes near the view.
  expect(await watcher.near()).toBe(true);
  expect(reads).toEqual(["index", "page-1-abc", "page-2-def"]);
  expect(tiles.join("")).toBe("abcdef");
  expect(watcher.watching).toBe("f");

  expect(await watcher.near()).toBe(true);
  expect(reads).toEqual(["index", "page-1-abc", "page-2-def", "page-3-g"]);
  expect(tiles.join("")).toBe("abcdefg");
  // The last page is in, so nothing is watched.
  expect(watcher.watching).toBeNull();
});

test("a later page that fails keeps the tiles, shows the note and stops watching, and a retry goes on", async () => {
  const { failures, pager, state, tiles, watcher } = pagerOf("abcdefg");
  await pager.start();
  const { bucket } = state;

  state.bucket = { ...bucket, pages: new Map() };
  expect(await watcher.near()).toBe(false);
  expect(tiles.join("")).toBe("abc");
  expect(failures.at(-1)).toBe(true);
  expect(watcher.watching).toBeNull();

  state.bucket = bucket;
  expect(await pager.more()).toBe(true);
  expect(tiles.join("")).toBe("abcdef");
  expect(failures.at(-1)).toBe(false);
  expect(watcher.watching).toBe("f");
});
