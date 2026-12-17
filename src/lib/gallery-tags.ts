/* The lists /photos/ can show. The index names one list per tag that a
   published photo carries, and one per album that holds one; the page shows
   the tags as a row of choices and the albums as links. The chosen list
   rides in the URL as `?tag=<id>` or `?album=<id>`, so a filtered gallery or
   an album is a link. Nothing here touches the DOM. */

/** A list the index names: every photo, one tag's photos, or one album's. */
export type ListKey = "all" | `tags/${number}` | `albums/${number}`;

/** One album a visitor can open. */
export interface AlbumChoice {
  list: `albums/${number}`;
  title: string;
  photoCount: number;
  /** The first photo's smallest size. */
  cover: { width: number; height: number; path: string };
}

/** One tag a visitor can choose. */
export interface TagChoice {
  list: ListKey;
  label: string;
  photoCount: number;
}

/** A tag or album ID as the API writes it: digits with no leading zero. */
const LIST_ID = /^[1-9]\d{0,9}$/u;
const TAG_LIST = /^tags\/[1-9]\d{0,9}$/u;
const ALBUM_LIST = /^albums\/[1-9]\d{0,9}$/u;

export const isTagList = (key: string): key is `tags/${number}` =>
  TAG_LIST.test(key);

export const isAlbumList = (key: string): key is `albums/${number}` =>
  ALBUM_LIST.test(key);

/** The list a URL's query names, or `all` when it names none or a bad one.
    An album wins over a tag, since an album view shows no tags. */
export const listFromSearch = (search: string): ListKey => {
  const query = new URLSearchParams(search);
  const album = query.get("album") ?? "";

  if (LIST_ID.test(album)) {
    return `albums/${Number(album)}`;
  }

  const tag = query.get("tag") ?? "";

  return LIST_ID.test(tag) ? `tags/${Number(tag)}` : "all";
};

/** The query that names `list`: empty for every photo. */
export const searchFor = (list: ListKey): string => {
  if (isAlbumList(list)) {
    return `?album=${list.slice("albums/".length)}`;
  }

  return list === "all" ? "" : `?tag=${list.slice("tags/".length)}`;
};

/** What the page says when the chosen list holds no photos. */
export const emptyMessage = (list: ListKey): string => {
  if (isAlbumList(list)) {
    return "No photos in this album.";
  }

  return list === "all" ? "No photos yet." : "No photos with this tag.";
};

/** How each key moves through the choices, as in any radio group: the
    arrows go to the next or previous one and wrap, Home and End go to the
    ends. */
export const choiceStep = (
  key: string,
  index: number,
  count: number
): number | null => {
  if (count === 0) {
    return null;
  }

  switch (key) {
    case "ArrowRight":
    case "ArrowDown": {
      return (index + 1) % count;
    }

    case "ArrowLeft":
    case "ArrowUp": {
      return (index - 1 + count) % count;
    }

    case "Home": {
      return 0;
    }

    case "End": {
      return count - 1;
    }

    default: {
      return null;
    }
  }
};
