import { Context, DateTime, Effect, Layer, Stream } from "effect";

import { PublicBlobs } from "./blobs.ts";
import type { BlobBody } from "./blobs.ts";
import type {
  DerivativeKind,
  PhotoId,
  Sha256,
  StorageUnavailable,
} from "./domain.ts";
import {
  encodeGalleryIndex,
  GALLERY_PAGE_SIZE,
  galleryIndex,
} from "./gallery-manifest.ts";
import type { GalleryListKey } from "./gallery-manifest.ts";
import {
  GALLERY_INDEX_KEY,
  galleryPageKey,
  publicKey,
} from "./internal/keys.ts";
import { storage } from "./internal/storage.ts";

/** What anyone may read. Its layer needs only the public bucket, so it can never reach a draft or an original. */
export class PublicGallery extends Context.Service<
  PublicGallery,
  {
    /** The gallery index; an index with no pages before the first publish. */
    readonly index: Effect.Effect<BlobBody, StorageUnavailable>;
    /** Page `number` of `list`, counted from 1, or null when the bucket holds no page of that list, number and hash. */
    readonly page: (
      list: GalleryListKey,
      number: number,
      sha256: Sha256
    ) => Effect.Effect<BlobBody | null, StorageUnavailable>;
    /** One public copy, by the 64 hex digits its path names. */
    readonly derivative: (
      photoId: PhotoId,
      kind: DerivativeKind,
      name: Sha256
    ) => Effect.Effect<BlobBody | null, StorageUnavailable>;
  }
>()("@web2026/api/PublicGallery") {
  static readonly layer: Layer.Layer<PublicGallery, never, PublicBlobs> =
    Layer.effect(
      PublicGallery,
      Effect.gen(function* buildPublicGallery() {
        const blobs = yield* PublicBlobs;

        const emptyGallery = DateTime.now.pipe(
          Effect.map((now) => {
            const bytes = encodeGalleryIndex(
              galleryIndex(
                { pageSize: GALLERY_PAGE_SIZE, pages: [], photoCount: 0 },
                [],
                [],
                now
              )
            );

            return { body: Stream.make(bytes), size: bytes.length };
          })
        );

        const index = blobs.read(GALLERY_INDEX_KEY).pipe(
          Effect.flatMap((found) =>
            found === null ? emptyGallery : Effect.succeed(found)
          ),
          storage
        );

        const page = (list: GalleryListKey, number: number, sha256: Sha256) =>
          blobs.read(galleryPageKey(list, number, sha256)).pipe(storage);

        const derivative = (
          photoId: PhotoId,
          kind: DerivativeKind,
          name: Sha256
        ) => blobs.read(publicKey(photoId, kind, name)).pipe(storage);

        return PublicGallery.of({ derivative, index, page });
      })
    );
}
