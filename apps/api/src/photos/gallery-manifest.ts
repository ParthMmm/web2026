import { Array as Arr, Context, DateTime, Order, Schema } from "effect";

import { PhotoDetails, PhotoId } from "./domain.ts";
import type { DerivativeKind, Manifest } from "./domain.ts";
import { publicKey } from "./internal/keys.ts";

/*
 * The public gallery, version 2, is a small index plus fixed-size pages. The
 * index names each list, today only `all`, with its photo count, page size
 * and page paths; a page holds up to `pageSize` photos in gallery order. A
 * page's path carries the SHA-256 of its bytes, so a path never changes what
 * it serves: a visitor's cached index can point at a page that is gone, never
 * at a newer one. The index has a short max-age. A later list, such as
 * `tags/<id>` or `albums/<id>`, adds a key under `lists` with the same shape.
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

/** Relative to the gallery base URL, like a photo's size paths. */
const PagePath = Schema.String.check(
  Schema.isPattern(/^v2\/all\/page-[1-9]\d*-[0-9a-f]{64}\.json$/u)
);

export const GalleryList = Schema.Struct({
  pageCount: Count,
  pageSize: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)),
  pages: Schema.Array(PagePath),
  photoCount: Count,
}).check(
  Schema.makeFilter((list) =>
    list.pageCount === list.pages.length &&
    list.pageCount === Math.ceil(list.photoCount / list.pageSize)
      ? undefined
      : "pageCount must equal the number of pages and fit photoCount at pageSize"
  )
);

export const GalleryIndex = Schema.Struct({
  generatedAt: Schema.DateTimeUtcFromString,
  lists: Schema.Struct({ all: GalleryList }),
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

const photoOf = ({
  details,
  manifest,
  photoId,
  publishedAt,
}: GalleryEntry): GalleryPhotoValue => {
  const size = (kind: DerivativeKind) => ({
    height: manifest[kind].height,
    path: publicKey(photoId, kind, manifest[kind].sha256),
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

export const galleryIndex = (
  all: { readonly pages: readonly string[]; readonly pageSize: number },
  photoCount: number,
  generatedAt: DateTime.Utc
): GalleryIndexValue => ({
  generatedAt,
  lists: {
    all: {
      pageCount: all.pages.length,
      pageSize: all.pageSize,
      pages: all.pages,
      photoCount,
    },
  },
  version: 2,
});

const encodeIndexJson = Schema.encodeSync(Schema.fromJsonString(GalleryIndex));
const encodePageJson = Schema.encodeSync(Schema.fromJsonString(GalleryPage));
const utf8 = new TextEncoder();

export const encodeGalleryIndex = (index: GalleryIndexValue): Uint8Array =>
  utf8.encode(encodeIndexJson(index));

export const encodeGalleryPage = (page: GalleryPageValue): Uint8Array =>
  utf8.encode(encodePageJson(page));
