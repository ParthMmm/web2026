/* Loads the gallery a page at a time: the index and its first page to
   start, then one page per `more`. A page's path names its bytes, so a page
   that is gone means the index is older than the bucket: the feed reads the
   index again, once, and goes on from the photos it already has, skipping
   any it has shown. */

import type { GalleryIndex, Photo } from "./gallery";

/** Where the gallery's index and pages come from. Each read resolves `null`
    for any failure, including a body that does not follow the contract. */
export interface GallerySource {
  /** The index's `all` list, past the browser's cache when `fresh`. */
  readonly index: (fresh: boolean) => Promise<GalleryIndex | null>;
  /** The photos on the page at `path`, a path the index named. */
  readonly page: (path: string) => Promise<Photo[] | null>;
}

export interface Feed {
  /** Every photo loaded so far, in gallery order. It grows in place. */
  readonly photos: readonly Photo[];
  /** The number of photos in the gallery, from the latest index. */
  readonly photoCount: number;
  /** True once every page the index names has loaded. */
  readonly complete: boolean;
  /** Loads the index and its first page; false when either fails. */
  start: () => Promise<boolean>;
  /** Loads the next page and resolves the photos it added, or `null` when
      it failed. A call during a load shares that load. */
  more: () => Promise<readonly Photo[] | null>;
}

export const createFeed = (source: GallerySource): Feed => {
  let index: GalleryIndex = { pageSize: 1, pages: [], photoCount: 0 };
  /** The next page to load, counted from 0. */
  let next = 0;
  let loading: Promise<readonly Photo[] | null> | null = null;
  const photos: Photo[] = [];
  const seen = new Set<string>();

  const readIndex = async (fresh: boolean): Promise<boolean> => {
    const parsed = await source.index(fresh);
    if (parsed !== null) {
      index = parsed;
    }
    return parsed !== null;
  };

  const readPage = (number: number): Promise<Photo[] | null> => {
    const path = index.pages[number];
    return path === undefined ? Promise.resolve(null) : source.page(path);
  };

  const add = (page: readonly Photo[]): Photo[] => {
    const added = page.filter((photo) => !seen.has(photo.id));
    for (const photo of added) {
      seen.add(photo.id);
      photos.push(photo);
    }
    return added;
  };

  const loadNext = async (): Promise<readonly Photo[] | null> => {
    if (next >= index.pages.length) {
      return [];
    }
    let page = await readPage(next);
    if (page === null) {
      if (!(await readIndex(true))) {
        return null;
      }
      next = Math.floor(photos.length / index.pageSize);
      if (next >= index.pages.length) {
        return [];
      }
      page = await readPage(next);
      if (page === null) {
        return null;
      }
    }
    next += 1;
    return add(page);
  };

  const more = (): Promise<readonly Photo[] | null> => {
    loading ??= (async () => {
      try {
        return await loadNext();
      } finally {
        loading = null;
      }
    })();
    return loading;
  };

  return {
    get complete() {
      return next >= index.pages.length;
    },
    more,
    get photoCount() {
      return index.photoCount;
    },
    photos,
    start: async () => (await readIndex(false)) && (await more()) !== null,
  };
};
