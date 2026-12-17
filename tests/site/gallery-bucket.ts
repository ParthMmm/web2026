import type { GalleryIndex, Photo } from "../../src/lib/gallery";
import type { GallerySource } from "../../src/lib/gallery-feed";

/* A gallery bucket in memory, for the feed and pager tests. */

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
export const bucketOf = (names: string) => {
  const photos = names.split("").map(photo);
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
export const sourceOf = (initial: ReturnType<typeof bucketOf>) => {
  const reads: string[] = [];
  const state = { bucket: initial };

  const source: GallerySource = {
    index: async (fresh) => {
      reads.push(fresh ? "index (fresh)" : "index");

      return await Promise.resolve(state.bucket.index);
    },
    page: async (path) => {
      reads.push(path);

      return await Promise.resolve(state.bucket.pages.get(path) ?? null);
    },
  };

  return { reads, source, state };
};

export const ids = (photos: readonly Photo[]) =>
  photos.map((p) => p.id[0]).join("");
