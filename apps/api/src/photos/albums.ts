import { Context, Effect, Layer, Option } from "effect";
import type { Digest } from "effect/crypto";
import type { SqlClient } from "effect/sql";

import type { PublicBlobs } from "./blobs.ts";
import {
  ALBUM_PHOTO_LIMIT,
  albumKey,
  AlbumFull,
  AlbumNotFound,
  AlbumOrderMismatch,
  AlbumPhotoAlreadyMember,
  AlbumTitleTaken,
  normalizeTagLabel,
  PhotoNotFound,
} from "./domain.ts";
import type {
  Album,
  AlbumId,
  AlbumList,
  AlbumPhotos,
  PhotoId,
  StorageUnavailable,
} from "./domain.ts";
import { makeAlbumLedger } from "./internal/album-ledger.ts";
import { makeGalleryWriter } from "./internal/gallery-writer.ts";
import { makeLedger } from "./internal/ledger.ts";
import { storage } from "./internal/storage.ts";

/** What an order names wrongly, against the album's members. Empty lists when it matches. */
const orderProblems = (
  members: readonly PhotoId[],
  photoIds: readonly PhotoId[]
) => {
  const memberSet = new Set(members);
  const seen = new Set<PhotoId>();
  const duplicate = new Set<PhotoId>();

  for (const photoId of photoIds) {
    if (seen.has(photoId)) {
      duplicate.add(photoId);
    }

    seen.add(photoId);
  }

  return {
    duplicate: [...duplicate],
    extra: [...seen].filter((photoId) => !memberSet.has(photoId)),
    missing: members.filter((photoId) => !seen.has(photoId)),
  };
};

/**
 * The owner's albums: each an ordered list of photos. A title is matched as a tag label is, so
 * making an album whose title exists answers the existing one. Any photo the API holds can be a
 * member; only Published members reach the public gallery, in album order. A change that moves
 * a Published member, or renames an album that has one, rewrites the public gallery before the
 * call answers. Sending such a change again rewrites the gallery again, so a retry after a failed
 * gallery write publishes the change.
 */
export class Albums extends Context.Service<
  Albums,
  {
    readonly create: (
      title: string
    ) => Effect.Effect<Album, StorageUnavailable>;
    readonly list: Effect.Effect<AlbumList, StorageUnavailable>;
    readonly get: (
      albumId: AlbumId
    ) => Effect.Effect<AlbumPhotos, AlbumNotFound | StorageUnavailable>;
    readonly rename: (
      albumId: AlbumId,
      title: string
    ) => Effect.Effect<
      Album,
      AlbumNotFound | AlbumTitleTaken | StorageUnavailable
    >;
    /** Removes the album; its photos stay. Removing one that is gone changes nothing. */
    readonly remove: (
      albumId: AlbumId
    ) => Effect.Effect<void, StorageUnavailable>;
    /** Puts the photo last in the album. */
    readonly add: (
      albumId: AlbumId,
      photoId: PhotoId
    ) => Effect.Effect<
      AlbumPhotos,
      | AlbumNotFound
      | PhotoNotFound
      | AlbumPhotoAlreadyMember
      | AlbumFull
      | StorageUnavailable
    >;
    /** Takes the photo out; the photos after it move up. Removing a photo it lacks changes nothing. */
    readonly drop: (
      albumId: AlbumId,
      photoId: PhotoId
    ) => Effect.Effect<AlbumPhotos, AlbumNotFound | StorageUnavailable>;
    /** Puts the members in the order of `photoIds`, which names each member once and nothing else. */
    readonly order: (
      albumId: AlbumId,
      photoIds: readonly PhotoId[]
    ) => Effect.Effect<
      AlbumPhotos,
      AlbumNotFound | AlbumOrderMismatch | StorageUnavailable
    >;
  }
