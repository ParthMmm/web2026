/* oxlint-disable max-classes-per-file -- one cohesive error vocabulary; each class is one wire contract. */
/* oxlint-disable unicorn/throw-new-error -- Schema.TaggedError is a curried class factory, not an Error constructor. */
import { Schema } from "effect";

const Hex64 = Schema.String.check(Schema.isPattern(/^[0-9a-f]{64}$/u));

export const Sha256 = Hex64.pipe(Schema.brand("Sha256"));

export type Sha256 = typeof Sha256.Type;

export const PhotoId = Hex64.pipe(Schema.brand("PhotoId"));

export type PhotoId = typeof PhotoId.Type;

/** The largest body the Worker takes. Derivatives go through the Worker, so none is larger. */
export const MAX_OBJECT_BYTES = 100 * 1024 * 1024;

/** The largest original. It goes straight to R2, whose limit for one PUT is 5 GiB. */
export const MAX_ORIGINAL_BYTES = 5_000_000_000;

export const ByteCount = Schema.Int.check(
  Schema.isBetween({ maximum: MAX_ORIGINAL_BYTES, minimum: 1 })
).pipe(Schema.brand("ByteCount"));

export type ByteCount = typeof ByteCount.Type;

const Original = Schema.Struct({ bytes: ByteCount, sha256: Sha256 });

const DerivativeByteCount = ByteCount.check(
  Schema.isLessThanOrEqualTo(MAX_OBJECT_BYTES)
);

const derivative = (longestEdge: number) => {
  const edge = Schema.Int.check(
    Schema.isBetween({ maximum: longestEdge, minimum: 1 })
  );

  return Schema.Struct({
    bytes: DerivativeByteCount,
    height: edge,
    sha256: Sha256,
    width: edge,
  });
};

// oxlint-disable-next-line sort-keys -- field order sets variantKinds and the stored JSON that ledger.markFinal compares as text
export const Manifest = Schema.Struct({
  original: Original,
  w480: derivative(480),
  w1200: derivative(1200),
  w2400: derivative(2400),
});

export type Manifest = typeof Manifest.Type;

export type VariantKind = keyof Manifest;

export type DerivativeKind = Exclude<VariantKind, "original">;

export const variantKinds = [
  "original",
  "w480",
  "w1200",
  "w2400",
] as const satisfies readonly VariantKind[];

export const VariantKindSchema = Schema.Literals(variantKinds);

export const isDerivativeKind = (kind: VariantKind): kind is DerivativeKind =>
  kind !== "original";

export const derivativeKinds = variantKinds.filter(isDerivativeKind);

export const photoIdOf = (manifest: Manifest): PhotoId =>
  PhotoId.make(manifest.original.sha256);

// Each view's `title` is its tag: oasdiff pairs the views in the OpenAPI `anyOf` by title, so a
// view that gains an optional field reads as changed, not as removed and added.
const Uploading = Schema.TaggedStruct("Uploading", {
  manifest: Manifest,
  missing: Schema.Array(VariantKindSchema),
  photoId: PhotoId,
}).annotate({ title: "Uploading" });

export const Draft = Schema.TaggedStruct("Draft", {
  finalizedAt: Schema.DateTimeUtcFromString,
  manifest: Manifest,
  photoId: PhotoId,
}).annotate({ title: "Draft" });

export type DraftView = typeof Draft.Type;

const boundedText = (maxLength: number) =>
  Schema.optionalKey(Schema.String.check(Schema.isMaxLength(maxLength)));

/** The largest value an EXIF SHORT, LONG or RATIONAL part holds. */
const EXIF_UINT_MAX = 4_294_967_295;

const ExifCount = Schema.Int.check(
  Schema.isBetween({ maximum: EXIF_UINT_MAX, minimum: 1 })
);

const PositiveFinite = Schema.Finite.check(Schema.isGreaterThan(0));

/** The longest photo title, in UTF-16 units: what a JavaScript string's `length` counts. */
export const PHOTO_TITLE_LIMIT = 120;

/** The longest photo caption, in UTF-16 units. */
export const PHOTO_CAPTION_LIMIT = 1000;

