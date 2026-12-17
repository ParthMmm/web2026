/* The gallery's boundary. The /photos/ page fetches `<base>/v2/index.json`
   and the pages it names in the browser, so a publish shows without a
   rebuild, and nothing from them reaches the page until it parses here. A
   page path must be one of the chosen list's own pages, and a photo path one
   of the photo's three published WebP sizes, so the page can never request
   an original or a private object, whatever a response holds. */

import type { Exposure, GalleryIndex, Photo, Size, SizeKey } from "./gallery";
import { HEX_64 } from "./gallery";
import type { AlbumChoice, ListKey, TagChoice } from "./gallery-tags";
import { isAlbumList, isTagList } from "./gallery-tags";

const SIZE_FILE = /^w(?:480|1200|2400)-[0-9a-f]{64}\.webp$/u;

const PAGE_PATH =
  /^v2\/(?<list>all|(?:tags|albums)\/[1-9]\d*)\/page-(?<number>[1-9]\d*)-[0-9a-f]{64}\.json$/u;

/** Orders two names by UTF-16 code unit after lowercasing, so the order
    does not depend on the process locale. */
const compareWithoutCase = (a: string, b: string): number => {
  const left = a.toLowerCase();
  const right = b.toLowerCase();

  return Number(left > right) - Number(left < right);
};

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const isDimension = (value: unknown): value is number =>
  typeof value === "number" && Number.isInteger(value) && value > 0;

/** A size whose path is one photo's `key` WebP; `id` is that photo's, or any
    photo ID when `null`, as for an album's cover. */
const parseSize = (
  value: unknown,
  id: string | null,
  key: SizeKey
): Size | null => {
  if (!(
    isRecord(value) &&
    isDimension(value.width) &&
    isDimension(value.height)
  )) {
    return null;
  }

  const { path } = value;

  if (typeof path !== "string") {
    return null;
  }

  const [folder, photoId, file, ...rest] = path.split("/");

  const valid =
    rest.length === 0 &&
    folder === "photos" &&
    photoId !== undefined &&
    (id === null ? HEX_64.test(photoId) : photoId === id) &&
    file !== undefined &&
    SIZE_FILE.test(file) &&
    file.startsWith(`${key}-`);

  return valid ? { height: value.height, path, width: value.width } : null;
};

const optionalText = (value: unknown): string | undefined | null => {
  if (value === undefined) {
    return undefined;
  }

  return typeof value === "string" ? value : null;
};

const isPositiveInteger = (value: unknown): value is number =>
  typeof value === "number" && Number.isInteger(value) && value > 0;

const isPositiveNumber = (value: unknown): value is number =>
  typeof value === "number" && Number.isFinite(value) && value > 0;

/** `undefined` when absent, `null` when present but not a `T`. */
const optional = <T>(
  value: unknown,
  is: (value: unknown) => value is T
): T | undefined | null => {
  if (value === undefined) {
    return undefined;
  }

  return is(value) ? value : null;
};

const isExposure = (value: unknown): value is Exposure =>
  isRecord(value) &&
  isPositiveInteger(value.numerator) &&
  isPositiveInteger(value.denominator);

type Details = Omit<Photo, "id" | "publishedAt" | "sizes">;

/** The details a photo carries as text. */
const TEXT_DETAILS = [
  "alt",
  "camera",
  "capturedAt",
  "caption",
  "film",
  "lens",
  "title",
] as const;

/** The details a photo carries, or `null` when one has the wrong type. Only
    these keys are copied, whatever else the photo holds. */
const parseDetails = (value: Record<string, unknown>): Details | null => {
  const details: Details = {};

  for (const key of TEXT_DETAILS) {
    const text = optionalText(value[key]);

    if (text === null) {
      return null;
    }

    if (text !== undefined) {
      details[key] = text;
    }
  }

  const exposure = optional(value.exposure, isExposure);
  const fNumber = optional(value.fNumber, isPositiveNumber);
  const focalLengthMm = optional(value.focalLengthMm, isPositiveNumber);
  const iso = optional(value.iso, isPositiveInteger);

  if (
    exposure === null ||
    fNumber === null ||
    focalLengthMm === null ||
    iso === null
  ) {
    return null;
  }

  if (exposure !== undefined) {
    const { denominator, numerator } = exposure;
    details.exposure = { denominator, numerator };
  }

  if (fNumber !== undefined) {
    details.fNumber = fNumber;
  }

  if (focalLengthMm !== undefined) {
    details.focalLengthMm = focalLengthMm;
  }

  if (iso !== undefined) {
    details.iso = iso;
  }

  return details;
};

const parsePhoto = (value: unknown): Photo | null => {
  if (!isRecord(value)) {
    return null;
  }

  const { id, publishedAt, sizes } = value;

  if (
    typeof id !== "string" ||
    !HEX_64.test(id) ||
    typeof publishedAt !== "string" ||
    !isRecord(sizes)
  ) {
    return null;
  }

  const w480 = parseSize(sizes.w480, id, "w480");
  const w1200 = parseSize(sizes.w1200, id, "w1200");
  const w2400 = parseSize(sizes.w2400, id, "w2400");
  const details = parseDetails(value);

  if (w480 === null || w1200 === null || w2400 === null || details === null) {
    return null;
  }

  return { ...details, id, publishedAt, sizes: { w1200, w2400, w480 } };
};

