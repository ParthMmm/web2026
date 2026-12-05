/* The /photos/ page in the browser. The page ships its shell; this fetches
   the gallery index and its first page, fills the grid, adds the next page
   as the grid nears its end, and runs the larger view: a modal <dialog> with
   Left, Right, Home, End, Escape and a touch swipe, whose URL is
   `/photos/#<id>`. */

import type { Photo } from "../lib/gallery";
import {
  altText,
  aspectRatio,
  caption,
  firstRowCount,
  idFromHash,
  imageUrl,
  sizesFor,
  srcset,
  step,
  swipeStep,
  tileSizes,
} from "../lib/gallery";
import { createFeed } from "../lib/gallery-feed";
import type { Feed, GallerySource } from "../lib/gallery-feed";
import { indexOf, pageOf } from "../lib/gallery-manifest";

const LOAD_TIMEOUT_MS = 15_000;
/** The next page loads once the last tile is within half a screen of view. */
const NEAR_END = "0px 0px 50% 0px";
/** The unit on a computed length, such as the root's `16px`. */
const PX = /px$/u;
/** The larger view never asks for more than this. */
const LARGE_SIZES = ["w1200", "w2400"] as const;

/** How far each key moves through the photos. Home and End go to the ends. */
const KEY_STEPS = new Map([
  ["ArrowLeft", -1],
  ["ArrowRight", 1],
  ["End", Number.POSITIVE_INFINITY],
  ["Home", Number.NEGATIVE_INFINITY],
]);

type State = "loading" | "ready" | "empty" | "failed";

const MESSAGES: Record<Exclude<State, "ready">, string> = {
  empty: "No photos yet.",
  failed: "The photos didn’t load.",
  loading: "Loading photos…",
};

const part = <T extends Element>(root: ParentNode, selector: string): T => {
  const element = root.querySelector<T>(selector);
  if (element === null) {
    throw new Error(`The photo gallery is missing ${selector}.`);
  }
  return element;
};

const INDEX_PATH = "v2/index.json";

const gallerySource = (base: string): GallerySource => {
  const read = async <T>(
    path: string,
    fresh: boolean,
    parse: (response: Response) => Promise<T | null>
  ): Promise<T | null> => {
    try {
      const response = await fetch(`${base}/${path}`, {
        cache: fresh ? "reload" : "default",
        signal: AbortSignal.timeout(LOAD_TIMEOUT_MS),
      });
      return response.ok ? await parse(response) : null;
    } catch {
      return null;
    }
  };
  return {
    index: (fresh) => read(INDEX_PATH, fresh, indexOf),
    page: (path) => read(path, false, pageOf),
  };
};

const tileImage = (base: string, photo: Photo, eager: boolean) => {
  const { w480 } = photo.sizes;
  const img = document.createElement("img");
  img.alt = altText(photo);
  img.width = w480.width;
  img.height = w480.height;
  img.decoding = "async";
  img.loading = eager ? "eager" : "lazy";
  /* srcset and sizes before src, so the browser picks once. */
  img.sizes = tileSizes(photo);
  img.srcset = srcset(base, photo);
  img.src = imageUrl(base, w480);
  return img;
};