/**
 * What a visitor sees beside a published photo. `title` and `caption` are the owner's words,
 * shown as plain text above and below the larger view; the owner sends no key for an empty one.
 * `capturedAt` is the camera's local date-time as text, with no zone. The shooting details are
 * an allowlist read from EXIF: `exposure` is the camera's own fraction of a second, and `camera`
 * is make and model as one name. Unknown keys are dropped, so nothing outside this list reaches
 * the gallery.
 */
export const PhotoDetails = Schema.Struct({
  alt: boundedText(300),
  camera: boundedText(100),
  caption: boundedText(PHOTO_CAPTION_LIMIT),
  capturedAt: boundedText(40),
  exposure: Schema.optionalKey(
    Schema.Struct({ denominator: ExifCount, numerator: ExifCount })
  ),
  fNumber: Schema.optionalKey(PositiveFinite),
  film: boundedText(64),
  focalLengthMm: Schema.optionalKey(PositiveFinite),
  iso: Schema.optionalKey(ExifCount),
  lens: boundedText(100),
  title: boundedText(PHOTO_TITLE_LIMIT),
});

export type PhotoDetails = typeof PhotoDetails.Type;

export const Published = Schema.TaggedStruct("Published", {
  details: PhotoDetails,
  finalizedAt: Schema.DateTimeUtcFromString,
  manifest: Manifest,
  photoId: PhotoId,
  publishedAt: Schema.DateTimeUtcFromString,
}).annotate({ title: "Published" });

export type PublishedView = typeof Published.Type;

/** Public removal has started and has not finished. Another unpublish finishes it. */
const Unpublishing = Schema.TaggedStruct("Unpublishing", {
  details: PhotoDetails,
  finalizedAt: Schema.DateTimeUtcFromString,
  manifest: Manifest,
  photoId: PhotoId,
}).annotate({ title: "Unpublishing" });

type UnpublishingView = typeof Unpublishing.Type;

export type SettledView = DraftView | PublishedView | UnpublishingView;

export const PhotoView = Schema.Union([
  Uploading,
  Draft,
  Published,
  Unpublishing,
]);

export type PhotoView = typeof PhotoView.Type;

/**
 * A presigned R2 PUT for an original. Send the bytes to `url` with exactly
 * these `headers`, before `expiresAt`. R2 refuses bytes whose SHA-256 differs
 * from the signed checksum, and a request whose signed headers differ.
 */
export const OriginalUpload = Schema.Struct({
  expiresAt: Schema.DateTimeUtcFromString,
  headers: Schema.Record(Schema.String, Schema.String),
  method: Schema.Literal("PUT"),
  url: Schema.String,
});

export type OriginalUpload = typeof OriginalUpload.Type;

export const MAX_PAGE = 200;
export const DEFAULT_PAGE = 100;

export const PageLimit = Schema.Int.check(
  Schema.isBetween({ maximum: MAX_PAGE, minimum: 1 })
);

export const PhotoPage = Schema.Struct({
  next: Schema.NullOr(PhotoId),
  photos: Schema.Array(PhotoView),
});

export type PhotoPage = typeof PhotoPage.Type;

/** The largest tag ID D1 hands out that a URL path still names in ten digits. */
const MAX_TAG_ID = 9_999_999_999;

export const TagId = Schema.Int.check(
  Schema.isBetween({ maximum: MAX_TAG_ID, minimum: 1 })
).pipe(Schema.brand("TagId"));

export type TagId = typeof TagId.Type;

/** The longest tag label, in characters, once trimmed and single-spaced. */
export const TAG_LABEL_LIMIT = 64;

/** A label as the owner typed it, trimmed, with each run of white space one space. */
export const normalizeTagLabel = (label: string): string =>
  label.normalize("NFC").split(/\s+/u).filter(Boolean).join(" ");

/** The key two spellings of one tag share: the normalized label, lowercased. */
export const tagKey = (label: string): string =>
  normalizeTagLabel(label).toLowerCase();

const labelLength = (label: string) => {
  let count = 0;

  for (const _codePoint of normalizeTagLabel(label)) {
    count += 1;
  }

  return count;
};

