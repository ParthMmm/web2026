import {
  Clock,
  Context,
  DateTime,
  Effect,
  Layer,
  Option,
  Stream,
} from "effect";
import { Digest } from "effect/crypto";
import type { SqlClient } from "effect/sql";

import { Blobs, BlobUnavailable, PublicBlobs } from "./blobs.ts";
import type { BlobKey, Expected } from "./blobs.ts";
import {
  ByteCount,
  derivativeKinds,
  PhotoNotDraft,
  PhotoNotFound,
  Sha256,
} from "./domain.ts";
import type {
  DraftView,
  Manifest,
  PhotoDetails,
  PhotoId,
  PublishedView,
  StorageUnavailable,
} from "./domain.ts";
import {
  encodeGalleryIndex,
  encodeGalleryPage,
  galleryIndex,
  GalleryPageSize,
  galleryPages,
} from "./gallery-manifest.ts";
import {
  finalKey,
  GALLERY_INDEX_KEY,
  GALLERY_PAGES_PREFIX,
  galleryPageKey,
  publicKey,
  publicPrefix,
} from "./internal/keys.ts";
import { makeLedger } from "./internal/ledger.ts";
import type { Published } from "./internal/ledger.ts";
import { storage } from "./internal/storage.ts";
import { draftView, publishedView } from "./internal/views.ts";

/**
 * Publishing moves a draft's three verified derivatives into the public
 * bucket and lists them in the gallery. D1 has no transactions and
 * neither bucket shares one with it, so each call orders its steps so that a
 * visitor never sees a photo whose copies are missing, and so that running
 * the same call again finishes whatever an earlier call left undone. The
 * gallery is derived from D1 by every call, which puts the pages the bucket
 * lacks, then the index, then, only while D1's gallery version still matches
 * the rows it read, removes pages the index no longer names; a writer repeats
 * this until the version holds still across it, so the last index put always
 * lists the current rows.
 *
 * Overlapping publish and unpublish calls on one photo end in the state of
 * whichever call marks the row last. The other caller still gets its own
 * success view, which may already be out of date.
 */
export class Publishing extends Context.Service<
  Publishing,
  {
    /** Copies, marks Published, keeps the copies only while the row stays Published, then rewrites the gallery. Publishing again replaces the details. */
    readonly publish: (
      photoId: PhotoId,
      details: PhotoDetails
    ) => Effect.Effect<
      PublishedView,
      PhotoNotFound | PhotoNotDraft | StorageUnavailable
    >;
    /** Marks Unpublishing, rewrites the gallery, deletes the public copies, then marks Draft. */
    readonly unpublish: (
      photoId: PhotoId
    ) => Effect.Effect<
      DraftView,
      PhotoNotFound | PhotoNotDraft | StorageUnavailable
    >;
  }
