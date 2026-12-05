/* The tag filter on /photos/. The index names one list per tag that a
   published photo carries; the page shows them as a row of choices, and
   the chosen one rides in the URL as `?tag=<id>`, so a filtered gallery is a
   link. Nothing here touches the DOM. */

/** A list the index names: every photo, or one tag's photos. */
export type ListKey = "all" | `tags/${number}`;

/** One tag a visitor can choose. */
export interface TagChoice {
  list: ListKey;
  label: string;
  photoCount: number;
}

/** A tag ID as the API writes it: digits with no leading zero. */
const TAG_ID = /^[1-9]\d{0,9}$/u;
const TAG_LIST = /^tags\/[1-9]\d{0,9}$/u;

export const isTagList = (key: string): key is `tags/${number}` =>
  TAG_LIST.test(key);

/** The list a URL's query names, or `all` when it names none or a bad one. */
export const listFromSearch = (search: string): ListKey => {
  const tag = new URLSearchParams(search).get("tag") ?? "";
  return TAG_ID.test(tag) ? `tags/${Number(tag)}` : "all";
};

/** The query that names `list`: empty for every photo. */
export const searchFor = (list: ListKey): string =>
  list === "all" ? "" : `?tag=${list.slice("tags/".length)}`;

/** What the page says when the chosen list holds no photos. */
export const emptyMessage = (list: ListKey): string =>
  list === "all" ? "No photos yet." : "No photos with this tag.";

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