/** A label the owner sends. The Worker keeps it normalized; one with no words, or too long, is refused. */
export const TagLabel = Schema.String.check(
  Schema.makeFilter((label) => {
    const length = labelLength(label);

    return length >= 1 && length <= TAG_LABEL_LIMIT
      ? undefined
      : `a tag label holds 1 to ${TAG_LABEL_LIMIT} characters once trimmed`;
  })
);

export const Tag = Schema.Struct({ id: TagId, label: Schema.String });

export type Tag = typeof Tag.Type;

export const CreateTag = Schema.Struct({ label: TagLabel });

/** Every tag, ordered by label without case. */
export const TagList = Schema.Struct({ tags: Schema.Array(Tag) });

export type TagList = typeof TagList.Type;

/** A photo's tags, ordered by label without case. */
export const PhotoTags = Schema.Struct({
  photoId: PhotoId,
  tags: Schema.Array(Tag),
});

export type PhotoTags = typeof PhotoTags.Type;

/** The whole set of tags a photo should carry; any others are removed. */
export const SetPhotoTags = Schema.Struct({
  tagIds: Schema.Array(TagId).check(Schema.isMaxLength(MAX_PAGE)),
});

/** The largest album ID D1 hands out that a URL path still names in ten digits. */
const MAX_ALBUM_ID = 9_999_999_999;

export const AlbumId = Schema.Int.check(
  Schema.isBetween({ maximum: MAX_ALBUM_ID, minimum: 1 })
).pipe(Schema.brand("AlbumId"));

export type AlbumId = typeof AlbumId.Type;

/** The longest album title, in characters, once trimmed and single-spaced. */
export const ALBUM_TITLE_LIMIT = 100;

/** The most photos one album holds: one order call names them all. */
export const ALBUM_PHOTO_LIMIT = 2000;

/** The key two spellings of one title share, as with tags: the normalized title, lowercased. */
export const albumKey = tagKey;

/** A title the owner sends. The Worker keeps it normalized; one with no words, or too long, is refused. */
export const AlbumTitle = Schema.String.check(
  Schema.makeFilter((title) => {
    const length = labelLength(title);

    return length >= 1 && length <= ALBUM_TITLE_LIMIT
      ? undefined
      : `an album title holds 1 to ${ALBUM_TITLE_LIMIT} characters once trimmed`;
  })
);

/** An album and how many photos it holds, drafts included. Only the owner sees it. */
export const Album = Schema.Struct({
  id: AlbumId,
  photoCount: Schema.Int,
  title: Schema.String,
});

export type Album = typeof Album.Type;

/** Every album, ordered by title without case. */
export const AlbumList = Schema.Struct({ albums: Schema.Array(Album) });

export type AlbumList = typeof AlbumList.Type;

/** An album and its photos in album order, drafts included. */
export const AlbumPhotos = Schema.Struct({
  id: AlbumId,
  photoIds: Schema.Array(PhotoId),
  title: Schema.String,
});

export type AlbumPhotos = typeof AlbumPhotos.Type;

export const CreateAlbum = Schema.Struct({ title: AlbumTitle });

export const RenameAlbum = Schema.Struct({ title: AlbumTitle });

export const AddAlbumPhoto = Schema.Struct({ photoId: PhotoId });

/** Every photo of the album, once each, in the order it should hold them. */
export const SetAlbumOrder = Schema.Struct({
  photoIds: Schema.Array(PhotoId).check(Schema.isMaxLength(ALBUM_PHOTO_LIMIT)),
});

const Dimensions = Schema.Struct({ height: Schema.Int, width: Schema.Int });

export const Problem = Schema.Union([
  Schema.TaggedStruct("Missing", { kind: VariantKindSchema }),
  Schema.TaggedStruct("Corrupt", { kind: VariantKindSchema }),
  Schema.TaggedStruct("NotWebp", { kind: VariantKindSchema }),
  Schema.TaggedStruct("HasMetadata", { kind: VariantKindSchema }),
  Schema.TaggedStruct("Animated", { kind: VariantKindSchema }),
  Schema.TaggedStruct("DimensionsMismatch", {
    expected: Dimensions,
    found: Dimensions,
    kind: VariantKindSchema,
  }),
]);

