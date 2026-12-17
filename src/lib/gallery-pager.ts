/* Loads the gallery's next page as the grid nears its end: it watches the
   last tile, and when the watcher reports that tile near the view, it loads
   a page, adds its tiles and watches the new last tile. The watcher is
   passed in, so a test can report "near" without a browser. */

import type { Feed } from "./gallery-feed";

/** Watches one target at a time for coming near the view. */
export interface NearWatcher<T> {
  readonly watch: (target: T) => void;
  readonly stop: () => void;
}

export interface PagerOptions<T> {
  readonly feed: Feed;
  /** Makes the watcher, which calls `near` when its target comes near. */
  readonly watcher: (near: () => Promise<boolean>) => NearWatcher<T>;
  /** Adds a tile for each loaded photo that has none; returns the last tile. */
  readonly addTiles: () => T | null;
  /** Shows, or hides, the note that a later page failed to load. */
  readonly showFailed: (failed: boolean) => void;
}

export interface Pager {
  /** Loads the index and the first page, adds their tiles and watches the
      last one; false when the load failed. */
  readonly start: () => Promise<boolean>;
  /** Loads the next page and adds its tiles; false when it failed. */
  readonly more: () => Promise<boolean>;
  readonly stop: () => void;
}

export const createPager = <T>({
  addTiles,
  feed,
  showFailed,
  watcher: makeWatcher,
}: PagerOptions<T>): Pager => {
  let watcher: NearWatcher<T> | null = null;

  /* Watching again after each page reports the new last tile at once, even
     when it is already near. */
  const show = () => {
    const last = addTiles();
    watcher?.stop();

    if (last !== null && !feed.complete) {
      watcher?.watch(last);
    }
  };

  const more = async (): Promise<boolean> => {
    const added = await feed.more();
    showFailed(added === null);

    if (added === null) {
      watcher?.stop();

      return false;
    }

    show();

    return true;
  };

  watcher = makeWatcher(more);

  return {
    more,
    start: async () => {
      const started = await feed.start();

      if (started) {
        show();
      }

      return started;
    },
    stop: () => {
      watcher?.stop();
    },
  };
};
