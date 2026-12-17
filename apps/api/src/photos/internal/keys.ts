import { BlobKey } from "../blobs.ts";
import type {
  DerivativeKind,
  PhotoId,
  Sha256,
  VariantKind,
} from "../domain.ts";
import type { GalleryListKey } from "../gallery-manifest.ts";

export const STAGING_PREFIX = "staging/";
const FINAL_PREFIX = "photos/";

export const stagingKey = (
  photoId: PhotoId,
  kind: VariantKind,
  sha256: Sha256
): BlobKey => BlobKey.make(`${STAGING_PREFIX}${photoId}/${kind}-${sha256}`);

export const finalKey = (
  photoId: PhotoId,
  kind: VariantKind,
  sha256: Sha256
): BlobKey => BlobKey.make(`${FINAL_PREFIX}${photoId}/${kind}-${sha256}`);

/** Every final object of one photo, whichever manifest it was promoted for. */
export const finalPrefix = (photoId: PhotoId): string =>
  `${FINAL_PREFIX}${photoId}/`;

// Public keys equal the URL paths under the gallery base, so the bucket could later serve them directly.
export const GALLERY_INDEX_KEY = BlobKey.make("v2/index.json");

/** Every list's pages live under one of these: `all`'s, each tag's, and each album's. */
export const GALLERY_PAGE_PREFIXES = [
  "v2/all/",
  "v2/tags/",
  "v2/albums/",
] as const;

/** Page `number` of `list`, counted from 1, named by the SHA-256 of its bytes. */
export const galleryPageKey = (
  list: GalleryListKey,
  number: number,
  sha256: Sha256
): BlobKey => BlobKey.make(`v2/${list}/page-${number}-${sha256}.json`);

export const publicKey = (
  photoId: PhotoId,
  kind: DerivativeKind,
  sha256: Sha256
): BlobKey => BlobKey.make(`${FINAL_PREFIX}${photoId}/${kind}-${sha256}.webp`);

export const publicPrefix = finalPrefix;
