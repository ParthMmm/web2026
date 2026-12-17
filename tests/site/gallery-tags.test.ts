import { expect, test } from "bun:test";

import { createFeed } from "../../src/lib/gallery-feed";
import type { GallerySource } from "../../src/lib/gallery-feed";
import {
  parseIndex,
  parsePage,
  parseTags,
} from "../../src/lib/gallery-manifest";
import {
  choiceStep,
  emptyMessage,
  listFromSearch,
  searchFor,
} from "../../src/lib/gallery-tags";
import type { ListKey } from "../../src/lib/gallery-tags";

const SHA = "c".repeat(64);
const PAGE_SIZE = 2;

const wirePhoto = (name: string) => {
  const id = name.repeat(64).slice(0, 64);

  const size = (key: string) => ({
    height: 320,
    path: `photos/${id}/${key}-${SHA}.webp`,
    width: 480,
  });

  return {
    id,
    publishedAt: "2026-11-10T18:04:00.000Z",
    sizes: { w1200: size("w1200"), w2400: size("w2400"), w480: size("w480") },
  };
};

interface WireList {
  pageCount: number;
  pageSize: number;
  pages: string[];
  photoCount: number;
  label?: string | number;
}

interface WireIndex {
  generatedAt: string;
  lists: Partial<Record<string, WireList>>;
  version: number;
}

/** A bucket as the API writes it: `all` holds every photo, and each tag the
    photos named in `tags`, as JSON the browser fetches. */
const bucketOf = (names: string, tags: Record<string, [string, string]>) => {
  const pages = new Map<string, { photos: ReturnType<typeof wirePhoto>[] }>();

  const listOf = (list: string, members: string): WireList => {
    const paths: string[] = [];

    for (let start = 0; start < members.length; start += PAGE_SIZE) {
      const path = `v2/${list}/page-${paths.length + 1}-${SHA}.json`;
      pages.set(path, {
        photos: Array.from(members.slice(start, start + PAGE_SIZE), wirePhoto),
      });
      paths.push(path);
    }

    return {
      pageCount: paths.length,
      pageSize: PAGE_SIZE,
      pages: paths,
      photoCount: members.length,
    };
  };

  const entries: readonly [string, WireList][] = [
    ["all", listOf("all", names)],
    ...Object.entries(tags).map(
      ([key, [label, members]]): [string, WireList] => [
        key,
        { ...listOf(key, members), label },
      ]
    ),
  ];

  const index: WireIndex = {
    generatedAt: "2026-11-10T18:05:00.000Z",
    lists: Object.fromEntries(entries),
    version: 2,
  };

  return { index, pages };
};

/** What the page reads for `list`: the same parsers the browser runs on
    each response, over the bucket's JSON. */
const sourceOf = (
  { index, pages }: ReturnType<typeof bucketOf>,
  list: ListKey
): GallerySource & { reads: string[] } => {
  const reads: string[] = [];

  return {
    index: async () => {
      reads.push("v2/index.json");

      return await Promise.resolve(parseIndex(index, list));
    },
    page: async (path) => {
      reads.push(path);

      return await Promise.resolve(parsePage(pages.get(path)));
    },
    reads,
  };
};

const letters = (photos: readonly { id: string }[]) =>
  photos.map((photo) => photo.id[0]).join("");

const BUCKET = bucketOf("abcdef", {
  "tags/12": ["film", "a"],
  "tags/3": ["Sea", "bdf"],
});

test("choosing a tag loads only its photos, in the gallery's order, from its own pages", async () => {
  const source = sourceOf(BUCKET, "tags/3");
  const feed = createFeed(source);

  expect(await feed.start()).toBe(true);
  expect(letters(feed.photos)).toBe("bd");
  expect(feed.photoCount).toBe(3);
  await feed.more();
  expect(letters(feed.photos)).toBe("bdf");
  expect(feed.complete).toBe(true);
  expect(source.reads).toEqual([
    "v2/index.json",
    `v2/tags/3/page-1-${SHA}.json`,
    `v2/tags/3/page-2-${SHA}.json`,
  ]);

  const all = createFeed(sourceOf(BUCKET, "all"));
  await all.start();
  expect(letters(all.photos)).toBe("ab");
  expect(all.photoCount).toBe(6);
});

test("a tag the index no longer lists is an empty gallery that says so, not a failed load", async () => {
  const feed = createFeed(sourceOf(BUCKET, "tags/99"));

  expect(await feed.start()).toBe(true);
  expect(feed.photos).toEqual([]);
  expect(feed.complete).toBe(true);
  expect(emptyMessage("tags/99")).toBe("No photos with this tag.");
  expect(emptyMessage("all")).toBe("No photos yet.");
});

test("the index's tags come in label order without case, and a tag list outside the contract is left out", () => {
  const { index } = BUCKET;
  expect(parseTags(index)).toEqual([
    { label: "film", list: "tags/12", photoCount: 1 },
    { label: "Sea", list: "tags/3", photoCount: 3 },
  ]);

  const sea = index.lists["tags/3"];

  const withBroken = {
    ...index,
    lists: {
      ...index.lists,
      albums: sea,
      "tags/04": { ...sea, label: "Leading zero" },
      "tags/5": { ...sea, label: 5 },
      "tags/6": { ...sea, label: "  " },
      "tags/7": { ...sea, label: "Wrong pages" },
      "tags/8": {
        label: "Nothing",
        pageCount: 0,
        pageSize: 2,
        pages: [],
        photoCount: 0,
      },
    },
  };

  expect(parseTags(withBroken).map((tag) => tag.list)).toEqual([
    "tags/12",
    "tags/3",
  ]);
  expect(parseTags("<html>")).toEqual([]);
});

test("a tag list may name only its own pages, so it can never lead the page to another list's or a private path", () => {
  const { index } = BUCKET;
  const { all } = index.lists;

  const borrowed = {
    ...index,
    lists: { ...index.lists, "tags/3": { ...all, label: "Sea" } },
  };

  expect(parseIndex(borrowed, "tags/3")).toBeNull();
  expect(parseIndex(borrowed, "all")).not.toBeNull();
  expect(
    parseIndex(
      { ...index, lists: { "tags/3": index.lists["tags/3"] } },
      "tags/3"
    )
  ).toBeNull();
});

test("the arrow keys, Home and End move through the tag choices as in any radio group, and wrap", () => {
  expect(choiceStep("ArrowRight", 0, 3)).toBe(1);
  expect(choiceStep("ArrowDown", 2, 3)).toBe(0);
  expect(choiceStep("ArrowLeft", 0, 3)).toBe(2);
  expect(choiceStep("ArrowUp", 2, 3)).toBe(1);
  expect(choiceStep("Home", 2, 3)).toBe(0);
  expect(choiceStep("End", 0, 3)).toBe(2);
  expect(choiceStep("Enter", 1, 3)).toBeNull();
  expect(choiceStep("ArrowRight", 0, 0)).toBeNull();
});

test("the chosen tag rides in the URL as ?tag=<id>, and a bad value shows every photo", () => {
  expect(listFromSearch("?tag=12")).toBe("tags/12");
  expect(searchFor("tags/12")).toBe("?tag=12");
  expect(listFromSearch(searchFor("tags/3"))).toBe("tags/3");
  expect(searchFor("all")).toBe("");

  for (const search of [
    "",
    "?tag=",
    "?tag=0",
    "?tag=007",
    "?tag=x",
    "?tag=../all",
  ]) {
    expect(listFromSearch(search)).toBe("all");
  }
});
