import { Clock, Context, Effect, Layer, Option } from "effect";
import type { Digest } from "effect/crypto";
import type { SqlClient } from "effect/sql";

import { Blobs, BlobUnavailable, PublicBlobs } from "./blobs.ts";
import { derivativeKinds, PhotoNotDraft, PhotoNotFound } from "./domain.ts";
import type {
  DerivativeKind,
  DraftView,
  PhotoDetails,
  PhotoId,
  PublishedView,
  StorageUnavailable,
} from "./domain.ts";
import { makeGalleryWriter } from "./internal/gallery-writer.ts";
import { copyKey, finalKey, publicPrefix } from "./internal/keys.ts";
import { makeLedger } from "./internal/ledger.ts";
import type { Published, Stored } from "./internal/ledger.ts";
import { storage } from "./internal/storage.ts";
import { draftView, publishedView } from "./internal/views.ts";

/**
 * Publishing moves a draft's three verified derivatives into the public
 * bucket and lists them in the gallery. D1 has no explicit
 * transactions and neither bucket shares one with it, so each call orders its steps so that a
 * visitor never sees a photo whose copies are missing, and so that running
 * the same call again finishes whatever an earlier call left undone. Every
 * call derives the gallery from D1 again (`makeGalleryWriter`).
 *
 * A publish marks the row only while no later publish, unpublish or reopen of
 * the photo has started. One that was overtaken changes nothing: it removes its
 * own copies and answers from the row, and never asks for a retry, which would
 * send its old details again.
 *
 * Each publish of a draft copies to names of its own (`copyKey`), and the
 * gallery names them only once that publish marks the row. So an overtaken
 * publish never writes to an address a visitor was given, and a removal that
 * lands late never touches a later publish's copies.
 */