export type Problem = typeof Problem.Type;

export class PhotoNotFound extends Schema.TaggedError<
  PhotoNotFound,
  { readonly brand: unique symbol }
>()("PhotoNotFound", { photoId: PhotoId }, { httpApiStatus: 404 }) {}

export class TagNotFound extends Schema.TaggedError<
  TagNotFound,
  { readonly brand: unique symbol }
>()("TagNotFound", { tagIds: Schema.Array(TagId) }, { httpApiStatus: 404 }) {}

export class AlbumNotFound extends Schema.TaggedError<
  AlbumNotFound,
  { readonly brand: unique symbol }
>()("AlbumNotFound", { albumId: AlbumId }, { httpApiStatus: 404 }) {}

/** Another album has this title, matched as tags match. */
export class AlbumTitleTaken extends Schema.TaggedError<
  AlbumTitleTaken,
  { readonly brand: unique symbol }
>()("AlbumTitleTaken", { albumId: AlbumId }, { httpApiStatus: 409 }) {}

export class AlbumPhotoAlreadyMember extends Schema.TaggedError<
  AlbumPhotoAlreadyMember,
  { readonly brand: unique symbol }
>()(
  "AlbumPhotoAlreadyMember",
  { albumId: AlbumId, photoId: PhotoId },
  { httpApiStatus: 409 }
) {}

/** The album holds its most photos already. */
export class AlbumFull extends Schema.TaggedError<
  AlbumFull,
  { readonly brand: unique symbol }
>()(
  "AlbumFull",
  { albumId: AlbumId, limit: Schema.Int },
  { httpApiStatus: 409 }
) {}

/** An order that names a photo the album lacks, leaves one out, or names one twice. */
export class AlbumOrderMismatch extends Schema.TaggedError<
  AlbumOrderMismatch,
  { readonly brand: unique symbol }
>()(
  "AlbumOrderMismatch",
  {
    albumId: AlbumId,
    duplicate: Schema.Array(PhotoId),
    extra: Schema.Array(PhotoId),
    missing: Schema.Array(PhotoId),
  },
  { httpApiStatus: 422 }
) {}

export class PhotoManifestConflict extends Schema.TaggedError<
  PhotoManifestConflict,
  { readonly brand: unique symbol }
>()("PhotoManifestConflict", { photoId: PhotoId }, { httpApiStatus: 409 }) {}

export class PhotoNotDraft extends Schema.TaggedError<
  PhotoNotDraft,
  { readonly brand: unique symbol }
>()("PhotoNotDraft", { photoId: PhotoId }, { httpApiStatus: 409 }) {}

export class PhotoAlreadyDraft extends Schema.TaggedError<
  PhotoAlreadyDraft,
  { readonly brand: unique symbol }
>()("PhotoAlreadyDraft", { photoId: PhotoId }, { httpApiStatus: 409 }) {}

export class LengthMismatch extends Schema.TaggedError<
  LengthMismatch,
  { readonly brand: unique symbol }
>()(
  "LengthMismatch",
  { expected: ByteCount, kind: VariantKindSchema, received: Schema.Int },
  { httpApiStatus: 422 }
) {}

export class HashMismatch extends Schema.TaggedError<
  HashMismatch,
  { readonly brand: unique symbol }
>()("HashMismatch", { kind: VariantKindSchema }, { httpApiStatus: 422 }) {}

export class FinalizeRejected extends Schema.TaggedError<
  FinalizeRejected,
  { readonly brand: unique symbol }
>()(
  "FinalizeRejected",
  { photoId: PhotoId, problems: Schema.NonEmptyArray(Problem) },
  { httpApiStatus: 422 }
) {}

export class StorageUnavailable extends Schema.TaggedError<
  StorageUnavailable,
  { readonly brand: unique symbol }
>()(
  "StorageUnavailable",
  { operation: Schema.String },
  { httpApiStatus: 503 }
) {}
