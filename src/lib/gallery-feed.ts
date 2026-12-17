/* Loads the gallery a page at a time: the index and its first page to
   start, then one page per `more`. A page's path names its bytes, so a page
   that is gone means the index is older than the bucket: the feed reads the
   index again, once, and goes on from the photos it already has, skipping
   any it has shown. A photo removed from the gallery moves every later photo
   back, so the feed goes back from the page it expected to the last page
   that starts with a photo it has shown, and adds the photos after the last
   one it has shown. Until that read-back succeeds, each `more` reads the
   index again and tries it again. */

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
  /** True from a page that is gone until the read-back after it succeeds;
      `next` counts pages of an older index until then. */
  let resuming = false;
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

  const readPage = async (number: number): Promise<Photo[] | null> => {
    const path = index.pages[number];

    return path === undefined ? null : await source.page(path);
  };

  const add = (page: readonly Photo[]): Photo[] => {
    const added = page.filter((photo) => !seen.has(photo.id));

    for (const photo of added) {
      seen.add(photo.id);
      photos.push(photo);
    }

    return added;
  };

  /** Reads page `number` and, while its first photo is one not yet shown,
      the pages before it. Photos keep their order, so a page that starts
      with a shown photo has no unseen photo before it. Resolves the pages in
      gallery order, or `null` when a page fails. */
  const readBackFrom = async (number: number): Promise<Photo[][] | null> => {
    if (number < 0) {
      return [];
    }

    const page = await readPage(number);

    if (page === null) {
      return null;
    }

    const [first] = page;

    if (first === undefined || seen.has(first.id)) {
      return [page];
    }

    const before = await readBackFrom(number - 1);

    return before === null ? null : [...before, page];
  };

  /** Adds the photos of `pages` that follow the last photo already shown,
      so a photo published before the loaded point does not show out of
      order. */
  const addAfterShown = (pages: readonly Photo[][]): Photo[] => {
    const read = pages.flat();
    const lastShown = read.findLastIndex((photo) => seen.has(photo.id));

    return add(read.slice(lastShown + 1));
  };

  const loadNext = async (): Promise<readonly Photo[] | null> => {
    if (!resuming) {
      if (next >= index.pages.length) {
        return [];
      }

      const page = await readPage(next);

      if (page !== null) {
        next += 1;

        return add(page);
      }

      resuming = true;
    }

    if (!(await readIndex(true))) {
      return null;
    }

    // A removed photo moves later ones back, so the loaded count can point
    // past a photo not yet shown; read back from there.
    const last = Math.min(
      Math.floor(photos.length / index.pageSize),
      index.pages.length - 1
    );

    const pages = await readBackFrom(last);

    if (pages === null) {
      return null;
    }

    resuming = false;
    next = last + 1;

    return addAfterShown(pages);
  };

  const more = async (): Promise<readonly Photo[] | null> => {
    loading ??= (async () => {
      try {
        return await loadNext();
      } finally {
        loading = null;
      }
    })();

    return await loading;
  };

  return {
    get complete() {
      return !resuming && next >= index.pages.length;
    },
    more,
    get photoCount() {
      return index.photoCount;
    },
    photos,
    start: async () => (await readIndex(false)) && (await more()) !== null,
  };
};