export class Publishing extends Context.Service<
  Publishing,
  {
    /** Copies, marks Published, rewrites the gallery, then removes every copy the row no longer needs. Publishing again replaces the details and keeps the copies. An overtaken publish answers the published row, or PhotoNotDraft when the photo is no longer published. */
    readonly publish: (
      photoId: PhotoId,
      details: PhotoDetails
    ) => Effect.Effect<
      PublishedView,
      PhotoNotFound | PhotoNotDraft | StorageUnavailable
    >;
    /** Marks Unpublishing, rewrites the gallery, deletes the public copies, then marks Draft. An Uploading photo only has left-over copies deleted. */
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
      const ledger = yield* makeLedger;
      const { write: writeGallery } = yield* makeGalleryWriter;

      const requirePhoto = (photoId: PhotoId) =>
        ledger.find(photoId).pipe(
          storage,
          Effect.flatMap(
            Option.match({
              onNone: () => Effect.fail(new PhotoNotFound({ photoId })),
              onSome: Effect.succeed,
            })
          )
        );

      const requireFinalized = Effect.fnUntraced(function* requireFinalized(
        photoId: PhotoId
      ) {
        const found = yield* requirePhoto(photoId);

        return found._tag === "Uploading"
          ? yield* new PhotoNotDraft({ photoId })
          : found;
      });

      // Each copy is verified against the manifest's hash again on the way in; the original is never copied.
      const copyDerivative = Effect.fnUntraced(function* copyDerivative(
        row: Stored,
        kind: DerivativeKind
      ) {
        const facts = row.manifest[kind];

        const source = yield* privateBlobs.read(finalKey(row, kind));

        if (source === null) {
          return yield* new BlobUnavailable({
            cause: `the draft's ${kind} is missing from the private bucket`,
            operation: "publish.read",
          });
        }

        return yield* publicBlobs
          .put(copyKey(row, kind), source.body, facts)
          .pipe(
            Effect.catchTag("BlobRejected", (cause) =>
              Effect.fail(
                new BlobUnavailable({ cause, operation: "publish.copy" })
              )
            )
          );
      });

      // Waits for every copy even when one fails, so none lands after an overtaken publish has cleaned up.
      const copyDerivatives = (row: Stored) =>
        Effect.forEach(
          derivativeKinds,
          (kind) => Effect.exit(copyDerivative(row, kind)),
          { concurrency: 3 }
        ).pipe(
          Effect.flatMap((exits) =>
            Effect.all(exits, { concurrency: 1, discard: true })
          )
        );

      const holdsCopies = (row: Stored) =>
        Effect.forEach(
          derivativeKinds,
          (kind) => publicBlobs.holds(copyKey(row, kind), row.manifest[kind]),
          { concurrency: 3 }
        ).pipe(Effect.map((held) => held.every(Boolean)));

      /** The generation whose copies this claim publishes: the published ones while they are whole, else new ones of its own. */
      const readyCopies = Effect.fnUntraced(function* readyCopies(
        claim: Stored
      ) {
        if (claim._tag === "Published" && (yield* holdsCopies(claim))) {
          return claim.generation;
        }

        yield* copyDerivatives({ ...claim, generation: claim.revision });

        return claim.revision;
      }, storage);

      /**
       * Rewrites the gallery, then removes the photo's public copies except
       * those the row publishes and those the latest claim may be making. The
       * keys are listed before the row is read, so each belongs to a claim the
       * row knows: an earlier one can no longer mark it. The same revision
       * and generation before the gallery write mean it does not list what goes.
       */
      const settle = (
        photoId: PhotoId
      ): Effect.Effect<void, PhotoNotFound | StorageUnavailable> =>
        Effect.gen(function* settlePhoto() {
          const before = yield* requirePhoto(photoId);
          yield* writeGallery;

          const keys = yield* publicBlobs
            .list(publicPrefix(photoId))
            .pipe(storage);

          const row = yield* requirePhoto(photoId);

          if (
            row.revision !== before.revision ||
            row.generation !== before.generation
          ) {
            return yield* settle(photoId);
          }

          const generations =
            row._tag === "Published"
              ? [row.revision, row.generation]
              : [row.revision];

          const kept = new Set(
            generations.flatMap((generation) =>
              derivativeKinds.map((kind) =>
                copyKey({ ...row, generation }, kind)
              )
            )
          );

          return yield* publicBlobs
            .remove(keys.filter((key) => !kept.has(key)))
            .pipe(storage);
        });

      /** Deletes the copies of a publish that did not and will not mark the row. Only that publish uses their names, so this needs neither the gallery nor the row. */
      const retire = (claim: Stored) =>
        publicBlobs
          .remove(
            derivativeKinds.map((kind) =>
              copyKey({ ...claim, generation: claim.revision }, kind)
            )
          )
          .pipe(
            Effect.retry({ times: 2 }),
            Effect.catchTag("BlobUnavailable", ({ cause, operation }) =>
              Effect.logWarning(
                "unmarked copies not deleted; the next publish or unpublish retries it",
                { cause, operation }
              )
            )
          );

      /** Refuses a photo that is not finalized. One that was ever past upload is settled first, because an overtaken publish can leave copies or an old gallery index behind. */
      const refuse = Effect.fnUntraced(function* refuse(photoId: PhotoId) {
        const row = yield* requirePhoto(photoId);

        if (row.revision > 0) {
          yield* settle(photoId);
        }

        return yield* new PhotoNotDraft({ photoId });
      });

      /** Cleans up after a publish that a later call overtook, and answers from the row. */
      const yieldToRow = Effect.fnUntraced(function* yieldToRow(
        photoId: PhotoId
      ) {
        yield* settle(photoId).pipe(
          Effect.retry({ times: 2 }),
          Effect.catchTag("StorageUnavailable", ({ cause, operation }) =>
            Effect.logWarning(
              "overtaken publish cleanup skipped; the next publish or unpublish retries it",
              { cause, operation }
            )
          )
        );

        const row = yield* requirePhoto(photoId);

        return row._tag === "Published"
          ? publishedView(row)
          : yield* new PhotoNotDraft({ photoId });
      });

      const publish = (
        photoId: PhotoId,
        details: PhotoDetails
      ): Effect.Effect<
        PublishedView,
        PhotoNotFound | PhotoNotDraft | StorageUnavailable
      > =>
        Effect.gen(function* publishPhoto() {
          // The claim is the first read: a call that started later can only have a higher revision.
          const claimed = yield* ledger.claimPublish(photoId).pipe(storage);

          if (Option.isNone(claimed)) {
            return yield* refuse(photoId);
          }

          const claim = claimed.value;

          const finished = yield* Effect.gen(function* finishPublish() {
            const generation = yield* readyCopies(claim).pipe(
              Effect.tapError(() => retire(claim))
            );

            const marked = yield* ledger
              .markPublished(
                claim,
                generation,
                details,
                yield* Clock.currentTimeMillis
              )
              .pipe(storage);

            yield* Option.isSome(marked) ? settle(photoId) : retire(claim);

            return marked;
          }).pipe(
            // Only the current publish may report a failure: the client answers one by sending its details again.
            Effect.catchTag("StorageUnavailable", (failure) =>
              requirePhoto(photoId).pipe(
                Effect.flatMap((row) =>
                  row.revision === claim.revision
                    ? Effect.fail(failure)
                    : Effect.succeed(Option.none<Published>())
                )
              )
            )
          );

          return Option.isSome(finished)
            ? publishedView(finished.value)
            : yield* yieldToRow(photoId);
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
          const found = yield* requirePhoto(photoId);

          if (found._tag === "Uploading") {
            return yield* refuse(photoId);
          }

          yield* ledger.markUnpublishing(photoId).pipe(storage);
          // A draft runs this too: a publish that copied but failed to mark can leave unlisted copies.
          yield* settle(photoId);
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
