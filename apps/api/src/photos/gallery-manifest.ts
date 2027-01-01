import { Array as Arr, Context, DateTime, Order, Schema } from "effect";

import { PhotoDetails, PhotoId } from "./domain.ts";
import type { AlbumId, DerivativeKind, Manifest, TagId } from "./domain.ts";
import { copyKey } from "./internal/keys.ts";

/*
 * The public gallery, version 2, is a small index plus fixed-size pages. The
 * index names each list with its photo count, page size and page paths: `all`
 * holds every published photo, and `tags/<id>` the published photos that
 * carry tag `<id>`, with the tag's label. A tag with no published photo has no
 * list. A page holds up to `pageSize` photos in gallery order. A page's path
 * carries the SHA-256 of its bytes, so a path never changes what it serves: a
 * visitor's cached index can point at a page that is gone, never at a newer
 * one. The index has a short max-age. `albums/<id>` holds an album's
 * published photos in the owner's order, with the album's title and the
 * first photo's smallest size as its cover; an album with no published photo
 * has no list. A later list adds a key under `lists` with the same shape.
 */

/** Photos per page. The gallery shows about 15 per screen on a laptop. */
export const GALLERY_PAGE_SIZE = 48;

/** The page size the gallery writer uses; tests provide a small one. */
export const GalleryPageSize = Context.Reference<number>(
  "@web2026/api/GalleryPageSize",
  { defaultValue: () => GALLERY_PAGE_SIZE }
);

const GallerySize = Schema.Struct({
  height: Schema.Int,
  /** Relative to the gallery base URL, such as `/gallery/`. */
  path: Schema.String,
  width: Schema.Int,
});

export const GalleryPhoto = Schema.Struct({
  ...PhotoDetails.fields,
  id: PhotoId,
  publishedAt: Schema.DateTimeUtcFromString,
  // oxlint-disable-next-line sort-keys -- smallest first, in the Manifest's order
  sizes: Schema.Struct({
    w480: GallerySize,
    w1200: GallerySize,
    w2400: GallerySize,
  }),
});

type GalleryPhotoValue = typeof GalleryPhoto.Type;

const Count = Schema.Int.check(Schema.isGreaterThanOrEqualTo(0));

/** A list's name in the index and in its page paths. */
export type GalleryListKey = "all" | `tags/${number}` | `albums/${number}`;

export const tagListKey = (tagId: TagId): GalleryListKey => `tags/${tagId}`;

export const albumListKey = (albumId: AlbumId): `albums/${number}` =>
  `albums/${albumId}`;

/** Relative to the gallery base URL, like a photo's size paths. */
const PagePath = Schema.String.check(
  Schema.isPattern(
    /^v2\/(?:all|(?:tags|albums)\/[1-9]\d*)\/page-[1-9]\d*-[0-9a-f]{64}\.json$/u
  )
);

const listFields = {
  pageCount: Count,
  pageSize: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)),
  pages: Schema.Array(PagePath),
  photoCount: Count,
};

const pagesFit = Schema.makeFilter(
  (list: {
    pageCount: number;
    pageSize: number;
    pages: readonly string[];
    photoCount: number;
  }) =>
    list.pageCount === list.pages.length &&
    list.pageCount === Math.ceil(list.photoCount / list.pageSize)
      ? undefined
      : "pageCount must equal the number of pages and fit photoCount at pageSize"
);

export const GalleryList = Schema.Struct(listFields).check(pagesFit);

/** A tag's list carries the tag's label, so the gallery can name it without another read. */
export const TagGalleryList = Schema.Struct({
  ...listFields,
  label: Schema.String,
}).check(pagesFit);

/** An album's list carries its title and cover, so the gallery can show the album without another read. */
export const AlbumGalleryList = Schema.Struct({
  ...listFields,
  cover: GallerySize,
  title: Schema.String,
}).check(pagesFit);

export const GalleryIndex = Schema.Struct({
  generatedAt: Schema.DateTimeUtcFromString,
  lists: Schema.StructWithRest(Schema.Struct({ all: GalleryList }), [
    Schema.Record(
      Schema.TemplateLiteral(["tags/", Schema.Number]),
      TagGalleryList
    ),
    Schema.Record(
      Schema.TemplateLiteral(["albums/", Schema.Number]),
      AlbumGalleryList
    ),
  ]),
  version: Schema.Literal(2),
});

type GalleryIndexValue = typeof GalleryIndex.Type;

