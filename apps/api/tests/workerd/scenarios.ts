import { deepStrictEqual, ok, strictEqual } from "node:assert";

import { Effect, Schema, Stream } from "effect";
import { Digest } from "effect/crypto";

import { Albums } from "../../src/photos/albums.ts";
import { Blobs, PublicBlobs } from "../../src/photos/blobs.ts";
import type { BlobUnavailable } from "../../src/photos/blobs.ts";
import { Sha256, variantKinds } from "../../src/photos/domain.ts";
import type {
  Manifest,
  PhotoId,
  VariantKind,
} from "../../src/photos/domain.ts";
import {
  albumListKey,
  GalleryIndex,
  GalleryPage,
  tagListKey,
} from "../../src/photos/gallery-manifest.ts";
import { Photos } from "../../src/photos/photos.ts";
import { PublicGallery } from "../../src/photos/public-gallery.ts";
import { Publishing } from "../../src/photos/publishing.ts";
import { Tags } from "../../src/photos/tags.ts";
import type { Bodies } from "../support/fixture.ts";
import { declare, EDGES, validBodies, webp } from "../support/fixture.ts";

export interface PhotosScenario {
  readonly name: string;
  readonly run: Effect.Effect<
    void,
    { readonly _tag: string },
    Photos | Publishing | Tags | Albums | PublicGallery | Blobs | PublicBlobs
  >;
}

const declared = (seed: number) =>
  declare(validBodies(seed)).pipe(Effect.provide(Digest.layerWebCrypto));

const upload = (
  photoId: PhotoId,
  bodies: Bodies,
  kinds: readonly VariantKind[] = variantKinds
) =>
  Effect.forEach(
    kinds,
    (kind) =>
      Photos.use((photos) =>
        photos.store({
          body: Stream.make(bodies[kind]),
          contentLength: bodies[kind].length,
          kind,
          photoId,
        })
      ),
    { discard: true }
  );

const asDraft = (seed: number) =>
  Effect.gen(function* makeDraft() {
    const declaredPhoto = yield* declared(seed);
    yield* Photos.use((photos) => photos.begin(declaredPhoto.manifest));
    yield* upload(declaredPhoto.photoId, declaredPhoto.bodies);
    yield* Photos.use((photos) => photos.finalize(declaredPhoto.photoId));

    return declaredPhoto;
  });

const PAGE_PATH =
  /^v2\/all\/page-(?<number>\d+)-(?<sha256>[0-9a-f]{64})\.json$/u;

const textOf = (body: Stream.Stream<Uint8Array, BlobUnavailable>) =>
  Stream.runCollect(body).pipe(
    Effect.map((chunks) =>
      new TextDecoder().decode(
        Uint8Array.from(chunks.flatMap((chunk) => [...chunk]))
      )
    )
  );

/** The IDs on every page the gallery index names, in order; a named page that is missing fails. */
const listed = Effect.gen(function* readGallery() {
  const gallery = yield* PublicGallery;

  const index = yield* Schema.decodeUnknownEffect(
    Schema.fromJsonString(GalleryIndex)
  )(yield* textOf((yield* gallery.index).body));

  const ids: string[] = [];

  for (const path of index.lists.all.pages) {
    const { number, sha256 } = PAGE_PATH.exec(path)?.groups ?? {};

    const page = yield* gallery.page(
      "all",
      Number(number),
      Sha256.make(sha256 ?? "")
    );

    ok(page !== null, `the index names ${path}, which is missing`);

    const { photos } = yield* Schema.decodeUnknownEffect(
      Schema.fromJsonString(GalleryPage)
    )(yield* textOf(page.body));

    ids.push(...photos.map((photo) => photo.id));
  }

  return ids;
});