const isCount = (value: unknown): value is number =>
  typeof value === "number" && Number.isInteger(value) && value >= 0;

/** Each path is page `n` of `list`, in order from 1. */
const isPageList = (value: unknown, list: ListKey): value is string[] =>
  Array.isArray(value) &&
  value.every((path, index) => {
    const groups =
      typeof path === "string" ? PAGE_PATH.exec(path)?.groups : undefined;

    return groups?.list === list && groups.number === String(index + 1);
  });

const parseList = (value: unknown, list: ListKey): GalleryIndex | null => {
  if (!isRecord(value)) {
    return null;
  }

  const { pageCount, pageSize, pages, photoCount } = value;

  const valid =
    isCount(photoCount) &&
    isDimension(pageSize) &&
    isPageList(pages, list) &&
    pageCount === pages.length &&
    pageCount === Math.ceil(photoCount / pageSize);

  return valid ? { pageSize, pages, photoCount } : null;
};

/** A tag or album with no published photo has no list; it reads as an
    empty one. */
const NO_PHOTOS: GalleryIndex = { pageSize: 1, pages: [], photoCount: 0 };

const listsOf = (value: unknown) =>
  isRecord(value) && value.version === 2 && isRecord(value.lists)
    ? value.lists
    : null;

/** The index's `list`, `all` unless named, or `null` when the value does
    not follow version 2 of the contract. Lists other than `list` are not
    read, so a later version can add them. */
export const parseIndex = (
  value: unknown,
  list: ListKey = "all"
): GalleryIndex | null => {
  const lists = listsOf(value);

  if (lists === null || parseList(lists.all, "all") === null) {
    return null;
  }

  const found = lists[list];

  return found === undefined && list !== "all"
    ? NO_PHOTOS
    : parseList(found, list);
};

/** The tags the index lists, by label without case. A tag list that does
    not follow the contract is left out, and the rest still show. */
export const parseTags = (value: unknown): TagChoice[] => {
  const lists = listsOf(value) ?? {};

  return Object.entries(lists)
    .flatMap(([key, entry]): TagChoice[] => {
      if (!isTagList(key) || !isRecord(entry)) {
        return [];
      }

      const list = key;
      const parsed = parseList(entry, list);
      const { label } = entry;

      return parsed !== null &&
        parsed.photoCount > 0 &&
        typeof label === "string" &&
        label.trim() !== ""
        ? [{ label, list, photoCount: parsed.photoCount }]
        : [];
    })
    .toSorted((a, b) => compareWithoutCase(a.label, b.label));
};

/** The albums the index lists, by title without case. An album list that
    does not follow the contract, or whose cover is not a published WebP,
    is left out, and the rest still show. */
export const parseAlbums = (value: unknown): AlbumChoice[] => {
  const lists = listsOf(value) ?? {};

  return Object.entries(lists)
    .flatMap(([key, entry]): AlbumChoice[] => {
      if (!isAlbumList(key) || !isRecord(entry)) {
        return [];
      }

      const list = key;
      const parsed = parseList(entry, list);
      const cover = parseSize(entry.cover, null, "w480");
      const { title } = entry;

      return parsed !== null &&
        parsed.photoCount > 0 &&
        cover !== null &&
        typeof title === "string" &&
        title.trim() !== ""
        ? [{ cover, list, photoCount: parsed.photoCount, title }]
        : [];
    })
    .toSorted((a, b) => compareWithoutCase(a.title, b.title));
};

/** A page's photos, or `null` when the value does not follow the contract.
    A partly valid page is a failed load, not a shorter one. */
export const parsePage = (value: unknown): Photo[] | null => {
  if (!isRecord(value) || !Array.isArray(value.photos)) {
    return null;
  }

  const photos: Photo[] = [];
  const seen = new Set<string>();

  for (const raw of value.photos) {
    const photo = parsePhoto(raw);

    if (photo === null || seen.has(photo.id)) {
      return null;
    }

    seen.add(photo.id);
    photos.push(photo);
  }

  return photos;
};

const parsedBody = async <T>(
  response: Response,
  parse: (value: unknown) => T | null
): Promise<T | null> => {
  try {
    const body: unknown = await response.json();

    return parse(body);
  } catch {
    return null;
  }
};

/** One list of the index a response holds, with the tags and albums it
    lists, or `null` when its body is not JSON or does not follow the
    contract. */
export const indexOf = async (
  response: Response,
  list: ListKey
): Promise<{
  index: GalleryIndex;
  tags: TagChoice[];
  albums: AlbumChoice[];
} | null> =>
  await parsedBody(response, (value) => {
    const index = parseIndex(value, list);

    return index === null
      ? null
      : { albums: parseAlbums(value), index, tags: parseTags(value) };
  });

/** The photos a page response holds, or `null` as for `indexOf`. */
export const pageOf = async (response: Response): Promise<Photo[] | null> =>
  await parsedBody(response, parsePage);
