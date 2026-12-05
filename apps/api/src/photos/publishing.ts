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
import type { GalleryPage } from "./gallery-manifest.ts";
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

type GalleryPageValue = typeof GalleryPage.Type;

/**
 * Publishing moves a draft's three verified derivatives into the public
 * bucket and lists them in the gallery. D1 has no transactions and
 * neither bucket shares one with it, so each call orders its steps so that a
 * visitor never sees a photo whose copies are missing, and so that running
 * the same call again finishes whatever an earlier call left undone. The
 * gallery is derived from D1 by every call, which puts the pages the bucket
 * lacks, then the index, then removes pages the index no longer names; a
 * writer repeats this until D1's gallery version holds still across it, so
 * the last index put always lists the current rows. A writer removes a page
 * only after D1 records its key while the version still matches, and no
 * writer names a recorded key again.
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

      const pageFile = (
        page: GalleryPageValue,
        number: number,
        revision: number
      ) =>
        hashed(
          encodeGalleryPage(revision === 0 ? page : { ...page, revision })
        ).pipe(
          Effect.map((file) => ({
            ...file,
            key: galleryPageKey(number, file.expected.sha256),
            number,
            page,
            revision,
          }))
        );

      // A key recorded for removal is never named again: its page takes the next revision, which changes its bytes and so its key. Writers that read one gallery version read the same records, so they name the same keys.
      const pageFiles = Effect.fnUntraced(function* pageFiles(
        pages: readonly GalleryPageValue[]
      ) {
        let files = yield* Effect.all(
          pages.map((page, index) => pageFile(page, index + 1, 0))
        );
        let removed = yield* ledger.removedPages(files.map((file) => file.key));
        while (removed.size > 0) {
          const stale = removed;
          const bumped = yield* Effect.forEach(
            files.filter((file) => stale.has(file.key)),
            (file) => pageFile(file.page, file.number, file.revision + 1)
          );
          const byNumber = new Map(bumped.map((file) => [file.number, file]));
          files = files.map((file) => byNumber.get(file.number) ?? file);
          removed = yield* ledger.removedPages(bumped.map((file) => file.key));
        }
        return files;
      });

      // Another call can change D1 between this read and these writes, and its own writes can land between them; write again until no change slipped in. Pages go before the index that names them. A writer removes a page only after it records the key in D1 in one statement with its version check, so a newer writer either sees the record and names other keys, or moved the version first and the record fails.
      const writeGallery = Effect.gen(function* writeGallery() {
        let written: number;
        let current: number;
        do {
          written = yield* ledger.galleryVersion;
          const entries = yield* ledger.published;
          const pages = yield* pageFiles(galleryPages(entries, pageSize));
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
          const listed = new Set(pages.map((page) => page.key));
          const unlisted = stored.filter((key) => !listed.has(key));
          if (unlisted.length > 0) {
            const recorded = yield* ledger.recordRemovedPages(
              unlisted,
              written
            );
            const removable = unlisted.filter((key) => recorded.has(key));
            if (removable.length > 0) {
              yield* publicBlobs.remove(removable);
            }
          }
          current = yield* ledger.galleryVersion;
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