export const photosScenarios: readonly PhotosScenario[] = [
  {
    name: "a fully uploaded photo becomes a draft once, and finalize again returns the same draft",
    run: Effect.gen(function* run() {
      const photos = yield* Photos;
      const { bodies, manifest, photoId } = yield* declared(1);
      const begun = yield* photos.begin(manifest);
      deepStrictEqual(
        begun._tag === "Uploading" && begun.missing,
        variantKinds
      );
      yield* upload(photoId, bodies);
      const first = yield* photos.finalize(photoId);
      strictEqual(first._tag, "Draft");
      deepStrictEqual(yield* photos.finalize(photoId), first);
      deepStrictEqual(yield* photos.begin(manifest), first);
    }),
  },
  {
    name: "begin replaces the manifest while uploading, and reopens a draft whose finalize then lists and removes the superseded objects",
    run: Effect.gen(function* run() {
      const photos = yield* Photos;
      const { bodies, manifest, photoId } = yield* declared(2);
      yield* photos.begin(manifest);

      const rerendered = yield* declare({
        ...bodies,
        w480: webp("VP8L", ...EDGES.w480),
      }).pipe(Effect.provide(Digest.layerWebCrypto));

      const replaced = yield* photos.begin(rerendered.manifest);
      deepStrictEqual(
        replaced._tag === "Uploading" && replaced.missing,
        variantKinds
      );
      yield* upload(photoId, rerendered.bodies);
      yield* photos.finalize(photoId);

      const reopened = yield* photos.begin(manifest);
      deepStrictEqual(reopened._tag === "Uploading" && reopened.missing, [
        "w480",
      ]);
      yield* upload(photoId, bodies, ["w480"]);
      const draft = yield* photos.finalize(photoId);
      deepStrictEqual(draft.manifest, manifest);
      const blobs = yield* Blobs;
      deepStrictEqual(
        yield* blobs.list(`photos/${photoId}/`),
        variantKinds
          .map((kind) => `photos/${photoId}/${kind}-${manifest[kind].sha256}`)
          .toSorted()
      );

      // Bytes that were removed come back under a new key, which publish reads.
      yield* photos.begin(rerendered.manifest);
      yield* upload(photoId, rerendered.bodies, ["w480"]);
      yield* photos.finalize(photoId);
      deepStrictEqual(yield* blobs.list(`photos/${photoId}/w480-`), [
        `photos/${photoId}/w480-${rerendered.manifest.w480.sha256}-r1`,
      ]);
      const publishing = yield* Publishing;
      yield* publishing.publish(photoId, {});
      yield* publishing.unpublish(photoId);
    }),
  },
  {
    name: "a wrong-hash upload is HashMismatch and the variant stays missing",
    run: Effect.gen(function* run() {
      const photos = yield* Photos;
      const { bodies, manifest, photoId } = yield* declared(3);
      yield* photos.begin(manifest);
      const tampered = Uint8Array.from(bodies.w480);
      tampered[40] = 0xff - (tampered[40] ?? 0);

      const failure = yield* photos
        .store({
          body: Stream.make(tampered),
          contentLength: tampered.length,
          kind: "w480",
          photoId,
        })
        .pipe(Effect.flip, Effect.orDie);

      strictEqual(failure._tag, "HashMismatch");
      const view = yield* photos.get(photoId);
      ok(view._tag === "Uploading" && view.missing.includes("w480"));
    }),
  },
  {
    name: "a body that ends early is LengthMismatch with the bytes R2 was given",
    run: Effect.gen(function* run() {
      const photos = yield* Photos;
      const { bodies, manifest, photoId } = yield* declared(4);
      yield* photos.begin(manifest);

      const failure = yield* photos
        .store({
          body: Stream.make(bodies.original.subarray(0, 100)),
          contentLength: bodies.original.length,
          kind: "original",
          photoId,
        })
        .pipe(Effect.flip, Effect.orDie);

      deepStrictEqual(
        failure._tag === "LengthMismatch" && {
          kind: failure.kind,
          received: failure.received,
        },
        { kind: "original", received: 100 }
      );
    }),
  },
  {
    name: "a manifest the ledger round-trips through D1 JSON compares equal",
    run: Effect.gen(function* run() {
      const photos = yield* Photos;
      const { manifest } = yield* declared(5);
      const view = yield* photos.begin(manifest);
      const stored: Manifest = view.manifest;
      deepStrictEqual(stored, manifest);
      deepStrictEqual(yield* photos.begin(manifest), view);
    }),
  },
  {
    name: "publish copies the derivatives to the public bucket and lists the photo, and a repeat changes only the details",
    run: Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const publicBlobs = yield* PublicBlobs;
      const { manifest, photoId } = yield* asDraft(6);
      const first = yield* publishing.publish(photoId, { alt: "One" });
      const again = yield* publishing.publish(photoId, { film: "HP5" });
      deepStrictEqual(again, { ...first, details: { film: "HP5" } });
      ok((yield* listed).includes(photoId));
      deepStrictEqual(yield* publicBlobs.list(`photos/${photoId}/`), [
        `photos/${photoId}/w1200-${manifest.w1200.sha256}.webp`,
        `photos/${photoId}/w2400-${manifest.w2400.sha256}.webp`,
        `photos/${photoId}/w480-${manifest.w480.sha256}.webp`,
      ]);
      deepStrictEqual(
        yield* Photos.use((photos) => photos.get(photoId)),
        again
      );
    }),
  },
  {
    name: "unpublish delists the photo, deletes its public copies, keeps its private objects, and repeats as the same draft",
    run: Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const publicBlobs = yield* PublicBlobs;
      const privateBlobs = yield* Blobs;
      const { photoId } = yield* asDraft(7);
      yield* publishing.publish(photoId, {});
      const draft = yield* publishing.unpublish(photoId);
      strictEqual(draft._tag, "Draft");
      deepStrictEqual(yield* publishing.unpublish(photoId), draft);
      ok(!(yield* listed).includes(photoId));
      deepStrictEqual(yield* publicBlobs.list(`photos/${photoId}/`), []);
      strictEqual(
        (yield* privateBlobs.list(`photos/${photoId}/`)).length,
        variantKinds.length
      );
    }),
  },
  {
    name: "publish of an uploading photo is PhotoNotDraft and list pages through D1 in photo ID order",
    run: Effect.gen(function* run() {
      const photos = yield* Photos;
      const uploading = yield* declared(8);
      yield* photos.begin(uploading.manifest);

      const refused = yield* Effect.flip(
        Publishing.use((publishing) =>
          publishing.publish(uploading.photoId, {})
        )
      );

      strictEqual(refused._tag, "PhotoNotDraft");

      const seen: PhotoId[] = [];
      let after: PhotoId | undefined;

      do {
        const page = yield* photos.list({ after, limit: 2 });
        ok(page.photos.length <= 2);
        seen.push(...page.photos.map((view) => view.photoId));
        after = page.next ?? undefined;
      } while (after !== undefined);

      deepStrictEqual(seen, seen.toSorted());
      ok(seen.includes(uploading.photoId));
    }),
  },
  {
    name: "D1 keeps one tag per label, sets and removes a photo's tags, and lists only a published photo under its tag",
    run: Effect.gen(function* run() {
      const tags = yield* Tags;
      const shown = yield* asDraft(9);
      const hidden = yield* asDraft(10);
      const sea = yield* tags.create(" Sea  Fog ");
      deepStrictEqual(yield* tags.create("sea fog"), sea);
      const film = yield* tags.create("Film");
      deepStrictEqual(yield* tags.list, { tags: [film, sea] });

      yield* Publishing.use((publishing) =>
        publishing.publish(shown.photoId, {})
      );
      yield* tags.set(shown.photoId, [sea.id, film.id]);
      yield* tags.set(hidden.photoId, [sea.id]);
      deepStrictEqual(yield* tags.remove(shown.photoId, film.id), {
        photoId: shown.photoId,
        tags: [sea],
      });

      const gallery = yield* PublicGallery;

      const index = yield* Schema.decodeUnknownEffect(
        Schema.fromJsonString(GalleryIndex)
      )(yield* textOf((yield* gallery.index).body));

      const list = index.lists[tagListKey(sea.id)];
      strictEqual(list?.photoCount, 1);
      strictEqual(index.lists[tagListKey(film.id)], undefined);
      const [path] = list?.pages ?? [];

      const { number, sha256 } =
        /page-(?<number>\d+)-(?<sha256>[0-9a-f]{64})\.json$/u.exec(path ?? "")
          ?.groups ?? {};

      const page = yield* gallery.page(
        tagListKey(sea.id),
        Number(number),
        Sha256.make(sha256 ?? "")
      );

      ok(page !== null, `the index names ${path}, which is missing`);

      const { photos } = yield* Schema.decodeUnknownEffect(
        Schema.fromJsonString(GalleryPage)
      )(yield* textOf(page.body));

      deepStrictEqual(
        photos.map((photo) => photo.id),
        [shown.photoId]
      );
    }),
  },
  {
    name: "D1 keeps one album per title, orders and removes members in place, refuses a duplicate member, and lists only published members in album order",
    run: Effect.gen(function* run() {
      const albums = yield* Albums;
      const first = yield* asDraft(11);
      const second = yield* asDraft(12);
      const hidden = yield* asDraft(13);
      const album = yield* albums.create(" Coast  Walks ");
      deepStrictEqual(yield* albums.create("coast walks"), album);

      for (const { photoId } of [first, hidden, second]) {
        yield* albums.add(album.id, photoId);
      }

      const twice = yield* albums
        .add(album.id, first.photoId)
        .pipe(Effect.flip, Effect.orDie);

      strictEqual(twice._tag, "AlbumPhotoAlreadyMember");
      yield* Publishing.use((publishing) =>
        Effect.forEach([first, second], ({ photoId }) =>
          publishing.publish(photoId, {})
        )
      );

      const ordered = yield* albums.order(album.id, [
        second.photoId,
        hidden.photoId,
        first.photoId,
      ]);

      deepStrictEqual(ordered.photoIds, [
        second.photoId,
        hidden.photoId,
        first.photoId,
      ]);
      deepStrictEqual((yield* albums.drop(album.id, hidden.photoId)).photoIds, [
        second.photoId,
        first.photoId,
      ]);
      deepStrictEqual((yield* albums.add(album.id, hidden.photoId)).photoIds, [
        second.photoId,
        first.photoId,
        hidden.photoId,
      ]);

      const gallery = yield* PublicGallery;

      const index = yield* Schema.decodeUnknownEffect(
        Schema.fromJsonString(GalleryIndex)
      )(yield* textOf((yield* gallery.index).body));

      const list = index.lists[albumListKey(album.id)];
      strictEqual(list?.photoCount, 2);
      strictEqual(list?.title, "Coast Walks");
      const [path] = list?.pages ?? [];

      const { number, sha256 } =
        /page-(?<number>\d+)-(?<sha256>[0-9a-f]{64})\.json$/u.exec(path ?? "")
          ?.groups ?? {};

      const page = yield* gallery.page(
        albumListKey(album.id),
        Number(number),
        Sha256.make(sha256 ?? "")
      );

      ok(page !== null, `the index names ${path}, which is missing`);

      const { photos } = yield* Schema.decodeUnknownEffect(
        Schema.fromJsonString(GalleryPage)
      )(yield* textOf(page.body));

      deepStrictEqual(
        photos.map((photo) => photo.id),
        [second.photoId, first.photoId]
      );

      yield* albums.remove(album.id);

      const after = yield* Schema.decodeUnknownEffect(
        Schema.fromJsonString(GalleryIndex)
      )(yield* textOf((yield* gallery.index).body));

      strictEqual(after.lists[albumListKey(album.id)], undefined);
    }),
  },
  {
    name: "D1 keeps the order of a reversed album when a middle photo leaves",
    run: Effect.gen(function* run() {
      const albums = yield* Albums;
      const drafts = yield* Effect.forEach([14, 15, 16, 17, 18, 19], asDraft);
      // Added in ID order, then reversed, so each member moves before the ones added ahead of it.
      const ids = drafts.map(({ photoId }) => photoId).toSorted();
      const album = yield* albums.create("Reversed");

      for (const photoId of ids) {
        yield* albums.add(album.id, photoId);
      }

      const reversed = ids.toReversed();
      yield* albums.order(album.id, reversed);
      const middle = reversed.at(2);
      const rest = reversed.filter((photoId) => photoId !== middle);

      if (middle === undefined) {
        return yield* Effect.die(new Error("six photos"));
      }

      deepStrictEqual((yield* albums.drop(album.id, middle)).photoIds, rest);
      deepStrictEqual((yield* albums.get(album.id)).photoIds, rest);

      return yield* Effect.void;
    }),
  },
];
