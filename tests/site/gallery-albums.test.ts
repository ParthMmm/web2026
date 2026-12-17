import { expect, test } from "bun:test";
import { createHash } from "node:crypto";
import path from "node:path";

import { Schema } from "effect";

import { aspectRatio, firstRowCount } from "../../src/lib/gallery";
import { createFeed } from "../../src/lib/gallery-feed";
import type { GallerySource } from "../../src/lib/gallery-feed";
import {
  parseAlbums,
  parseIndex,
  parsePage,
  parseTags,
} from "../../src/lib/gallery-manifest";
import {
  emptyMessage,
  listFromSearch,
  searchFor,
} from "../../src/lib/gallery-tags";
import type { ListKey } from "../../src/lib/gallery-tags";

const FIXTURE = path.join(import.meta.dir, "../fixtures/gallery/public");

/** The seeded gallery's photo ID for seed `index`, as generate.ts names it. */
const seedId = (index: number) =>
  createHash("sha256").update(`gallery-fixture-${index}`).digest("hex");

/** What the page reads for `list` from the seeded gallery: the same parsers
    the browser runs on each response. */
const fixtureSource = (list: ListKey): GallerySource & { reads: string[] } => {
  const reads: string[] = [];

  return {
    index: async () => {
      reads.push("v2/index.json");

      return parseIndex(
        await Bun.file(path.join(FIXTURE, "v2/index.json")).json(),
        list
      );
    },
    page: async (page) => {
      reads.push(page);

      return parsePage(await Bun.file(path.join(FIXTURE, page)).json());
    },
    reads,
  };
};

const FixtureCover = Schema.Struct({
  height: Schema.Number,
  path: Schema.String,
  width: Schema.Number,
});

const FixtureList = Schema.Struct({
  pageCount: Schema.Number,
  pageSize: Schema.Number,
  pages: Schema.Array(Schema.String),
  photoCount: Schema.Number,
});

const FixtureAlbumList = Schema.Struct({
  cover: FixtureCover,
  pageCount: Schema.Number,
  pageSize: Schema.Number,
  pages: Schema.Array(Schema.String),
  photoCount: Schema.Number,
  title: Schema.String,
});

const FixtureIndex = Schema.Struct({
  generatedAt: Schema.String,
  lists: Schema.StructWithRest(
    Schema.Struct({
      "albums/4": FixtureAlbumList,
      all: FixtureList,
    }),
    [Schema.Record(Schema.String, Schema.Json)]
  ),
  version: Schema.Number,
});

const readIndex = async () =>
  Schema.decodeSync(Schema.fromJsonString(FixtureIndex))(
    await Bun.file(path.join(FIXTURE, "v2/index.json")).text()
  );

/** Loads every page of `list`, as the page does while the reader scrolls. */
const loadAll = async (list: ListKey) => {
  const source = fixtureSource(list);
  const feed = createFeed(source);
  expect(await feed.start()).toBe(true);

  // oxlint-disable-next-line no-await-in-loop -- each page depends on the one before
  while (!feed.complete && (await feed.more())) {
    // Each pass loads one page.
  }

  return { feed, reads: source.reads };
};

/* 16px rem; a phone's column is its width less the page's 1.5rem margins.
   The same viewports as gallery.test.ts. */
const PHONE = { column: 342, rem: 16, viewport: 390 };
const DESKTOP = { column: 960, rem: 16, viewport: 1440 };

test("the seeded gallery lists its albums by title, each with its count and its first photo as cover, and no tag reads as an album", async () => {
  const index = await readIndex();
  const albums = parseAlbums(index);

  expect(
    albums.map(({ list, photoCount, title }) => ({ list, photoCount, title }))
  ).toEqual([
    { list: "albums/4", photoCount: 4, title: "Green doors" },
    { list: "albums/9", photoCount: 1, title: "Square" },
  ]);
  expect(albums[0]?.cover.path).toStartWith(`photos/${seedId(5)}/w480-`);
  expect(parseTags(index).map((tag) => tag.list)).toEqual(["tags/2", "tags/5"]);
});

for (const [name, layout] of [
  ["phone", PHONE],
  ["desktop", DESKTOP],
] as const) {
  test(`opening an album on a ${name}-size viewport shows its published photos in the album's order, from its own pages, first row first`, async () => {
    const { feed, reads } = await loadAll(listFromSearch("?album=4"));
    const albumOrder = [5, 0, 3, 1].map(seedId);

    expect(feed.photos.map((photo) => photo.id)).toEqual(albumOrder);
    expect(feed.photoCount).toBe(4);
    expect(
      reads
        .filter((read) => read !== "v2/index.json")
        .map((read) => read.replace(/-[0-9a-f]{64}\.json$/u, ""))
    ).toEqual(["v2/albums/4/page-1", "v2/albums/4/page-2"]);

    /* The tiles that load at once are the album's first, in its order; the
       gallery's own first photo is not among them. */
    const firstRow = firstRowCount(feed.photos.map(aspectRatio), layout);
    expect(firstRow).toBeGreaterThan(0);
    expect(feed.photos.slice(0, firstRow).map((photo) => photo.id)).toEqual(
      albumOrder.slice(0, firstRow)
    );
    const all = await loadAll("all");
    expect(all.feed.photos[0]?.id).toBe(seedId(0));
    expect(feed.photos[0]?.id).not.toBe(all.feed.photos[0]?.id);
  });
}

test("an album the index no longer lists is an empty view that says so, not a failed load", async () => {
  const { feed } = await loadAll("albums/77");

  expect(feed.photos).toEqual([]);
  expect(feed.complete).toBe(true);
  expect(emptyMessage("albums/77")).toBe("No photos in this album.");
});

test("an album list may name only its own pages and a published WebP as cover, or it is left out", async () => {
  const index = await readIndex();
  const green = index.lists["albums/4"];
  const { all } = index.lists;

  const withBroken = {
    ...index,
    lists: {
      ...index.lists,
      "albums/04": { ...green, title: "Leading zero" },
      "albums/10": { ...green, cover: undefined, title: "No cover" },
      "albums/5": { ...green, title: 5 },
      "albums/6": { ...green, title: " " },
      "albums/7": { ...all, cover: green.cover, title: "Borrowed pages" },
      "albums/8": {
        ...green,
        cover: { ...green.cover, path: `photos/${seedId(1)}/original.jpg` },
        title: "Original cover",
      },
    },
  };

  expect(parseAlbums(withBroken).map((album) => album.list)).toEqual([
    "albums/4",
    "albums/9",
  ]);
  expect(parseIndex(withBroken, "albums/7")).toBeNull();
  expect(parseAlbums("<html>")).toEqual([]);
});

test("an open album rides in the URL as ?album=<id>, ahead of a tag, and a bad value shows every photo", () => {
  expect(listFromSearch("?album=4")).toBe("albums/4");
  expect(searchFor("albums/4")).toBe("?album=4");
  expect(listFromSearch(searchFor("albums/9"))).toBe("albums/9");
  expect(listFromSearch("?tag=2&album=4")).toBe("albums/4");
  expect(listFromSearch("?album=x&tag=2")).toBe("tags/2");

  for (const search of ["?album=", "?album=0", "?album=04", "?album=../all"]) {
    expect(listFromSearch(search)).toBe("all");
  }
});