export const GalleryPage = Schema.Struct({
  photos: Schema.Array(GalleryPhoto),
  /** Absent until a key these bytes would hash to was removed; each higher revision makes new bytes, so a removed key is never named again. Readers ignore it. */
  revision: Schema.optionalKey(
    Schema.Int.check(Schema.isGreaterThanOrEqualTo(1))
  ),
});

type GalleryPageValue = typeof GalleryPage.Type;

export interface GalleryEntry {
  readonly photoId: PhotoId;
  readonly generation: number;
  readonly manifest: Manifest;
  readonly publishedAt: DateTime.Utc;
  readonly details: PhotoDetails;
}

const byCapturedAt: Order.Order<GalleryPhotoValue> = (self, that) => {
  if (self.capturedAt === that.capturedAt) {
    return 0;
  }

  if (self.capturedAt === undefined) {
    return 1;
  }

  if (that.capturedAt === undefined) {
    return -1;
  }

  return Order.flip(Order.String)(self.capturedAt, that.capturedAt);
};

/** Captured time newest first, photos without one after those with one; then published time newest first; then ID. */
const galleryOrder = Order.combineAll<GalleryPhotoValue>([
  byCapturedAt,
  Order.mapInput(Order.flip(DateTime.Order), (photo) => photo.publishedAt),
  Order.mapInput(Order.String, (photo) => photo.id),
]);

const photoOf = (entry: GalleryEntry): GalleryPhotoValue => {
  const { details, manifest, photoId, publishedAt } = entry;

  const size = (kind: DerivativeKind) => ({
    height: manifest[kind].height,
    path: copyKey(entry, kind),
    width: manifest[kind].width,
  });

  return {
    ...details,
    id: photoId,
    publishedAt,
    sizes: { w1200: size("w1200"), w2400: size("w2400"), w480: size("w480") },
  };
};

/** Every published photo in gallery order, cut into pages of `pageSize`. */
export const galleryPages = (
  entries: readonly GalleryEntry[],
  pageSize: number
): readonly GalleryPageValue[] =>
  Arr.chunksOf(entries.map(photoOf).toSorted(galleryOrder), pageSize).map(
    (photos) => ({ photos })
  );

/** An album's published photos, in the order given, cut into pages of `pageSize`. */
export const albumPages = (
  entries: readonly GalleryEntry[],
  pageSize: number
): readonly GalleryPageValue[] =>
  Arr.chunksOf(entries.map(photoOf), pageSize).map((photos) => ({ photos }));

/** The cover an album's list shows: its first photo's smallest size. */
export const coverOf = (entry: GalleryEntry) => photoOf(entry).sizes.w480;

/** One list's pages as the writer stored them. */
export interface WrittenList {
  readonly pages: readonly string[];
  readonly pageSize: number;
  readonly photoCount: number;
}

const listOf = ({ pageSize, pages, photoCount }: WrittenList) => ({
  pageCount: pages.length,
  pageSize,
  pages,
  photoCount,
});

export interface WrittenAlbum extends WrittenList {
  readonly albumId: AlbumId;
  readonly title: string;
  readonly cover: typeof GallerySize.Type;
}

/** The index naming `all`, each tag's list and each album's list, in the order given. */
export const galleryIndex = (
  all: WrittenList,
  tags: readonly (WrittenList & {
    readonly tagId: TagId;
    readonly label: string;
  })[],
  albums: readonly WrittenAlbum[],
  generatedAt: DateTime.Utc
): GalleryIndexValue => {
  const tagLists = Object.fromEntries(
    tags.map((tag) => [
      tagListKey(tag.tagId),
      { ...listOf(tag), label: tag.label },
    ])
  );

  const albumLists = Object.fromEntries(
    albums.map((album) => [
      albumListKey(album.albumId),
      { ...listOf(album), cover: album.cover, title: album.title },
    ])
  );

  return {
    generatedAt,
    lists: { ...tagLists, ...albumLists, all: listOf(all) },
    version: 2,
  };
};

const encodeIndexJson = Schema.encodeSync(Schema.fromJsonString(GalleryIndex));
const encodePageJson = Schema.encodeSync(Schema.fromJsonString(GalleryPage));
const utf8 = new TextEncoder();

export const encodeGalleryIndex = (index: GalleryIndexValue): Uint8Array =>
  utf8.encode(encodeIndexJson(index));

export const encodeGalleryPage = (page: GalleryPageValue): Uint8Array =>
  utf8.encode(encodePageJson(page));