>()("@web2026/api/Publishing") {
  static readonly layer: Layer.Layer<
    Publishing,
    never,
    Blobs | PublicBlobs | SqlClient.SqlClient | Digest.Digest
  > = Layer.effect(
    Publishing,
    Effect.gen(function* buildPublishing() {
      const privateBlobs = yield* Blobs;
      const publicBlobs = yield* PublicBlobs;
      const digest = yield* Digest.Digest;
      const pageSize = yield* GalleryPageSize;
      const ledger = yield* makeLedger;

      const requireFinalized = Effect.fnUntraced(function* requireFinalized(
        photoId: PhotoId
      ) {
        const found = yield* ledger.find(photoId).pipe(storage);
        if (Option.isNone(found)) {
          return yield* new PhotoNotFound({ photoId });
        }
        if (found.value._tag === "Uploading") {
          return yield* new PhotoNotDraft({ photoId });
        }
        return found.value;
      });

      // Each copy is verified against the manifest's hash again on the way in; the original is never copied.
      const copyDerivatives = (photoId: PhotoId, manifest: Manifest) =>
        Effect.forEach(
          derivativeKinds,
          Effect.fnUntraced(function* copyDerivative(kind) {
            const facts = manifest[kind];
            const target = publicKey(photoId, kind, facts.sha256);
            if (yield* publicBlobs.holds(target, facts)) {
              return;
            }
            const source = yield* privateBlobs.read(
              finalKey(photoId, kind, facts.sha256)
            );
            if (source === null) {
              return yield* new BlobUnavailable({
                cause: `the draft's ${kind} is missing from the private bucket`,
                operation: "publish.read",
              });
            }
            yield* publicBlobs
              .put(target, source.body, facts)
              .pipe(
                Effect.catchTag("BlobRejected", (cause) =>
                  Effect.fail(
                    new BlobUnavailable({ cause, operation: "publish.copy" })
                  )
                )
              );
          }),
          { concurrency: 3, discard: true }
        );

      const hashed = (bytes: Uint8Array) =>
        digest.digestHex(Digest.sha256, bytes).pipe(
          Effect.map((hex) => ({
            bytes,
            expected: {
              bytes: ByteCount.make(bytes.length),
              sha256: Sha256.make(hex),
            },
          }))
        );

      const putFile = (file: {
        readonly key: BlobKey;
        readonly bytes: Uint8Array;
        readonly expected: Expected;
      }) => publicBlobs.put(file.key, Stream.make(file.bytes), file.expected);

      // Another call can change D1 between this read and these writes, and its own writes can land between them; write again until no change slipped in. Pages go before the index that names them. Removal runs only when the version still matches after the index put, and another version read follows it, so a removal a newer writer did not expect is always followed by another pass.
      const writeGallery = Effect.gen(function* writeGallery() {
        let written: number;
        let current: number;
        do {
          written = yield* ledger.galleryVersion;
          const entries = yield* ledger.published;
          const pages = yield* Effect.forEach(
            galleryPages(entries, pageSize),
            (page, index) =>
              hashed(encodeGalleryPage(page)).pipe(
                Effect.map((file) => ({
                  ...file,
                  key: galleryPageKey(index + 1, file.expected.sha256),
                }))
              )
          );
          const index = yield* hashed(
            encodeGalleryIndex(
              galleryIndex(
                { pageSize, pages: pages.map((page) => page.key) },
                entries.length,
                yield* DateTime.now
              )
            )
          );
          const stored = yield* publicBlobs.list(GALLERY_PAGES_PREFIX);
          const storedKeys = new Set(stored);
          yield* Effect.forEach(
            pages.filter((page) => !storedKeys.has(page.key)),
            putFile,
            { concurrency: 3, discard: true }
          );
          yield* putFile({ ...index, key: GALLERY_INDEX_KEY });
          current = yield* ledger.galleryVersion;
          // A listed page this index does not name can belong to a newer writer's index, which may already be live; only remove while the rows still match this index.
          if (current === written) {
            const listed = new Set(pages.map((page) => page.key));
            const unlisted = stored.filter((key) => !listed.has(key));
            if (unlisted.length > 0) {
              yield* publicBlobs.remove(unlisted);
              current = yield* ledger.galleryVersion;
            }
          }
        } while (current !== written);
      }).pipe(
        Effect.catchTag("BlobRejected", (cause) =>
          Effect.fail(new BlobUnavailable({ cause, operation: "gallery.put" }))
        )
      );

      const removePublicCopies = (photoId: PhotoId) =>
        publicBlobs
          .list(publicPrefix(photoId))
          .pipe(Effect.flatMap((keys) => publicBlobs.remove(keys)));

      const publishedRow = (photoId: PhotoId) =>
        ledger
          .find(photoId)
          .pipe(
            storage,
            Effect.map(
              Option.filter((row): row is Published => row._tag === "Published")
            )
          );

      // An unpublish can delete the copies before publish marks the row, or finish after the mark and before these copies land; leave the bucket as the row is now.
      const keepCopiesWhilePublished = (
        photoId: PhotoId,
        manifest: Manifest
      ): Effect.Effect<void, StorageUnavailable> =>
        Effect.gen(function* keepPublicCopies() {
          yield* copyDerivatives(photoId, manifest).pipe(storage);
          if (Option.isSome(yield* publishedRow(photoId))) {
            return;
          }
          yield* removePublicCopies(photoId).pipe(storage);
          const current = yield* publishedRow(photoId);
          if (Option.isSome(current)) {
            // A later publish marked the photo again while the copies were being deleted.
            return yield* keepCopiesWhilePublished(
              photoId,
              current.value.manifest
            );
          }
        });

      const publish = (
        photoId: PhotoId,
        details: PhotoDetails
      ): Effect.Effect<
        PublishedView,
        PhotoNotFound | PhotoNotDraft | StorageUnavailable
      > =>
        Effect.gen(function* publishPhoto() {
          const stored = yield* requireFinalized(photoId);
          yield* copyDerivatives(photoId, stored.manifest).pipe(storage);
          const marked = yield* ledger
            .markPublished(
              photoId,
              stored.manifest,
              details,
              yield* Clock.currentTimeMillis
            )
            .pipe(storage);
          if (Option.isNone(marked)) {
            // The photo was reopened with another manifest since it was read; start from the row as it is now.
            return yield* publish(photoId, details);
          }
          yield* keepCopiesWhilePublished(photoId, marked.value.manifest);
          yield* writeGallery.pipe(storage);
          return publishedView(marked.value);
        }).pipe(
          Effect.withSpan("Publishing.publish"),
          Effect.annotateLogs({ photoId })
        );

      const unpublish = (
        photoId: PhotoId
      ): Effect.Effect<
        DraftView,
        PhotoNotFound | PhotoNotDraft | StorageUnavailable
      > =>
        Effect.gen(function* unpublishPhoto() {
          yield* requireFinalized(photoId);
          yield* ledger.markUnpublishing(photoId).pipe(storage);
          yield* writeGallery.pipe(storage);
          // A draft runs this too: a publish that copied but failed to mark can leave unlisted copies.
          yield* removePublicCopies(photoId).pipe(storage);
          const marked = yield* ledger.markPrivate(photoId).pipe(storage);
          if (Option.isSome(marked)) {
            return draftView(marked.value);
          }
          const current = yield* requireFinalized(photoId);
          if (current._tag === "Draft") {
            return draftView(current);
          }
          // A publish marked the photo again while its copies were being deleted.
          return yield* unpublish(photoId);
        }).pipe(
          Effect.withSpan("Publishing.unpublish"),
          Effect.annotateLogs({ photoId })
        );

      return Publishing.of({ publish, unpublish });
    })
  );
}
