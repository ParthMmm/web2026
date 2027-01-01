/* The /photos/ page in the browser. The page ships its shell; this fetches
   the gallery index and its first page, fills the grid, adds the next page
   as the grid nears its end, and runs the larger view: a modal <dialog> with
   Left, Right, Home, End, Escape and a touch swipe, whose URL is
   `/photos/#<id>`. Above the grid, the index's albums show as links, and a
   radio group of its tags narrows the grid to one tag's photos, named in the
   URL as `?tag=<id>`. An album link shows that album's photos in the
   owner's order, named in the URL as `?album=<id>`, with a link back. */

import { count as countVisit } from "../lib/count/count";
import type { Photo } from "../lib/gallery";
import {
  altText,
  aspectRatio,
  firstRowCount,
  idFromHash,
  imageUrl,
  metaLine,
  showWords,
  sizesFor,
  srcset,
  step,
  swipeStep,
  tileSizes,
} from "../lib/gallery";
import { createFeed } from "../lib/gallery-feed";
import type { Feed, GallerySource } from "../lib/gallery-feed";
import { indexOf, pageOf } from "../lib/gallery-manifest";
import { createPager } from "../lib/gallery-pager";
import type { NearWatcher, Pager } from "../lib/gallery-pager";
import {
  choiceStep,
  emptyMessage,
  isAlbumList,
  listFromSearch,
  searchFor,
} from "../lib/gallery-tags";
import type { AlbumChoice, ListKey, TagChoice } from "../lib/gallery-tags";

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

const MESSAGES: Record<Exclude<State, "ready" | "empty">, string> = {
  failed: "The photos didn’t load.",
  loading: "Loading photos…",
};

const part = <T extends Element>(
  root: ParentNode,
  selector: string,
  ctor: abstract new () => T
): T => {
  const element = root.querySelector(selector);

  if (!(element instanceof ctor)) {
    throw new TypeError(`The photo gallery is missing ${selector}.`);
  }

  return element;
};

const INDEX_PATH = "v2/index.json";

interface Listed {
  tags: TagChoice[];
  albums: AlbumChoice[];
}

/** Reads the list `chosen()` names, and hands each index's tags and albums
    to `onListed`. */
const gallerySource = (
  base: string,
  chosen: () => ListKey,
  onListed: (listed: Listed) => void
): GallerySource => {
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
    index: async (fresh) =>
      await read(INDEX_PATH, fresh, async (response) => {
        const parsed = await indexOf(response, chosen());

        if (parsed !== null) {
          onListed(parsed);
        }

        return parsed?.index ?? null;
      }),
    page: async (path) => await read(path, false, pageOf),
  };
};