>()("@web2026/api/Albums") {
  static readonly layer: Layer.Layer<
    Albums,
    never,
    PublicBlobs | SqlClient.SqlClient | Digest.Digest
  > = Layer.effect(
    Albums,
    Effect.gen(function* buildAlbums() {
      const ledger = yield* makeLedger;
      const albumLedger = yield* makeAlbumLedger;
      const { write: writeGallery } = yield* makeGalleryWriter;

      const requireAlbum = Effect.fnUntraced(function* requireAlbum(
        albumId: AlbumId
      ) {
        const found = yield* albumLedger.find(albumId).pipe(storage);

        if (Option.isNone(found)) {
          return yield* new AlbumNotFound({ albumId });
        }

        return found.value;
      });

      const albumPhotos = Effect.fnUntraced(function* albumPhotos(
        albumId: AlbumId
      ) {
        const album = yield* requireAlbum(albumId);
        const photoIds = yield* albumLedger.members(albumId).pipe(storage);

        return { id: album.id, photoIds, title: album.title };
      });

      // D1's triggers raise the gallery version when a change touches a Published member or the
      // title of an album that has one, so a change that moved it rewrites the gallery. A
      // publish that lands between the reads only makes this write again what it would write.
      // A change sent again after its gallery write failed moves no version, so `touchesPublic`,
      // read after the change, also asks for a write when the change concerns a Published photo.
      const rewritingIfPublic = <A, E>(
        change: Effect.Effect<A, E | StorageUnavailable>,
        touchesPublic: Effect.Effect<boolean, StorageUnavailable>
      ) =>
        Effect.gen(function* rewriteIfPublic() {
          const before = yield* ledger.galleryVersion.pipe(storage);
          const result = yield* change;
          const after = yield* ledger.galleryVersion.pipe(storage);

          if (after !== before || (yield* touchesPublic)) {
            yield* writeGallery;
          }

          return result;
        });

      const photoIsPublished = (photoId: PhotoId) =>
        ledger
          .find(photoId)
          .pipe(
            storage,
            Effect.map(Option.exists((found) => found._tag === "Published"))
          );

      const albumHasPublished = (albumId: AlbumId) =>
        albumLedger.hasPublished(albumId).pipe(storage);

      const create = (title: string) =>
        albumLedger
          .create(normalizeTagLabel(title), albumKey(title))
          .pipe(storage, Effect.withSpan("Albums.create"));

      const list = albumLedger.all.pipe(
        storage,
        Effect.map((albums): AlbumList => ({ albums })),
        Effect.withSpan("Albums.list")
      );

      const get = (albumId: AlbumId) =>
        albumPhotos(albumId).pipe(Effect.withSpan("Albums.get"));

      const rename = (albumId: AlbumId, title: string) =>
        Effect.gen(function* renameAlbum() {
          const key = albumKey(title);

          // The UPDATE decides; the reads only say why it refused. When neither finds a reason,
          // the album that held the title let it go in between, so the rename runs again.
          const change = Effect.gen(function* renameOrRefuse() {
            while (
              !(yield* albumLedger
                .rename(albumId, normalizeTagLabel(title), key)
                .pipe(storage))
            ) {
              yield* requireAlbum(albumId);

              const holder = yield* albumLedger
                .holder(key, albumId)
                .pipe(storage);

              if (Option.isSome(holder)) {
                return yield* new AlbumTitleTaken({ albumId: holder.value });
              }
            }

            return yield* Effect.void;
          });

          yield* rewritingIfPublic(change, albumHasPublished(albumId));

          return yield* requireAlbum(albumId);
        }).pipe(
          Effect.withSpan("Albums.rename"),
          Effect.annotateLogs({ albumId })
        );

      // Nothing is left to read after a removal, so remove reads first. An album that is gone
      // or empty may be one an earlier call removed before its gallery write failed; only an
      // album whose members are all drafts is known to change nothing public.
      const remove = (albumId: AlbumId) =>
        Effect.gen(function* removeAlbum() {
          const found = yield* albumLedger.find(albumId).pipe(storage);

          const touchesPublic =
            Option.isNone(found) ||
            found.value.photoCount === 0 ||
            (yield* albumHasPublished(albumId));

          yield* rewritingIfPublic(
            albumLedger.remove(albumId).pipe(storage),
            Effect.succeed(touchesPublic)
          );
        }).pipe(
          Effect.withSpan("Albums.remove"),
          Effect.annotateLogs({ albumId })
        );

      const add = (albumId: AlbumId, photoId: PhotoId) =>
        Effect.gen(function* addAlbumPhoto() {
          yield* requireAlbum(albumId);
          const photo = yield* ledger.find(photoId).pipe(storage);

          if (Option.isNone(photo)) {
            return yield* new PhotoNotFound({ photoId });
          }

          // The INSERT decides; the read only says why it refused. A member answers false, not an
          // error: the add that made the album full may be sent again after its gallery write
          // failed, and must reach the rewrite below. When the read finds no reason, a photo left
          // the album in between, so the add runs again.
          const change = Effect.gen(function* addOrRefuse() {
            while (!(yield* albumLedger.add(albumId, photoId).pipe(storage))) {
              const members = yield* albumLedger.members(albumId).pipe(storage);

              if (members.includes(photoId)) {
                return false;
              }

              if (members.length >= ALBUM_PHOTO_LIMIT) {
                return yield* new AlbumFull({
                  albumId,
                  limit: ALBUM_PHOTO_LIMIT,
                });
              }
            }

            return true;
          });

          const added = yield* rewritingIfPublic(
            change,
            photoIsPublished(photoId)
          );

          if (!added) {
            return yield* new AlbumPhotoAlreadyMember({ albumId, photoId });
          }

          return yield* albumPhotos(albumId);
        }).pipe(
          Effect.withSpan("Albums.add"),
          Effect.annotateLogs({ albumId, photoId })
        );

      const drop = (albumId: AlbumId, photoId: PhotoId) =>
        Effect.gen(function* dropAlbumPhoto() {
          yield* requireAlbum(albumId);
          yield* rewritingIfPublic(
            albumLedger.drop(albumId, photoId).pipe(storage),
            photoIsPublished(photoId)
          );

          return yield* albumPhotos(albumId);
        }).pipe(
          Effect.withSpan("Albums.drop"),
          Effect.annotateLogs({ albumId, photoId })
        );

      const order = (albumId: AlbumId, photoIds: readonly PhotoId[]) =>
        Effect.gen(function* orderAlbum() {
          const requireMatch = Effect.gen(function* requireMatch() {
            yield* requireAlbum(albumId);
            const members = yield* albumLedger.members(albumId).pipe(storage);
            const problems = orderProblems(members, photoIds);

            if (
              problems.duplicate.length > 0 ||
              problems.extra.length > 0 ||
              problems.missing.length > 0
            ) {
              return yield* new AlbumOrderMismatch({ albumId, ...problems });
            }

            return yield* Effect.void;
          });

          // The UPDATE decides; the read after it only says why it refused. When that read finds
          // no reason, the members changed back in between, so the order runs again.
          const change = Effect.gen(function* orderOrRefuse() {
            while (
              !(yield* albumLedger.order(albumId, photoIds).pipe(storage))
            ) {
              yield* requireMatch;
            }
          });

          yield* requireMatch;
          yield* rewritingIfPublic(change, albumHasPublished(albumId));

          return yield* albumPhotos(albumId);
        }).pipe(
          Effect.withSpan("Albums.order"),
          Effect.annotateLogs({ albumId })
        );

      return Albums.of({ add, create, drop, get, list, order, remove, rename });
    })
  );
}