export const mountGallery = (root: HTMLElement): void => {
  const base = root.dataset.galleryBase;
  if (base === undefined || base === "") {
    return;
  }
  const status = part<HTMLElement>(root, ".status");
  const retry = part<HTMLButtonElement>(root, ".retry");
  const grid = part<HTMLUListElement>(root, ".photo-grid");
  const viewer = part<HTMLDialogElement>(root, ".viewer");
  const stage = part<HTMLElement>(viewer, ".stage");
  const large = part<HTMLImageElement>(viewer, ".large");
  const count = part<HTMLElement>(viewer, ".count");
  const meta = part<HTMLElement>(viewer, ".meta");
  const previous = part<HTMLButtonElement>(viewer, ".previous");
  const next = part<HTMLButtonElement>(viewer, ".next");
  const close = part<HTMLButtonElement>(viewer, ".close");
  const moreFailed = part<HTMLElement>(root, ".more-failed");
  const retryMore = part<HTMLButtonElement>(moreFailed, ".retry");

  const source = gallerySource(base);
  let feed: Feed = createFeed(source);
  let tiles: HTMLAnchorElement[] = [];
  let current = 0;
  /* The touch a swipe follows, and whether the last one moved a photo. */
  let touch: { id: number; x: number; y: number } | null = null;
  let swiped = false;

  const setState = (state: State) => {
    root.dataset.state = state;
    const total = feed.photoCount;
    status.textContent =
      state === "ready"
        ? `${total} ${total === 1 ? "photo" : "photos"}`
        : MESSAGES[state];
    grid.hidden = state !== "ready";
    retry.hidden = state !== "failed";
  };

  const show = (index: number) => {
    const photo = feed.photos[index];
    if (photo === undefined) {
      return;
    }
    current = index;
    const { w2400 } = photo.sizes;
    /* The tile's image, already loaded, holds the frame until the larger
       one arrives, so switching photos never flashes an empty box. */
    const placeholder = tiles[index]?.querySelector("img")?.currentSrc ?? "";
    large.style.backgroundImage =
      placeholder === "" ? "" : `url("${placeholder}")`;
    large.style.setProperty("--ar", String(aspectRatio(photo)));
    large.alt = altText(photo);
    large.width = w2400.width;
    large.height = w2400.height;
    large.sizes = sizesFor(photo);
    large.srcset = srcset(base, photo, LARGE_SIZES);
    large.src = imageUrl(base, photo.sizes.w1200);
    count.textContent = `${index + 1} of ${feed.photoCount}`;
    meta.textContent = caption(photo);
    previous.ariaDisabled = String(index === 0);
    next.ariaDisabled = String(index >= feed.photoCount - 1);
    history.replaceState(null, "", `#${photo.id}`);
  };

  const open = (index: number) => {
    show(index);
    if (!viewer.open) {
      viewer.showModal();
    }
  };

  const tile = (photo: Photo, index: number, eager: boolean) => {
    const link = document.createElement("a");
    link.className = "photo-tile";
    link.href = `#${photo.id}`;
    link.append(tileImage(base, photo, eager));
    link.addEventListener("click", (event) => {
      /* A modified click opens the shareable link in a new tab as usual. */
      const modified =
        event.metaKey || event.ctrlKey || event.shiftKey || event.altKey;
      if (modified || event.button !== 0) {
        return;
      }
      event.preventDefault();
      open(index);
    });
    const item = document.createElement("li");
    item.style.setProperty("--ar", String(aspectRatio(photo)));
    item.append(link);
    return { item, link };
  };

  /* Watches the last tile, so the next page loads as the grid nears its
     end. Watching again after each page reports the new last tile at once,
     even when it is already in range. Set up once `loadMore` exists. */
  let nearEnd: IntersectionObserver | null = null;

  const watchEnd = () => {
    nearEnd?.disconnect();
    const last = grid.lastElementChild;
    if (last !== null && !feed.complete) {
      nearEnd?.observe(last);
    }
  };

  /* Adds a tile for each loaded photo that has none yet, so two loads that
     share one page add it once. Only the first page's first row loads at
     once; the grid is hidden until it fills, so the column is its width. */
  const addTiles = () => {
    const from = tiles.length;
    const eager =
      from === 0
        ? firstRowCount(feed.photos.map(aspectRatio), {
            column: root.clientWidth,
            rem: Number(
              getComputedStyle(document.documentElement).fontSize.replace(
                PX,
                ""
              )
            ),
            viewport: window.innerWidth,
          })
        : 0;
    const added = feed.photos
      .slice(from)
      .map((photo, offset) =>
        tile(photo, from + offset, from + offset < eager)
      );
    tiles.push(...added.map(({ link }) => link));
    grid.append(...added.map(({ item }) => item));
    watchEnd();
  };

  const loadMore = async (): Promise<boolean> => {
    const added = await feed.more();
    /* A later page that fails keeps the grid and says so below it. */
    moreFailed.hidden = added !== null;
    if (added === null) {
      nearEnd?.disconnect();
      return false;
    }
    addTiles();
    return true;
  };

  nearEnd = new IntersectionObserver(
    (entries) => {
      if (entries.some((entry) => entry.isIntersecting)) {
        loadMore();
      }
    },
    { rootMargin: NEAR_END }
  );

  /* Loads pages while `wanted` holds and the gallery has more. */
  const loadWhile = async (wanted: () => boolean): Promise<void> => {
    // oxlint-disable-next-line no-await-in-loop -- each page depends on the one before
    while (wanted() && !feed.complete && (await loadMore())) {
      // Each pass loads one page.
    }
  };

  /* Right past the last loaded photo, and End, load the pages they need. */
  const go = async (delta: number) => {
    await loadWhile(() => current + delta >= feed.photos.length);
    const target = step(current, delta, feed.photos.length);
    if (viewer.open && target !== current) {
      show(target);
    }
  };

  /* A shared link can name a photo on a later page; load pages until it
     shows up or the gallery ends. */
  const openFromHash = async () => {
    const id = idFromHash(location.hash);
    const listed = () => feed.photos.some((photo) => photo.id === id);
    if (id !== null) {
      await loadWhile(() => !listed());
    }
    const index = feed.photos.findIndex((photo) => photo.id === id);
    if (index !== -1) {
      open(index);
    } else if (viewer.open) {
      viewer.close();
    }
  };

  const load = async () => {
    feed = createFeed(source);
    tiles = [];
    grid.replaceChildren();
    moreFailed.hidden = true;
    setState("loading");
    if (!(await feed.start())) {
      setState("failed");
      return;
    }
    addTiles();
    setState(feed.photos.length === 0 ? "empty" : "ready");
    openFromHash();
  };

  large.addEventListener("load", () => {
    large.style.backgroundImage = "";
  });
  previous.addEventListener("click", () => go(-1));
  next.addEventListener("click", () => go(1));
  close.addEventListener("click", () => viewer.close());
  /* A touch swipe across the photo moves one photo. A second finger, as in
     a pinch, or a scroll the browser takes over ends the swipe. */
  viewer.addEventListener("pointerdown", (event) => {
    swiped = false;
    const onStage =
      event.target instanceof Node && stage.contains(event.target);
    touch =
      onStage && event.pointerType === "touch" && event.isPrimary
        ? { id: event.pointerId, x: event.clientX, y: event.clientY }
        : null;
  });
  stage.addEventListener("pointerup", (event) => {
    if (touch?.id !== event.pointerId) {
      return;
    }
    const delta = swipeStep(touch, { x: event.clientX, y: event.clientY });
    touch = null;
    if (delta !== 0) {
      swiped = true;
      go(delta);
    }
  });
  stage.addEventListener("pointercancel", () => {
    touch = null;
  });
  /* A click on the empty space around the photo closes it, as Escape does,
     unless it ends a swipe. */
  viewer.addEventListener("click", (event) => {
    if (swiped) {
      swiped = false;
      return;
    }
    if (event.target === viewer || event.target === stage) {
      viewer.close();
    }
  });
  viewer.addEventListener("keydown", (event) => {
    if (event.altKey || event.ctrlKey || event.metaKey) {
      return;
    }
    const delta = KEY_STEPS.get(event.key);
    if (delta !== undefined) {
      event.preventDefault();
      go(delta);
    }
  });
  /* Focus goes back to the tile of the photo on screen, which is not the
     tile that opened the view once the reader has moved through a few. */
  viewer.addEventListener("close", () => {
    history.replaceState(null, "", `${location.pathname}${location.search}`);
    large.removeAttribute("src");
    large.removeAttribute("srcset");
    tiles[current]?.focus();
  });
  retry.addEventListener("click", () => {
    load();
  });
  retryMore.addEventListener("click", () => {
    loadMore();
  });
  window.addEventListener("hashchange", () => {
    openFromHash();
  });

  load();
};
