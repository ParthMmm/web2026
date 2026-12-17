import { Array as Arr, Context, Effect, Layer, Option } from "effect";
import type { Digest } from "effect/crypto";
import type { SqlClient } from "effect/sql";

import type { PublicBlobs } from "./blobs.ts";
import {
  normalizeTagLabel,
  PhotoNotFound,
  tagKey,
  TagNotFound,
} from "./domain.ts";
import type {
  PhotoId,
  PhotoTags,
  StorageUnavailable,
  Tag,
  TagId,
  TagList,
} from "./domain.ts";
import { makeGalleryWriter } from "./internal/gallery-writer.ts";
import { makeLedger } from "./internal/ledger.ts";
import { storage } from "./internal/storage.ts";
import { makeTagLedger } from "./internal/tag-ledger.ts";

/**
 * The owner's tags and which photos carry them. A tag is one label, matched without case and
 * with runs of white space as one space; making a tag that exists answers the existing one. A
 * change to a Published photo's tags rewrites the public gallery before the call answers; a
 * draft's tags change nothing public.
 */
export class Tags extends Context.Service<
  Tags,
  {
    readonly create: (label: string) => Effect.Effect<Tag, StorageUnavailable>;
    readonly list: Effect.Effect<TagList, StorageUnavailable>;
    readonly ofPhoto: (
      photoId: PhotoId
    ) => Effect.Effect<PhotoTags, PhotoNotFound | StorageUnavailable>;
    /** Makes the photo carry exactly `tagIds`. Sending the same set again changes nothing. */
    readonly set: (
      photoId: PhotoId,
      tagIds: readonly TagId[]
    ) => Effect.Effect<
      PhotoTags,
      PhotoNotFound | TagNotFound | StorageUnavailable
    >;
    /** Takes one tag off the photo. Removing a tag it doesn't carry changes nothing. */
    readonly remove: (
      photoId: PhotoId,
      tagId: TagId
    ) => Effect.Effect<PhotoTags, PhotoNotFound | StorageUnavailable>;
  }
>()("@web2026/api/Tags") {
  static readonly layer: Layer.Layer<
    Tags,
    never,
    PublicBlobs | SqlClient.SqlClient | Digest.Digest
  > = Layer.effect(
    Tags,
    Effect.gen(function* buildTags() {
      const ledger = yield* makeLedger;
      const tagLedger = yield* makeTagLedger;
      const { write: writeGallery } = yield* makeGalleryWriter;

      const requirePhoto = Effect.fnUntraced(function* requirePhoto(
        photoId: PhotoId
      ) {
        const found = yield* ledger.find(photoId).pipe(storage);

        if (Option.isNone(found)) {
          return yield* new PhotoNotFound({ photoId });
        }

        return found.value;
      });

      const photoTags = (photoId: PhotoId) =>
        tagLedger.ofPhoto(photoId).pipe(
          storage,
          Effect.map((tags): PhotoTags => ({ photoId, tags }))
        );

      // The state is read after the write: a publish that marks the photo before this read is
      // seen here, and one that marks it after reads the new tags in its own gallery write.
      const afterChange = (photoId: PhotoId) =>
        Effect.gen(function* refreshAfterChange() {
          const now = yield* requirePhoto(photoId);

          if (now._tag === "Published") {
            yield* writeGallery;
          }

          return yield* photoTags(photoId);
        });

      const create = (label: string) =>
        tagLedger
          .create(normalizeTagLabel(label), tagKey(label))
          .pipe(storage, Effect.withSpan("Tags.create"));

      const list = tagLedger.all.pipe(
        storage,
        Effect.map((tags): TagList => ({ tags })),
        Effect.withSpan("Tags.list")
      );

      const ofPhoto = (photoId: PhotoId) =>
        requirePhoto(photoId).pipe(
          Effect.andThen(photoTags(photoId)),
          Effect.withSpan("Tags.ofPhoto")
        );

      const set = (photoId: PhotoId, tagIds: readonly TagId[]) =>
        Effect.gen(function* setPhotoTags() {
          yield* requirePhoto(photoId);
          const wanted = Arr.dedupe(tagIds);
          const unknown = yield* tagLedger.unknown(wanted).pipe(storage);

          if (unknown.length > 0) {
            return yield* new TagNotFound({ tagIds: unknown });
          }

          yield* tagLedger.set(photoId, wanted).pipe(storage);

          return yield* afterChange(photoId);
        }).pipe(Effect.withSpan("Tags.set"), Effect.annotateLogs({ photoId }));

      const remove = (photoId: PhotoId, tagId: TagId) =>
        Effect.gen(function* removePhotoTag() {
          yield* requirePhoto(photoId);
          yield* tagLedger.remove(photoId, tagId).pipe(storage);

          return yield* afterChange(photoId);
        }).pipe(
          Effect.withSpan("Tags.remove"),
          Effect.annotateLogs({ photoId })
        );

      return Tags.of({ create, list, ofPhoto, remove, set });
    })
  );
}