/* Reports the watched tile once it comes within half a screen of view. */
const nearEnd = (near: () => Promise<boolean>): NearWatcher<Element> => {
  const observer = new IntersectionObserver(
    (entries) => {
      if (entries.some((entry) => entry.isIntersecting)) {
        void near();
      }
    },
    { rootMargin: NEAR_END }
  );

  return {
    stop: () => {
      observer.disconnect();
    },
    watch: (target) => {
      observer.observe(target);
    },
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

/** An album's link: its cover, title and count. A plain link, so a modified
    click opens the album in a new tab. */
const albumLink = (base: string, album: AlbumChoice) => {
  const link = document.createElement("a");
  link.className = "album";
  link.href = searchFor(album.list);
  const img = document.createElement("img");
  img.alt = "";
  img.width = album.cover.width;
  img.height = album.cover.height;
  img.decoding = "async";
  img.loading = "lazy";
  img.src = imageUrl(base, album.cover);
  const title = document.createElement("span");
  title.className = "album-title";
  title.textContent = album.title;
  const count = document.createElement("span");
  count.className = "album-count";
  count.textContent = `${album.photoCount} ${album.photoCount === 1 ? "photo" : "photos"}`;
  link.append(img, title, count);
  const item = document.createElement("li");
  item.append(link);

  return { item, link };
};

/* An unmodified click on an album link, or on the link back, stays on the
   page; a modified one opens the link as usual. */
const followsInPage = (event: MouseEvent) =>
  !(event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) &&
  event.button === 0;

const GRID_LABEL = "Photos, newest first";
const ALBUM_GRID_LABEL = "Photos, in album order";

export const mountGallery = (root: HTMLElement): void => {
  const base = root.dataset.galleryBase;

  if (base === undefined || base === "") {
    return;
  }

  const status = part(root, ".status", HTMLElement);
  const retry = part(root, ".retry", HTMLButtonElement);
  const grid = part(root, ".photo-grid", HTMLUListElement);
  const viewer = part(root, ".viewer", HTMLDialogElement);
  const stage = part(viewer, ".stage", HTMLElement);
  const large = part(viewer, ".large", HTMLImageElement);
  const title = part(viewer, ".photo-title", HTMLElement);
  const words = part(viewer, ".photo-caption", HTMLElement);
  const count = part(viewer, ".count", HTMLElement);
  const meta = part(viewer, ".meta", HTMLElement);
  const previous = part(viewer, ".previous", HTMLButtonElement);
  const next = part(viewer, ".next", HTMLButtonElement);
  const close = part(viewer, ".close", HTMLButtonElement);
  const moreFailed = part(root, ".more-failed", HTMLElement);
  const retryMore = part(moreFailed, ".retry", HTMLButtonElement);
  const tagGroup = part(root, ".tags", HTMLElement);
  const albumSection = part(root, ".albums", HTMLElement);
  const albumList = part(albumSection, "ul", HTMLUListElement);
  const albumHead = part(root, ".album-head", HTMLElement);
  const albumTitle = part(albumHead, ".album-name", HTMLElement);
  const backLink = part(albumHead, ".back", HTMLAnchorElement);

  let list: ListKey = listFromSearch(location.search);
  let tags: TagChoice[] = [];
  let albums: AlbumChoice[] = [];
  /** Each album's link, and the list it opens. */
  let albumLinks: { link: HTMLAnchorElement; list: ListKey }[] = [];
  /** The album the reader came back from, whose link takes focus. */
  let leftAlbum: ListKey | null = null;
  /** Each choice's button, and the list it shows. */
  let choices: { button: HTMLButtonElement; list: ListKey }[] = [];

  const source = gallerySource(
    base,
    () => list,
    (listed) => {
      ({ albums, tags } = listed);
    }
  );

  let feed: Feed = createFeed(source);
  let pager: Pager | null = null;
  let tiles: HTMLAnchorElement[] = [];
  let current = 0;
  /* The touch a swipe follows, and whether the last one moved a photo. */
  let touch: { id: number; x: number; y: number } | null = null;
  let swiped = false;

  const readyMessage = () => {
    const total = feed.photoCount;
    const counted = `${total} ${total === 1 ? "photo" : "photos"}`;
    const tag = tags.find((choice) => choice.list === list);

    return tag === undefined ? counted : `${counted} tagged ${tag.label}`;
  };

  const setState = (state: State) => {
    root.dataset.state = state;

    if (state === "ready") {
      status.textContent = readyMessage();
    } else if (state === "empty") {
      status.textContent = emptyMessage(list);
    } else {
      status.textContent = MESSAGES[state];
    }

    grid.hidden = state !== "ready";
    retry.hidden = state !== "failed";
  };

  /* Album links show beside every list but an album's own. They are rebuilt
     only when the albums change, so a link keeps focus. */
  const showAlbums = () => {
    const inAlbum = isAlbumList(list);

    const same =
      albums.length === albumLinks.length &&
      albums.every(
        (album, index) =>
          albumLinks[index]?.list === album.list &&
          albumLinks[index]?.link.textContent?.startsWith(album.title)
      );

    if (!same) {
      const built = albums.map((album) => ({
        ...albumLink(base, album),
        list: album.list,
      }));

      albumLinks = built.map(({ link, list: opens }) => ({
        link,
        list: opens,
      }));
      albumList.replaceChildren(...built.map(({ item }) => item));
    }

    albumSection.hidden = inAlbum || albums.length === 0;
    albumHead.hidden = !inAlbum;
    tagGroup.hidden ||= inAlbum;
    grid.ariaLabel = inAlbum ? ALBUM_GRID_LABEL : GRID_LABEL;
    albumTitle.textContent =
      albums.find((album) => album.list === list)?.title ?? "Album";

    if (leftAlbum !== null) {
      albumLinks.find((album) => album.list === leftAlbum)?.link.focus();
      leftAlbum = null;
    }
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
    showWords(title, photo.title);
    showWords(words, photo.caption);
    meta.textContent = metaLine(photo);
    previous.ariaDisabled = String(index === 0);
    next.ariaDisabled = String(index >= feed.photoCount - 1);
    history.replaceState(null, "", `#${photo.id}`);
  };

  const open = (index: number) => {
    show(index);

    if (!viewer.open) {
      viewer.showModal();
      countVisit("photo_opened");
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

    return grid.lastElementChild;
  };

  const loadMore = async (): Promise<boolean> => (await pager?.more()) ?? false;

  /* One choice is checked and in the tab order, as in any radio group. A
     link to a tag the index no longer lists checks none, so All takes the
     tab stop. */
  const markChosen = () => {
    const checked = choices.findIndex((choice) => choice.list === list);

    for (const [index, { button }] of choices.entries()) {
      button.ariaChecked = String(index === checked);
      button.tabIndex = index === Math.max(checked, 0) ? 0 : -1;
    }
  };

  /* The choices follow the latest index; they are rebuilt only when its tags
     change, so a choice keeps focus while its photos load. */
  const showTags = () => {
    const wanted = [{ label: "All", list: "all" as const }, ...tags];

    const same =
      wanted.length === choices.length &&
      wanted.every(
        (tag, index) =>
          choices[index]?.list === tag.list &&
          choices[index]?.button.textContent === tag.label
      );

    if (!same) {
      choices = wanted.map((tag) => {
        const button = document.createElement("button");
        button.type = "button";
        button.role = "radio";
        button.textContent = tag.label;

        return { button, list: tag.list };
      });
      tagGroup.replaceChildren(...choices.map(({ button }) => button));
    }

    tagGroup.hidden = tags.length === 0 && list === "all";
    markChosen();
  };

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
    const started = createFeed(source);
    feed = started;
    pager?.stop();
    pager = createPager({
      addTiles,
      feed,
      /* A later page that fails keeps the grid and says so below it. */
      showFailed: (failed) => {
        moreFailed.hidden = !failed;
      },
      watcher: nearEnd,
    });
    tiles = [];
    grid.replaceChildren();
    moreFailed.hidden = true;
    setState("loading");
    showAlbums();
    const loaded = await pager.start();

    /* A newer choice started its own load; this one's answer is stale. */
    if (feed !== started) {
      return;
    }

    if (!loaded) {
      setState("failed");

      return;
    }

    showTags();
    showAlbums();
    setState(feed.photos.length === 0 ? "empty" : "ready");
    void openFromHash();
  };

  /* Choosing a tag keeps the URL in step, so the filtered gallery is a link
     and Back leaves the page as before. Opening an album, or leaving one,
     is a step Back undoes. */
  const choose = (chosen: ListKey, entry: "replace" | "push" = "replace") => {
    if (chosen === list) {
      return;
    }

    if (isAlbumList(list) && !isAlbumList(chosen)) {
      leftAlbum = list;
    }

    if (chosen !== "all" && !isAlbumList(chosen)) {
      countVisit("photo_tag_chosen");
    }

    list = chosen;
    const url = `${location.pathname}${searchFor(list)}`;

    if (entry === "push") {
      history.pushState(null, "", url);
    } else {
      history.replaceState(null, "", url);
    }

    markChosen();
    void load();
  };

  albumList.addEventListener("click", (event) => {
    const clicked = albumLinks.find(
      ({ link }) => event.target instanceof Node && link.contains(event.target)
    );

    if (clicked !== undefined && followsInPage(event)) {
      event.preventDefault();
      choose(clicked.list, "push");
      albumTitle.focus();
    }
  });
  backLink.addEventListener("click", (event) => {
    if (followsInPage(event)) {
      event.preventDefault();
      choose("all", "push");
    }
  });
  window.addEventListener("popstate", () => {
    const wanted = listFromSearch(location.search);

    if (wanted !== list) {
      if (isAlbumList(list) && !isAlbumList(wanted)) {
        leftAlbum = list;
      }

      list = wanted;
      markChosen();
      void load();
    }
  });

  tagGroup.addEventListener("click", (event) => {
    const clicked = choices.find(
      ({ button }) =>
        event.target instanceof Node && button.contains(event.target)
    );

    if (clicked !== undefined) {
      choose(clicked.list);
    }
  });
  tagGroup.addEventListener("keydown", (event) => {
    const from = choices.findIndex(
      ({ button }) => button === document.activeElement
    );

    const to = choiceStep(event.key, Math.max(from, 0), choices.length);
    const target = to === null ? undefined : choices[to];

    if (target === undefined) {
      return;
    }

    event.preventDefault();
    target.button.focus();
    choose(target.list);
  });

  large.addEventListener("load", () => {
    large.style.backgroundImage = "";
  });
  previous.addEventListener("click", () => {
    void go(-1);
  });
  next.addEventListener("click", () => {
    void go(1);
  });
  close.addEventListener("click", () => {
    viewer.close();
  });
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
      void go(delta);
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
      void go(delta);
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
    void load();
  });
  retryMore.addEventListener("click", () => {
    void loadMore();
  });
  window.addEventListener("hashchange", () => {
    void openFromHash();
  });

  void load();
};
