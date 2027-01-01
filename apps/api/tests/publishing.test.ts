import { expect, it } from "@effect/vitest";
import { Deferred, Effect, Fiber, Layer, Schema, Stream } from "effect";
import { Digest } from "effect/crypto";
import { SqlClient, Statement } from "effect/sql";
import { TestClock } from "effect/testing";

import { makeMemoryBlobs } from "../src/photos/blobs-memory.ts";
import { BlobUnavailable, PublicBlobs } from "../src/photos/blobs.ts";
import type { BlobBody, BlobKey, BlobStore } from "../src/photos/blobs.ts";
import {
  derivativeKinds,
  PhotoId,
  Sha256,
  variantKinds,
} from "../src/photos/domain.ts";
import type { PhotoDetails } from "../src/photos/domain.ts";
import {
  GalleryIndex,
  GalleryPage,
  GalleryPageSize,
} from "../src/photos/gallery-manifest.ts";
import { Photos } from "../src/photos/photos.ts";
import { PublicGallery } from "../src/photos/public-gallery.ts";
import { Publishing } from "../src/photos/publishing.ts";
import {
  declare,
  EDGES,
  publicName,
  publicPath,
  validBodies,
  webp,
} from "./support/fixture.ts";
import { migratedSqlite } from "./support/sqlite.ts";
import { testUploadUrls } from "./support/upload-urls.ts";

const INDEX_KEY = "v2/index.json";
const PAGES_PREFIX = "v2/all/";

const PAGE_PATH =
  /^v2\/all\/page-(?<number>\d+)-(?<sha256>[0-9a-f]{64})\.json$/u;

const COPY_FILE =
  /^photos\/(?<photoId>[0-9a-f]{64})\/(?<kind>[^-]+)-(?<name>[0-9a-f]{64})\.webp$/u;

/** Small, so a few photos fill several pages. */
const PAGE_SIZE = 2;

/** Runs around the public bucket's calls: `before` and `after` every put, `holds` before every check of a public copy, `list` and `remove` before those calls, and `removed` after every remove. A hook that fails fails the call. */
interface Hooks {
  readonly before: (key: BlobKey) => Effect.Effect<void, BlobUnavailable>;
  readonly after: (key: BlobKey) => Effect.Effect<void>;
  readonly holds: (key: BlobKey) => Effect.Effect<void>;
  readonly list: (prefix: string) => Effect.Effect<void, BlobUnavailable>;
  readonly remove: (
    keys: readonly BlobKey[]
  ) => Effect.Effect<void, BlobUnavailable>;
  readonly removed: (
    keys: readonly BlobKey[]
  ) => Effect.Effect<void, BlobUnavailable>;
}

const noHooks: Hooks = {
  after: () => Effect.void,
  before: () => Effect.void,
  holds: () => Effect.void,
  list: () => Effect.void,
  remove: () => Effect.void,
  removed: () => Effect.void,
};

const injected = (operation: string) =>
  Effect.fail(new BlobUnavailable({ cause: "injected fault", operation }));

const hookCalls = (hooks: Hooks) =>
  Layer.effect(
    PublicBlobs,
    Effect.gen(function* wrapPublicBlobs() {
      const store = yield* PublicBlobs;

      const put: BlobStore["put"] = (key, body, expected) =>
        hooks
          .before(key)
          .pipe(
            Effect.andThen(store.put(key, body, expected)),
            Effect.andThen(hooks.after(key))
          );

      const holds: BlobStore["holds"] = (key, expected) =>
        hooks.holds(key).pipe(Effect.andThen(store.holds(key, expected)));

      const list: BlobStore["list"] = (prefix) =>
        hooks.list(prefix).pipe(Effect.andThen(store.list(prefix)));

      const remove: BlobStore["remove"] = (keys) =>
        hooks
          .remove(keys)
          .pipe(
            Effect.andThen(store.remove(keys)),
            Effect.andThen(hooks.removed(keys))
          );

      return { ...store, holds, list, put, remove };
    })
  );

const harness = (hooks: Hooks = noHooks) => {
  const privateBlobs = makeMemoryBlobs();
  const publicBlobs = makeMemoryBlobs();

  const layer = Layer.mergeAll(
    Photos.layer,
    Publishing.layer,
    PublicGallery.layer
  ).pipe(
    Layer.provideMerge(privateBlobs.layer),
    Layer.provideMerge(
      hookCalls(hooks).pipe(Layer.provideMerge(publicBlobs.publicLayer))
    ),
    Layer.provideMerge(testUploadUrls),
    Layer.provideMerge(migratedSqlite),
    Layer.provideMerge(Digest.layerWebCrypto),
    Layer.provideMerge(Layer.succeed(GalleryPageSize, PAGE_SIZE))
  );

  return { layer, privateBlobs, publicBlobs };
};

/** A draft of a distinct photo per seed. */
const draft = (seed: number) =>
  Effect.gen(function* makeDraft() {
    const photos = yield* Photos;
    const declared = yield* declare(validBodies(seed));
    yield* photos.begin(declared.manifest);

    for (const kind of variantKinds) {
      yield* photos.store({
        body: Stream.make(declared.bodies[kind]),
        contentLength: declared.bodies[kind].length,
        kind,
        photoId: declared.photoId,
      });
    }

    yield* photos.finalize(declared.photoId);

    return declared;
  });

const publicKeys = (objects: ReadonlyMap<BlobKey, unknown>) =>
  [...objects.keys()].toSorted();

/** The public copies of photos, without the gallery's own files. */
const photoKeys = (objects: ReadonlyMap<BlobKey, unknown>) =>
  publicKeys(objects).filter((key) => key.startsWith("photos/"));

const textOf = ({ body }: BlobBody) =>
  Stream.runCollect(body).pipe(
    Effect.map((chunks) =>
      new TextDecoder().decode(
        Uint8Array.from(chunks.flatMap((chunk) => [...chunk]))
      )
    )
  );

/** The gallery as a visitor reads it: the index, then every page it names. */
const gallery = Effect.gen(function* readGallery() {
  const reader = yield* PublicGallery;
  const indexText = yield* textOf(yield* reader.index);

  const index = yield* Schema.decodeUnknownEffect(
    Schema.fromJsonString(GalleryIndex)
  )(indexText);

  const texts = [indexText];
  const pages: (typeof GalleryPage.Type)[] = [];

  for (const path of index.lists.all.pages) {
    const { number, sha256 } = PAGE_PATH.exec(path)?.groups ?? {};

    const body = yield* reader.page(
      "all",
      Number(number),
      Sha256.make(sha256 ?? "")
    );

    if (body === null) {
      return yield* Effect.die(
        new Error(`the index names ${path}, which is missing`)
      );
    }

    const text = yield* textOf(body);
    texts.push(text);
    pages.push(
      yield* Schema.decodeUnknownEffect(Schema.fromJsonString(GalleryPage))(
        text
      )
    );
  }

  return {
    index,
    pages,
    photos: pages.flatMap((page) => page.photos),
    text: texts.join("\n"),
  };
});

const listedIds = gallery.pipe(
  Effect.map(({ photos }) => photos.map((photo) => photo.id))
);

/** Every page the index names exists, no other page is in the bucket, every page but the last is full, and the pages list exactly the Published rows. */
const expectGalleryMatchesD1 = (objects: ReadonlyMap<BlobKey, unknown>) =>
  Effect.gen(function* checkGallery() {
    const { index, pages, photos } = yield* gallery;

    const rows = yield* SqlClient.SqlClient.use(
      (sql) =>
        sql<{
          readonly photoId: string;
        }>`SELECT photo_id AS photoId FROM photo WHERE publication = 'Published'`
    );

    expect(photos.map((photo) => photo.id).toSorted()).toEqual(
      rows.map((row) => row.photoId).toSorted()
    );
    expect(index.lists.all.photoCount).toBe(rows.length);
    expect(
      publicKeys(objects).filter((key) => key.startsWith(PAGES_PREFIX))
    ).toEqual(index.lists.all.pages.toSorted());
    expect(
      pages.slice(0, -1).every((page) => page.photos.length === PAGE_SIZE)
    ).toBe(true);
  });

/** The public copies are exactly the files the gallery names, so nothing listed is missing and nothing else is public. */
const expectCopiesMatchGallery = (objects: ReadonlyMap<BlobKey, unknown>) =>
  Effect.gen(function* checkCopies() {
    const { photos } = yield* gallery;

    expect(photoKeys(objects)).toEqual(
      photos
        .flatMap(({ sizes }) => derivativeKinds.map((kind) => sizes[kind].path))
        .toSorted()
    );
  });

const tagOf = (photoId: PhotoId) =>
  Photos.use((photos) => photos.get(photoId)).pipe(
    Effect.map((view) => view._tag)
  );

const refuseUpdates = (when: string) =>
  SqlClient.SqlClient.use((sql) =>
    sql.unsafe(
      `CREATE TRIGGER refuse BEFORE UPDATE OF publication ON photo WHEN ${when} BEGIN SELECT RAISE(ABORT, 'injected'); END`
    )
  );

const allowUpdates = SqlClient.SqlClient.use((sql) =>
  sql.unsafe("DROP TRIGGER refuse")
);

const details: PhotoDetails = {
  alt: "Fog over the bay",
  camera: "FUJIFILM X-T5",
  capturedAt: "2026-10-03T07:12:00",
  exposure: { denominator: 250, numerator: 1 },
  fNumber: 2.8,
  film: "Portra 400",
  focalLengthMm: 85,
  iso: 400,
  lens: "XF56mmF1.2 R WR",
};

it.effect(
  "publish copies only the three derivatives, lists the photo in the gallery, and returns the published view",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const { manifest, photoId } = yield* draft(1);

      const published = yield* Publishing.use((publishing) =>
        publishing.publish(photoId, details)
      );

      expect(published).toMatchObject({
        _tag: "Published",
        details,
        manifest,
        photoId,
      });
      expect(yield* Photos.use((photos) => photos.get(photoId))).toEqual(
        published
      );
      yield* expectCopiesMatchGallery(publicBlobs.objects);
      const { index, photos: listed, text } = yield* gallery;
      expect(index.lists.all).toMatchObject({
        pageCount: 1,
        pageSize: PAGE_SIZE,
        photoCount: 1,
      });
      expect(listed).toEqual([
        {
          ...details,
          id: photoId,
          publishedAt: published.publishedAt,
          sizes: {
            w1200: {
              height: 800,
              path: publicPath(manifest, "w1200"),
              width: 1200,
            },
            w2400: {
              height: 1600,
              path: publicPath(manifest, "w2400"),
              width: 2400,
            },
            w480: {
              height: 320,
              path: publicPath(manifest, "w480"),
              width: 480,
            },
          },
        },
      ]);
      expect(text).not.toMatch(/original|staging\//u);
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect("a photo published with no details lists none in the gallery", () => {
  const { layer, publicBlobs } = harness();

  return Effect.gen(function* run() {
    const { photoId } = yield* draft(1);

    const published = yield* Publishing.use((publishing) =>
      publishing.publish(photoId, {})
    );

    expect(published.details).toEqual({});
    const { photos } = yield* gallery;
    expect(photos).toHaveLength(1);
    expect(Object.keys(photos[0] ?? {}).toSorted()).toEqual([
      "id",
      "publishedAt",
      "sizes",
    ]);
    yield* expectGalleryMatchesD1(publicBlobs.objects);
  }).pipe(Effect.provide(layer));
});

it.effect(
  "publishing again replaces the details, keeps the first publish time, and copies nothing twice",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);
      const first = yield* publishing.publish(photoId, details);
      const keys = photoKeys(publicBlobs.objects);

      publicBlobs.faults.failNext("put");
      yield* Effect.flip(publishing.publish(photoId, { alt: "Bay" }));
      const again = yield* publishing.publish(photoId, { alt: "Bay" });

      expect(again).toEqual({ ...first, details: { alt: "Bay" } });
      expect(photoKeys(publicBlobs.objects)).toEqual(keys);
      const { photos } = yield* gallery;
      expect(photos).toMatchObject([{ alt: "Bay", id: photoId }]);
      expect(photos[0]).not.toHaveProperty("film");
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "publish and unpublish refuse an uploading photo with PhotoNotDraft and an unknown one with PhotoNotFound",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const uploading = yield* declare(validBodies(2));
      yield* Photos.use((photos) => photos.begin(uploading.manifest));
      const unknown = yield* declare(validBodies(3));

      const onUploading: readonly Effect.Effect<
        void,
        { readonly _tag: string }
      >[] = [
        Effect.asVoid(publishing.publish(uploading.photoId, details)),
        Effect.asVoid(publishing.unpublish(uploading.photoId)),
      ];

      for (const call of onUploading) {
        expect(yield* Effect.flip(call)).toEqual(
          expect.objectContaining({
            _tag: "PhotoNotDraft",
            photoId: uploading.photoId,
          })
        );
      }

      const onUnknown: readonly Effect.Effect<
        void,
        { readonly _tag: string }
      >[] = [
        Effect.asVoid(publishing.publish(unknown.photoId, details)),
        Effect.asVoid(publishing.unpublish(unknown.photoId)),
      ];

      for (const call of onUnknown) {
        expect(yield* Effect.flip(call)).toEqual(
          expect.objectContaining({
            _tag: "PhotoNotFound",
            photoId: unknown.photoId,
          })
        );
      }

      expect(publicBlobs.objects.size).toBe(0);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "a publish whose copy fails stays a draft that no visitor can see, and publishing again finishes it",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);

      publicBlobs.faults.failNext("put");
      expect(
        yield* Effect.flip(publishing.publish(photoId, details))
      ).toMatchObject({ _tag: "StorageUnavailable" });
      expect(yield* tagOf(photoId)).toBe("Draft");
      expect(yield* listedIds).toEqual([]);

      expect((yield* publishing.publish(photoId, details))._tag).toBe(
        "Published"
      );
      expect(yield* listedIds).toEqual([photoId]);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "a publish whose mark fails leaves unlisted copies; unpublishing the draft removes them and publishing again finishes it",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);

      yield* refuseUpdates("1");
      expect(
        yield* Effect.flip(publishing.publish(photoId, details))
      ).toMatchObject({
        _tag: "StorageUnavailable",
        operation: "ledger.markPublished",
      });
      yield* allowUpdates;
      expect(yield* tagOf(photoId)).toBe("Draft");
      expect(yield* listedIds).toEqual([]);
      expect(publicBlobs.objects.size).toBe(derivativeKinds.length);

      expect((yield* publishing.unpublish(photoId))._tag).toBe("Draft");
      expect(publicKeys(publicBlobs.objects)).toEqual([INDEX_KEY]);

      expect((yield* publishing.publish(photoId, details))._tag).toBe(
        "Published"
      );
      expect(yield* listedIds).toEqual([photoId]);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "a publish whose gallery write fails is published but unlisted, and publishing again lists it",
  () => {
    let failPage = false;

    const { layer, publicBlobs } = harness({
      ...noHooks,
      before: (key) =>
        Effect.suspend(() => {
          if (!failPage || !key.startsWith(PAGES_PREFIX)) {
            return Effect.void;
          }

          failPage = false;

          return injected("put");
        }),
    });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);
      yield* refuseUpdates("1");
      yield* Effect.flip(publishing.publish(photoId, details));
      yield* allowUpdates;

      // The first page of the gallery fails, before any index names it.
      failPage = true;
      expect(
        yield* Effect.flip(publishing.publish(photoId, details))
      ).toMatchObject({ _tag: "StorageUnavailable", operation: "put" });
      expect(yield* tagOf(photoId)).toBe("Published");
      expect(yield* listedIds).toEqual([]);

      yield* publishing.publish(photoId, details);
      expect(yield* listedIds).toEqual([photoId]);
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "unpublish delists the photo, deletes its public copies, keeps its private objects, and returns the draft",
  () => {
    const { layer, privateBlobs, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const kept = yield* draft(1);
      const removed = yield* draft(2);
      yield* publishing.publish(kept.photoId, details);
      yield* publishing.publish(removed.photoId, details);
      const privateKeys = publicKeys(privateBlobs.objects);

      const unpublished = yield* publishing.unpublish(removed.photoId);

      expect(unpublished).toMatchObject({
        _tag: "Draft",
        manifest: removed.manifest,
        photoId: removed.photoId,
      });
      expect(
        yield* Photos.use((photos) => photos.get(removed.photoId))
      ).toEqual(unpublished);
      expect(yield* listedIds).toEqual([kept.photoId]);
      expect(
        publicKeys(publicBlobs.objects).filter((key) =>
          key.includes(removed.photoId)
        )
      ).toEqual([]);
      expect(publicKeys(privateBlobs.objects)).toEqual(privateKeys);
      expect(yield* publishing.unpublish(removed.photoId)).toEqual(unpublished);
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "an unpublish whose gallery write fails is Unpublishing with the old listing intact, and unpublishing again finishes it",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);
      yield* publishing.publish(photoId, details);

      publicBlobs.faults.failNext("put");
      expect(yield* Effect.flip(publishing.unpublish(photoId))).toMatchObject({
        _tag: "StorageUnavailable",
      });
      expect(yield* Photos.use((photos) => photos.get(photoId))).toMatchObject({
        _tag: "Unpublishing",
        details,
        photoId,
      });
      expect(yield* listedIds).toEqual([photoId]);
      expect(photoKeys(publicBlobs.objects)).toHaveLength(
        derivativeKinds.length
      );

      expect((yield* publishing.unpublish(photoId))._tag).toBe("Draft");
      expect(yield* listedIds).toEqual([]);
      expect(publicKeys(publicBlobs.objects)).toEqual([INDEX_KEY]);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "an unpublish whose delete fails is delisted but still Unpublishing, never Draft, until unpublishing again deletes the copies",
  () => {
    // Only the photo's own copies fail; the gallery's pages list and remove as usual.
    let failNext: "list" | "remove" | null = null;

    const failOnPhotos = (operation: "list" | "remove", onPhotos: boolean) =>
      Effect.suspend(() => {
        if (failNext !== operation || !onPhotos) {
          return Effect.void;
        }

        failNext = null;

        return injected(operation);
      });

    const { layer, publicBlobs } = harness({
      ...noHooks,
      list: (prefix) => failOnPhotos("list", prefix.startsWith("photos/")),
      remove: (keys) =>
        failOnPhotos(
          "remove",
          keys.some((key) => key.startsWith("photos/"))
        ),
    });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);
      yield* publishing.publish(photoId, details);

      for (const operation of ["list", "remove"] as const) {
        failNext = operation;
        expect(yield* Effect.flip(publishing.unpublish(photoId))).toMatchObject(
          { _tag: "StorageUnavailable", operation }
        );
        expect(yield* tagOf(photoId)).toBe("Unpublishing");
        expect(yield* listedIds).toEqual([]);
        expect(photoKeys(publicBlobs.objects)).toHaveLength(
          derivativeKinds.length
        );
      }

      expect((yield* publishing.unpublish(photoId))._tag).toBe("Draft");
      expect(publicKeys(publicBlobs.objects)).toEqual([INDEX_KEY]);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "an unpublish whose final mark fails stays Unpublishing with its copies gone, and unpublishing again marks it Draft",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);
      yield* publishing.publish(photoId, details);

      yield* refuseUpdates("NEW.publication IS NULL");
      expect(yield* Effect.flip(publishing.unpublish(photoId))).toMatchObject({
        _tag: "StorageUnavailable",
        operation: "ledger.markPrivate",
      });
      yield* allowUpdates;
      expect(yield* tagOf(photoId)).toBe("Unpublishing");
      expect(publicKeys(publicBlobs.objects)).toEqual([INDEX_KEY]);

      expect((yield* publishing.unpublish(photoId))._tag).toBe("Draft");
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "publishing an Unpublishing photo copies what the unpublish deleted and lists it again",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);
      yield* publishing.publish(photoId, details);
      yield* refuseUpdates("NEW.publication IS NULL");
      yield* Effect.flip(publishing.unpublish(photoId));
      yield* allowUpdates;

      expect((yield* publishing.publish(photoId, details))._tag).toBe(
        "Published"
      );
      expect(yield* listedIds).toEqual([photoId]);
      expect(photoKeys(publicBlobs.objects)).toHaveLength(
        derivativeKinds.length
      );
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "an index put that lands after a newer one is written again, so the gallery lists exactly the Published rows",
  () => {
    const held = Deferred.makeUnsafe<true>();
    const release = Deferred.makeUnsafe<true>();
    let holdNextIndex = false;

    const { layer, publicBlobs } = harness({
      ...noHooks,
      before: (key) =>
        Effect.suspend(() => {
          if (key !== INDEX_KEY || !holdNextIndex) {
            return Effect.void;
          }

          holdNextIndex = false;

          return Deferred.succeed(held, true).pipe(
            Effect.andThen(Deferred.await(release))
          );
        }),
    });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const kept = (yield* draft(1)).photoId;
      const removed = (yield* draft(2)).photoId;
      yield* publishing.publish(kept, details);
      yield* publishing.publish(removed, details);

      // Writer A reads both photos as Published and puts their page, then its index put waits.
      holdNextIndex = true;

      const writerA = yield* Effect.forkChild(
        publishing.publish(kept, { alt: "Bay" })
      );

      yield* Deferred.await(held);
      // Writer B delists a photo, removes A's page, and its index put lands first.
      yield* publishing.unpublish(removed);
      yield* Deferred.succeed(release, true);
      yield* Fiber.join(writerA);

      const publishedRows = yield* SqlClient.SqlClient.use(
        (sql) =>
          sql<{
            readonly photoId: string;
          }>`SELECT photo_id AS photoId FROM photo WHERE publication = 'Published'`
      );

      expect(publishedRows.map((row) => row.photoId)).toEqual([kept]);
      const { photos } = yield* gallery;
      expect(photos).toMatchObject([{ alt: "Bay", id: kept }]);
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "an unpublish between publish's copies and its mark leaves the photo Draft with no public copies",
  () => {
    const copied = Deferred.makeUnsafe<true>();
    const resume = Deferred.makeUnsafe<true>();
    let derivativePuts = 0;

    const { layer, publicBlobs } = harness({
      ...noHooks,
      after: (key) =>
        Effect.suspend(() => {
          if (!key.startsWith("photos/")) {
            return Effect.void;
          }

          derivativePuts += 1;

          // The third copy has landed; hold the copy step open so the mark waits.
          return derivativePuts === derivativeKinds.length
            ? Deferred.succeed(copied, true).pipe(
                Effect.andThen(Deferred.await(resume))
              )
            : Effect.void;
        }),
    });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);

      const publisher = yield* Effect.forkChild(
        publishing.publish(photoId, details)
      );

      yield* Deferred.await(copied);
      // The row is still Draft, so this unpublish deletes the copies and returns.
      expect((yield* publishing.unpublish(photoId))._tag).toBe("Draft");
      yield* Deferred.succeed(resume, true);
      expect(yield* Effect.flip(Fiber.join(publisher))).toMatchObject({
        _tag: "PhotoNotDraft",
      });

      expect(yield* tagOf(photoId)).toBe("Draft");
      expect(yield* listedIds).toEqual([]);
      expect(photoKeys(publicBlobs.objects)).toEqual([]);
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

/** Holds the next put of the index until `release`, and signals `held` when it starts waiting. */
const holdNextIndexPut = () => {
  const held = Deferred.makeUnsafe<true>();
  const release = Deferred.makeUnsafe<true>();
  const state = { armed: false };

  const before = (key: BlobKey) =>
    Effect.suspend(() => {
      if (key !== INDEX_KEY || !state.armed) {
        return Effect.void;
      }

      state.armed = false;

      return Deferred.succeed(held, true).pipe(
        Effect.andThen(Deferred.await(release))
      );
    });

  return { before, held, release, state };
};

type Faults = ReturnType<typeof makeMemoryBlobs>["faults"];

/** Holds the next `reads` reads of the private bucket until `release`, and signals `held` once all wait. A publish of a draft reads its three sources at once before it puts any copy. */
const holdReads = (faults: Faults, reads: number = derivativeKinds.length) => {
  const held = Deferred.makeUnsafe<true>();
  const release = Deferred.makeUnsafe<true>();
  let waiting = 0;

  const arm = () => {
    faults.beforeNext(
      "read",
      Effect.suspend(() => {
        waiting += 1;

        if (waiting < reads) {
          arm();
        }

        return (
          waiting === reads ? Deferred.succeed(held, true) : Effect.void
        ).pipe(Effect.andThen(Deferred.await(release)));
      })
    );
  };

  arm();

  return { held, release };
};

const decodeKind = Schema.decodeUnknownEffect(
  Schema.Literals(["w480", "w1200", "w2400"])
);

/** One public copy by its path, read as the public route reads it. */
const copyAt = Effect.fnUntraced(function* copyAt(path: string) {
  const { kind, name, photoId } = COPY_FILE.exec(path)?.groups ?? {};
  const reader = yield* PublicGallery;

  return yield* reader.derivative(
    PhotoId.make(photoId ?? ""),
    yield* decodeKind(kind),
    Sha256.make(name ?? "")
  );
});

/** Whether a visitor can read any of the paths. */
const readable = Effect.fnUntraced(function* readable(
  paths: readonly string[]
) {
  for (const path of paths) {
    if ((yield* copyAt(path)) !== null) {
      return true;
    }
  }

  return false;
});

/** Every path the gallery gives for its photos' copies. */
const listedPaths = gallery.pipe(
  Effect.map(({ photos }) =>
    photos.flatMap(({ sizes }) =>
      derivativeKinds.map((kind) => sizes[kind].path)
    )
  )
);

it.effect(
  "a publish still running after its retry and an unpublish leaves the photo Draft, unlisted and with no public copies",
  () => {
    const { layer, privateBlobs, publicBlobs } = harness();
    const hold = holdReads(privateBlobs.faults);

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);

      const older = yield* Effect.forkChild(
        Effect.exit(publishing.publish(photoId, details))
      );

      yield* Deferred.await(hold.held);
      yield* publishing.publish(photoId, details);
      yield* publishing.unpublish(photoId);
      yield* Deferred.succeed(hold.release, true);
      const answer = yield* Fiber.join(older);

      expect(yield* tagOf(photoId)).toBe("Draft");
      expect(yield* listedIds).toEqual([]);
      expect(photoKeys(publicBlobs.objects)).toEqual([]);
      expect(yield* Effect.flip(answer)).toMatchObject({
        _tag: "PhotoNotDraft",
      });
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "a publish still running after one with new words keeps the new words and answers with them",
  () => {
    const { layer, privateBlobs, publicBlobs } = harness();
    const hold = holdReads(privateBlobs.faults);

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);

      const older = yield* Effect.forkChild(
        publishing.publish(photoId, details)
      );

      yield* Deferred.await(hold.held);
      yield* publishing.publish(photoId, details);
      const newer = yield* publishing.publish(photoId, { alt: "Bay" });
      yield* Deferred.succeed(hold.release, true);
      const answer = yield* Fiber.join(older);

      expect(yield* Photos.use((photos) => photos.get(photoId))).toEqual(newer);
      const { photos } = yield* gallery;
      expect(photos).toMatchObject([{ alt: "Bay", id: photoId }]);
      expect(photos[0]).not.toHaveProperty("film");
      yield* expectCopiesMatchGallery(publicBlobs.objects);
      expect(answer).toEqual(newer);
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

/** Sends the photo's draft again with another w480, up to a finalized draft. */
const rerender = ({
  bodies,
  photoId,
}: Effect.Success<ReturnType<typeof draft>>) =>
  Effect.gen(function* reopenDraft() {
    const photos = yield* Photos;

    const rerendered = yield* declare({
      ...bodies,
      w480: webp("VP8L", ...EDGES.w480),
    });

    yield* photos.begin(rerendered.manifest);

    yield* photos.store({
      body: Stream.make(rerendered.bodies.w480),
      contentLength: rerendered.bodies.w480.length,
      kind: "w480",
      photoId,
    });
    yield* photos.finalize(photoId);
  });

for (const cleanup of ["removes", "fails to remove"] as const) {
  it.effect(
    `a publish still running after a reopen whose finalize ${cleanup} the old derivative, and a publish of the new ones, answers with the newer publish`,
    () => {
      const { layer, privateBlobs, publicBlobs } = harness();
      const hold = holdReads(privateBlobs.faults);

      return Effect.gen(function* run() {
        const publishing = yield* Publishing;
        const original = yield* draft(1);
        const { photoId } = original;

        const older = yield* Effect.forkChild(
          publishing.publish(photoId, details)
        );

        yield* Deferred.await(hold.held);

        if (cleanup === "fails to remove") {
          privateBlobs.faults.failNext("list");
        }

        yield* rerender(original);
        const newer = yield* publishing.publish(photoId, { alt: "Bay" });
        yield* Deferred.succeed(hold.release, true);

        expect(yield* Fiber.join(older)).toEqual(newer);
        expect(yield* listedIds).toEqual([photoId]);
        yield* expectCopiesMatchGallery(publicBlobs.objects);
        yield* expectGalleryMatchesD1(publicBlobs.objects);
      }).pipe(Effect.provide(layer));
    }
  );
}

it.effect(
  "a publish stopped partway by a reopen that removed its source leaves the new draft with no public copies",
  () => {
    const { layer, privateBlobs, publicBlobs } = harness();
    // The first source a publish reads is w480, the one the reopen replaces.
    const hold = holdReads(privateBlobs.faults, 1);

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const original = yield* draft(1);
      const { photoId } = original;

      const older = yield* Effect.forkChild(
        publishing.publish(photoId, details)
      );

      yield* Deferred.await(hold.held);
      yield* rerender(original);
      yield* Deferred.succeed(hold.release, true);

      expect(yield* Effect.flip(Fiber.join(older))).toMatchObject({
        _tag: "PhotoNotDraft",
      });
      expect(yield* tagOf(photoId)).toBe("Draft");
      expect(photoKeys(publicBlobs.objects)).toEqual([]);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "a publish held after its first database statement cannot undo an unpublish that finished meanwhile",
  () => {
    const held = Deferred.makeUnsafe<true>();
    const release = Deferred.makeUnsafe<true>();
    let statements = 0;
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);

      const older = yield* publishing.publish(photoId, details).pipe(
        Effect.provideService(Statement.CurrentTransformer, (statement) =>
          Effect.suspend(() => {
            statements += 1;

            return statements === 2
              ? Deferred.succeed(held, true).pipe(
                  Effect.andThen(Deferred.await(release)),
                  Effect.as(statement)
                )
              : Effect.succeed(statement);
          })
        ),
        Effect.forkChild
      );

      yield* Deferred.await(held);
      yield* publishing.publish(photoId, details);
      yield* publishing.unpublish(photoId);
      yield* Deferred.succeed(release, true);

      expect(yield* Effect.flip(Fiber.join(older))).toMatchObject({
        _tag: "PhotoNotDraft",
      });
      expect(yield* tagOf(photoId)).toBe("Draft");
      expect(yield* listedIds).toEqual([]);
      expect(photoKeys(publicBlobs.objects)).toEqual([]);
    }).pipe(Effect.provide(layer));
  }
);

/** Holds the first remove of a photo's public copies until `release`; `removed` then fails that call, as when its Worker dies right after the delete. */
const holdFirstRemoval = (diesAfter: boolean) => {
  const held = Deferred.makeUnsafe<true>();
  const release = Deferred.makeUnsafe<true>();
  let stale: readonly BlobKey[] | null = null;

  const remove = (keys: readonly BlobKey[]) =>
    Effect.suspend(() => {
      if (stale !== null || !keys.some((key) => key.startsWith("photos/"))) {
        return Effect.void;
      }

      stale = keys;

      return Deferred.succeed(held, true).pipe(
        Effect.andThen(Deferred.await(release))
      );
    });

  const removed = (keys: readonly BlobKey[]) =>
    Effect.suspend(() =>
      diesAfter && keys === stale ? injected("remove") : Effect.void
    );

  return { held, release, remove, removed };
};

it.effect(
  "an overtaken publish whose delete lands after a newer publish leaves every copy of the newer one",
  () => {
    const removal = holdFirstRemoval(false);

    const { layer, privateBlobs, publicBlobs } = harness({
      ...noHooks,
      remove: removal.remove,
    });

    const hold = holdReads(privateBlobs.faults);

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);

      const older = yield* Effect.forkChild(
        publishing.publish(photoId, details)
      );

      yield* Deferred.await(hold.held);
      yield* publishing.unpublish(photoId);
      yield* Deferred.succeed(hold.release, true);
      yield* Deferred.await(removal.held);
      const newer = yield* publishing.publish(photoId, { alt: "Bay" });
      // Nothing may depend on copying the files again after the delete.
      privateBlobs.faults.failNext("read");
      yield* Deferred.succeed(removal.release, true);
      expect(yield* Fiber.join(older)).toEqual(newer);

      expect(yield* Photos.use((photos) => photos.get(photoId))).toEqual(newer);
      expect(yield* listedIds).toEqual([photoId]);
      yield* expectCopiesMatchGallery(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "an unpublish whose delete lands after a newer publish, and which then dies, leaves every copy of the newer one",
  () => {
    const removal = holdFirstRemoval(true);

    const { layer, publicBlobs } = harness({
      ...noHooks,
      remove: removal.remove,
      removed: removal.removed,
    });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);
      yield* publishing.publish(photoId, details);

      const older = yield* Effect.forkChild(publishing.unpublish(photoId));
      yield* Deferred.await(removal.held);
      const newer = yield* publishing.publish(photoId, { alt: "Bay" });
      yield* Deferred.succeed(removal.release, true);
      expect(yield* Effect.flip(Fiber.join(older))).toMatchObject({
        _tag: "StorageUnavailable",
        operation: "remove",
      });

      expect(yield* Photos.use((photos) => photos.get(photoId))).toEqual(newer);
      expect(yield* listedIds).toEqual([photoId]);
      yield* expectCopiesMatchGallery(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "a publish overtaken by a retry that failed leaves the draft with no public copies, and a fresh publish works",
  () => {
    let failCopies = false;

    const { layer, privateBlobs, publicBlobs } = harness({
      ...noHooks,
      before: (key) =>
        Effect.suspend(() =>
          failCopies && key.startsWith("photos/")
            ? injected("put")
            : Effect.void
        ),
    });

    const hold = holdReads(privateBlobs.faults);

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);

      const older = yield* Effect.forkChild(
        publishing.publish(photoId, details)
      );

      yield* Deferred.await(hold.held);
      failCopies = true;
      expect(
        yield* Effect.flip(publishing.publish(photoId, details))
      ).toMatchObject({ _tag: "StorageUnavailable" });
      expect(photoKeys(publicBlobs.objects)).toEqual([]);
      failCopies = false;
      yield* Deferred.succeed(hold.release, true);

      expect(yield* Effect.flip(Fiber.join(older))).toMatchObject({
        _tag: "PhotoNotDraft",
      });
      expect(yield* tagOf(photoId)).toBe("Draft");
      expect(photoKeys(publicBlobs.objects)).toEqual([]);

      yield* publishing.publish(photoId, details);
      expect(yield* listedIds).toEqual([photoId]);
      yield* expectCopiesMatchGallery(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "an overtaken publish never makes an address from before the takedown readable again, even while it cleans up",
  () => {
    const removal = holdFirstRemoval(false);
    let armed = false;

    const { layer, privateBlobs, publicBlobs } = harness({
      ...noHooks,
      remove: (keys) => (armed ? removal.remove(keys) : Effect.void),
    });

    const hold = holdReads(privateBlobs.faults);

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);

      const older = yield* Effect.forkChild(
        publishing.publish(photoId, details)
      );

      yield* Deferred.await(hold.held);
      yield* publishing.publish(photoId, details);
      const paths = yield* listedPaths;
      expect(yield* readable(paths)).toBe(true);
      yield* publishing.unpublish(photoId);
      expect(yield* readable(paths)).toBe(false);

      armed = true;
      yield* Deferred.succeed(hold.release, true);
      // Its three copies have landed and wait for their removal.
      yield* Deferred.await(removal.held);
      expect(photoKeys(publicBlobs.objects)).toHaveLength(
        derivativeKinds.length
      );
      expect(yield* readable(paths)).toBe(false);
      yield* Deferred.succeed(removal.release, true);

      expect(yield* Effect.flip(Fiber.join(older))).toMatchObject({
        _tag: "PhotoNotDraft",
      });
      expect(photoKeys(publicBlobs.objects)).toEqual([]);
    }).pipe(Effect.provide(layer));
  }
);

for (const operation of ["put", "list"] as const) {
  it.effect(
    `an overtaken publish whose cleanup meets one failed ${operation} still removes its copies and asks for no retry`,
    () => {
      const { layer, privateBlobs, publicBlobs } = harness({
        ...noHooks,
        before: (key) =>
          Effect.suspend(() => (key === INDEX_KEY ? fail("put") : Effect.void)),
        list: (prefix) =>
          Effect.suspend(() =>
            prefix.startsWith("photos/") ? fail("list") : Effect.void
          ),
      });

      let armed = false;

      const fail = (failing: "put" | "list") => {
        if (!armed || failing !== operation) {
          return Effect.void;
        }

        armed = false;

        return injected(failing);
      };

      const hold = holdReads(privateBlobs.faults);

      return Effect.gen(function* run() {
        const publishing = yield* Publishing;
        const { photoId } = yield* draft(1);

        const older = yield* Effect.forkChild(
          publishing.publish(photoId, details)
        );

        yield* Deferred.await(hold.held);
        yield* publishing.publish(photoId, details);
        yield* publishing.unpublish(photoId);
        armed = true;
        yield* Deferred.succeed(hold.release, true);

        expect(yield* Effect.flip(Fiber.join(older))).toMatchObject({
          _tag: "PhotoNotDraft",
        });
        expect(armed).toBe(false);
        expect(yield* tagOf(photoId)).toBe("Draft");
        expect(photoKeys(publicBlobs.objects)).toEqual([]);
      }).pipe(Effect.provide(layer));
    }
  );
}

it.effect(
  "an overtaken publish deletes its copies even when every gallery write of its cleanup fails",
  () => {
    let failIndex = false;

    const { layer, privateBlobs, publicBlobs } = harness({
      ...noHooks,
      before: (key) =>
        Effect.suspend(() =>
          failIndex && key === INDEX_KEY ? injected("put") : Effect.void
        ),
    });

    const hold = holdReads(privateBlobs.faults);

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);

      const older = yield* Effect.forkChild(
        publishing.publish(photoId, details)
      );

      yield* Deferred.await(hold.held);
      yield* publishing.publish(photoId, details);
      yield* publishing.unpublish(photoId);
      expect(photoKeys(publicBlobs.objects)).toEqual([]);
      failIndex = true;
      yield* Deferred.succeed(hold.release, true);

      expect(yield* Effect.flip(Fiber.join(older))).toMatchObject({
        _tag: "PhotoNotDraft",
      });
      expect(yield* tagOf(photoId)).toBe("Draft");
      expect(yield* listedIds).toEqual([]);
      expect(photoKeys(publicBlobs.objects)).toEqual([]);
    }).pipe(Effect.provide(layer));
  }
);

for (const retry of ["publish", "unpublish"] as const) {
  it.effect(
    `a gallery index that an overtaken publish left out of date is repaired by the next ${retry}, even while the photo is Uploading`,
    () => {
      const hold = holdNextIndexPut();
      let failIndex = false;

      const { layer, publicBlobs } = harness({
        ...noHooks,
        // The held put itself still lands; every index put after it fails.
        after: (key) =>
          Effect.sync(() => {
            failIndex ||= key === INDEX_KEY && landing;
          }),
        before: (key) =>
          failIndex && key === INDEX_KEY ? injected("put") : hold.before(key),
      });

      let landing = false;

      return Effect.gen(function* run() {
        const publishing = yield* Publishing;
        const { bodies, photoId } = yield* draft(1);
        hold.state.armed = true;

        const older = yield* Effect.forkChild(
          publishing.publish(photoId, details)
        );

        yield* Deferred.await(hold.held);
        yield* publishing.unpublish(photoId);
        expect(yield* listedIds).toEqual([]);

        const rerendered = yield* declare({
          ...bodies,
          w480: webp("VP8L", ...EDGES.w480),
        });

        yield* Photos.use((photos) => photos.begin(rerendered.manifest));
        landing = true;
        yield* Deferred.succeed(hold.release, true);
        expect(yield* Effect.flip(Fiber.join(older))).toMatchObject({
          _tag: "PhotoNotDraft",
        });
        expect(failIndex).toBe(true);
        // The index names a page that the unpublish deleted.
        expect((yield* Effect.exit(gallery))._tag).toBe("Failure");

        landing = false;
        failIndex = false;

        const again =
          retry === "publish"
            ? Effect.asVoid(publishing.publish(photoId, details))
            : Effect.asVoid(publishing.unpublish(photoId));

        expect(yield* Effect.flip(again)).toMatchObject({
          _tag: "PhotoNotDraft",
        });
        expect(yield* tagOf(photoId)).toBe("Uploading");
        expect(yield* listedIds).toEqual([]);
        expect(photoKeys(publicBlobs.objects)).toEqual([]);
        yield* expectGalleryMatchesD1(publicBlobs.objects);
      }).pipe(Effect.provide(layer));
    }
  );
}

for (const retry of ["publish", "unpublish"] as const) {
  it.effect(
    `copies an overtaken publish could not remove go at the next ${retry}, even while the photo is Uploading`,
    () => {
      let failing = false;

      const { layer, privateBlobs, publicBlobs } = harness({
        ...noHooks,
        list: (prefix) =>
          Effect.suspend(() =>
            failing && prefix.startsWith("photos/")
              ? injected("list")
              : Effect.void
          ),
        remove: (keys) =>
          Effect.suspend(() =>
            failing && keys.some((key) => key.startsWith("photos/"))
              ? injected("remove")
              : Effect.void
          ),
      });

      const hold = holdReads(privateBlobs.faults);

      return Effect.gen(function* run() {
        const publishing = yield* Publishing;
        const { bodies, manifest, photoId } = yield* draft(1);

        const older = yield* Effect.forkChild(
          publishing.publish(photoId, details)
        );

        yield* Deferred.await(hold.held);
        yield* publishing.publish(photoId, details);
        const paths = yield* listedPaths;
        yield* publishing.unpublish(photoId);

        const rerendered = yield* declare({
          ...bodies,
          w480: webp("VP8L", ...EDGES.w480),
        });

        expect(rerendered.manifest).not.toEqual(manifest);
        yield* Photos.use((photos) => photos.begin(rerendered.manifest));

        failing = true;
        yield* Deferred.succeed(hold.release, true);
        expect(yield* Effect.flip(Fiber.join(older))).toMatchObject({
          _tag: "PhotoNotDraft",
        });
        expect(yield* readable(paths)).toBe(false);
        expect(photoKeys(publicBlobs.objects)).toHaveLength(
          derivativeKinds.length
        );

        failing = false;

        const again =
          retry === "publish"
            ? Effect.asVoid(publishing.publish(photoId, details))
            : Effect.asVoid(publishing.unpublish(photoId));

        expect(yield* Effect.flip(again)).toMatchObject({
          _tag: "PhotoNotDraft",
        });
        expect(yield* tagOf(photoId)).toBe("Uploading");
        expect(photoKeys(publicBlobs.objects)).toEqual([]);
      }).pipe(Effect.provide(layer));
    }
  );
}

it.effect(
  "publishing a published photo again replaces copies that went missing, at new paths",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);
      const first = yield* publishing.publish(photoId, details);
      const paths = yield* listedPaths;

      for (const key of photoKeys(publicBlobs.objects).slice(0, 1)) {
        publicBlobs.objects.delete(key);
      }

      expect(yield* publishing.publish(photoId, details)).toEqual(first);
      yield* expectCopiesMatchGallery(publicBlobs.objects);
      yield* expectGalleryMatchesD1(publicBlobs.objects);
      expect(yield* readable(paths)).toBe(false);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "an unpublish that finishes between publish's mark and its cleanup leaves the photo Draft with no public copies",
  () => {
    const marked = Deferred.makeUnsafe<true>();
    const resume = Deferred.makeUnsafe<true>();
    let waiting = true;

    const { layer, publicBlobs } = harness({
      ...noHooks,
      list: (prefix) =>
        Effect.suspend(() => {
          // The publish lists the photo's copies once, after its mark.
          if (!waiting || !prefix.startsWith("photos/")) {
            return Effect.void;
          }

          waiting = false;

          return Deferred.succeed(marked, true).pipe(
            Effect.andThen(Deferred.await(resume))
          );
        }),
    });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const { photoId } = yield* draft(1);

      const publisher = yield* Effect.forkChild(
        publishing.publish(photoId, details)
      );

      yield* Deferred.await(marked);
      expect(yield* tagOf(photoId)).toBe("Published");
      expect((yield* publishing.unpublish(photoId))._tag).toBe("Draft");
      yield* Deferred.succeed(resume, true);
      yield* Fiber.join(publisher);

      expect(yield* tagOf(photoId)).toBe("Draft");
      expect(yield* listedIds).toEqual([]);
      expect(publicKeys(publicBlobs.objects)).toEqual([INDEX_KEY]);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "begin refuses a new manifest while Published or Unpublishing, and store and finalize leave a published photo as it is",
  () => {
    const { layer } = harness();

    return Effect.gen(function* run() {
      const photos = yield* Photos;
      const publishing = yield* Publishing;
      const { bodies, manifest, photoId } = yield* draft(1);
      const published = yield* publishing.publish(photoId, details);

      const rerendered = {
        ...manifest,
        w480: { ...manifest.w480, height: 319 },
      };

      expect(yield* Effect.flip(photos.begin(rerendered))).toMatchObject({
        _tag: "PhotoManifestConflict",
      });
      expect(yield* photos.begin(manifest)).toEqual(published);
      expect(yield* photos.finalize(photoId)).toEqual(published);
      expect(
        yield* Effect.flip(
          photos.store({
            body: Stream.make(bodies.w480),
            contentLength: bodies.w480.length,
            kind: "w480",
            photoId,
          })
        )
      ).toMatchObject({ _tag: "PhotoAlreadyDraft" });

      yield* refuseUpdates("NEW.publication IS NULL");
      yield* Effect.flip(publishing.unpublish(photoId));
      yield* allowUpdates;
      expect(yield* Effect.flip(photos.begin(rerendered))).toMatchObject({
        _tag: "PhotoManifestConflict",
      });
      expect(yield* tagOf(photoId)).toBe("Unpublishing");
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "the gallery lists captured photos newest first, then photos without a capture time, newest published first",
  () => {
    const { layer } = harness();

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const older = (yield* draft(1)).photoId;
      const newer = (yield* draft(2)).photoId;
      const uncapturedFirst = (yield* draft(3)).photoId;
      const uncapturedSecond = (yield* draft(4)).photoId;
      yield* publishing.publish(uncapturedFirst, {});
      yield* TestClock.adjust("1 millis");
      yield* publishing.publish(older, { capturedAt: "2025-01-02T03:04:05" });
      yield* TestClock.adjust("1 millis");
      yield* publishing.publish(uncapturedSecond, { alt: "No date" });
      yield* TestClock.adjust("1 millis");
      yield* publishing.publish(newer, { capturedAt: "2026-01-02T03:04:05" });

      expect(yield* listedIds).toEqual([
        newer,
        older,
        uncapturedSecond,
        uncapturedFirst,
      ]);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "the public reader answers an empty gallery before the first publish, and never a draft's derivative",
  () => {
    const { layer } = harness();

    return Effect.gen(function* run() {
      const { index, photos } = yield* gallery;
      expect(photos).toEqual([]);
      expect(index).toMatchObject({
        lists: { all: { pageCount: 0, pages: [], photoCount: 0 } },
        version: 2,
      });

      const unpublished = yield* draft(1);
      const reader = yield* PublicGallery;
      expect(
        yield* reader.derivative(
          unpublished.photoId,
          "w480",
          publicName(unpublished.manifest, "w480")
        )
      ).toBe(null);

      yield* Publishing.use((publishing) =>
        publishing.publish(unpublished.photoId, details)
      );

      // The address that had nothing for the draft is the one the gallery lists now.
      const path = publicPath(unpublished.manifest, "w480");
      expect(yield* listedPaths).toContain(path);
      const found = yield* copyAt(path);

      expect(found?.size).toBe(unpublished.manifest.w480.bytes);
    }).pipe(Effect.provide(layer));
  }
);

/** Details captured on `day` of January 2026; a later day lists earlier. */
const capturedOn = (day: number): PhotoDetails => ({
  capturedAt: `2026-01-${String(day).padStart(2, "0")}T00:00:00`,
});

/** Publishes a draft of each seed, captured one day earlier than the one before, starting on day 20. */
const publishCaptured = (seeds: readonly number[]) =>
  Effect.gen(function* publishEach() {
    const publishing = yield* Publishing;
    const ids: PhotoId[] = [];

    for (const [index, seed] of seeds.entries()) {
      const { photoId } = yield* draft(seed);
      yield* publishing.publish(photoId, capturedOn(20 - index));
      ids.push(photoId);
    }

    return ids;
  });

it.effect(
  "publishing one photo into a gallery of four pages puts only the pages from its position on, then the index",
  () => {
    const puts: string[] = [];

    const { layer, publicBlobs } = harness({
      ...noHooks,
      before: (key) =>
        Effect.sync(() => {
          if (key.startsWith("v2/")) {
            puts.push(key);
          }
        }),
    });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      // Captured on days 20 down to 13: four full pages, newest first.
      yield* publishCaptured([1, 2, 3, 4, 5, 6, 7, 8]);
      const before = (yield* gallery).index.lists.all.pages;
      expect(before).toHaveLength(4);
      puts.length = 0;

      // Captured between days 17 and 16, it opens page 3 and pushes every later photo one place on.
      const { photoId } = yield* draft(9);
      yield* publishing.publish(photoId, {
        capturedAt: "2026-01-16T12:00:00",
      });

      const after = yield* gallery;
      const { pages } = after.index.lists.all;
      expect(pages).toHaveLength(5);
      expect(pages.slice(0, 2)).toEqual(before.slice(0, 2));
      expect(puts).toEqual([...pages.slice(2), INDEX_KEY]);
      expect(after.pages[2]?.photos[0]?.id).toBe(photoId);
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "two overlapping publishes into a gallery of several pages end with every page matching D1",
  () => {
    const hold = holdNextIndexPut();
    const { layer, publicBlobs } = harness({ ...noHooks, before: hold.before });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      yield* publishCaptured([1, 2, 3]);
      const first = (yield* draft(4)).photoId;
      const second = (yield* draft(5)).photoId;

      // Writer A puts the pages for four photos, then its index put waits.
      hold.state.armed = true;

      const writerA = yield* Effect.forkChild(
        publishing.publish(first, capturedOn(25))
      );

      yield* Deferred.await(hold.held);
      // Writer B publishes a fifth photo, removes A's pages, and its index lands first.
      yield* publishing.publish(second, capturedOn(24));
      yield* Deferred.succeed(hold.release, true);
      yield* Fiber.join(writerA);

      expect((yield* listedIds).slice(0, 2)).toEqual([first, second]);
      expect((yield* gallery).index.lists.all.pageCount).toBe(3);
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "a writer that sees a newer gallery version leaves the newer index's pages in place, even when its next pass fails",
  () => {
    const indexHold = holdNextIndexPut();
    const listHeld = Deferred.makeUnsafe<true>();
    const listRelease = Deferred.makeUnsafe<true>();
    const indexPutDone = Deferred.makeUnsafe<true>();
    const resumeAfterIndex = Deferred.makeUnsafe<true>();
    const state = { failList: false, holdAfterIndex: false, holdList: false };

    const { layer } = harness({
      ...noHooks,
      after: (key) =>
        Effect.suspend(() => {
          if (key !== INDEX_KEY || !state.holdAfterIndex) {
            return Effect.void;
          }

          state.holdAfterIndex = false;

          return Deferred.succeed(indexPutDone, true).pipe(
            Effect.andThen(Deferred.await(resumeAfterIndex))
          );
        }),
      before: indexHold.before,
      list: (prefix) =>
        Effect.suspend(() => {
          if (prefix !== PAGES_PREFIX) {
            return Effect.void;
          }

          if (state.failList) {
            state.failList = false;

            return injected("list");
          }

          if (!state.holdList) {
            return Effect.void;
          }

          state.holdList = false;

          return Deferred.succeed(listHeld, true).pipe(
            Effect.andThen(Deferred.await(listRelease))
          );
        }),
    });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      yield* publishCaptured([1, 2, 3]);
      const first = (yield* draft(4)).photoId;
      const second = (yield* draft(5)).photoId;

      // Writer A reads version v and its rows, then waits before it lists the pages.
      state.holdList = true;

      const writerA = yield* Effect.forkChild(
        publishing.publish(first, capturedOn(25))
      );

      yield* Deferred.await(listHeld);
      // Writer B marks a second photo, which makes version v+1, and puts its pages; its index put waits.
      indexHold.state.armed = true;

      const writerB = yield* Effect.forkChild(
        publishing.publish(second, capturedOn(24))
      );

      yield* Deferred.await(indexHold.held);
      // A lists B's pages among the stored ones, puts its own pages and index, then waits.
      state.holdAfterIndex = true;
      yield* Deferred.succeed(listRelease, true);
      yield* Deferred.await(indexPutDone);
      // B's index lands after A's, so B's index is the live one.
      yield* Deferred.succeed(indexHold.release, true);
      yield* Fiber.join(writerB);
      const live = (yield* gallery).index.lists.all.pages;

      // A sees version v+1, and its next pass fails at the list.
      state.failList = true;
      yield* Deferred.succeed(resumeAfterIndex, true);
      expect(yield* Effect.flip(Fiber.join(writerA))).toMatchObject({
        _tag: "StorageUnavailable",
        operation: "list",
      });

      const after = yield* gallery;
      expect(after.index.lists.all.pages).toEqual(live);
      expect(after.photos.map((photo) => photo.id).slice(0, 2)).toEqual([
        first,
        second,
      ]);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "a page a writer records for removal is never named again, so a newer writer that restores its bytes survives the removal and a failed retry",
  () => {
    const held = Deferred.makeUnsafe<true>();
    const release = Deferred.makeUnsafe<true>();
    const state = { failList: false, holdRemove: false };

    const { layer, publicBlobs } = harness({
      ...noHooks,
      list: (prefix) =>
        Effect.suspend(() => {
          if (prefix !== PAGES_PREFIX || !state.failList) {
            return Effect.void;
          }

          state.failList = false;

          return injected("list");
        }),
      remove: (keys) =>
        Effect.suspend(() => {
          if (!state.holdRemove || !keys[0]?.startsWith(PAGES_PREFIX)) {
            return Effect.void;
          }

          state.holdRemove = false;

          return Deferred.succeed(held, true).pipe(
            Effect.andThen(Deferred.await(release))
          );
        }),
    });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const shown = yield* publishCaptured([1, 2, 3]);
      const [first] = shown;

      if (first === undefined) {
        return yield* Effect.die(new Error("no photo was published"));
      }

      const original = yield* gallery;

      // Writer A changes the first photo's alt, puts its page and index, records the old first page for removal, and waits before it removes it.
      state.holdRemove = true;

      const writerA = yield* Effect.forkChild(
        publishing.publish(first, { ...capturedOn(20), alt: "Changed" })
      );

      yield* Deferred.await(held);
      // Writer B restores the first photo's details, so its first page holds the old page's photos again.
      yield* publishing.publish(first, capturedOn(20));
      const restored = yield* gallery;
      expect(restored.photos).toEqual(original.photos);
      // A still waits to delete the old page, so B must have named another key.
      expect(restored.index.lists.all.pages[0]).not.toBe(
        original.index.lists.all.pages[0]
      );

      // A removes the old page, sees B's version, and its next pass fails at the list. B overtook it, so it cleans up again and answers with B's details.
      state.failList = true;
      yield* Deferred.succeed(release, true);
      expect((yield* Fiber.join(writerA)).details).toEqual(capturedOn(20));
      expect(state.failList).toBe(false);

      const after = yield* gallery;
      expect(after.index.lists.all.pages).toEqual(
        restored.index.lists.all.pages
      );
      expect(after.photos).toEqual(original.photos);
      yield* expectGalleryMatchesD1(publicBlobs.objects);

      return yield* Effect.void;
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "a page recorded for removal whose removal failed is removed by the next gallery write",
  () => {
    const state = { failRemove: false };

    const { layer, publicBlobs } = harness({
      ...noHooks,
      remove: (keys) =>
        Effect.suspend(() => {
          if (!state.failRemove || !keys[0]?.startsWith(PAGES_PREFIX)) {
            return Effect.void;
          }

          state.failRemove = false;

          return injected("remove");
        }),
    });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const shown = yield* publishCaptured([1, 2, 3]);
      const { photoId } = yield* draft(4);

      state.failRemove = true;
      expect(
        yield* Effect.flip(publishing.publish(photoId, capturedOn(25)))
      ).toMatchObject({ _tag: "StorageUnavailable", operation: "remove" });
      expect(yield* listedIds).toEqual([photoId, ...shown]);

      yield* publishing.unpublish(photoId);
      expect(yield* listedIds).toEqual(shown);
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "an unpublish that overlaps a publish of the same photo ends with the photo unlisted and every page matching D1",
  () => {
    const hold = holdNextIndexPut();
    const { layer, publicBlobs } = harness({ ...noHooks, before: hold.before });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const shown = yield* publishCaptured([1, 2, 3]);
      const pagesBefore = (yield* gallery).index.lists.all.pages;
      const { photoId } = yield* draft(4);

      // The publish lists the photo first, so every page it puts is new; its index put waits.
      hold.state.armed = true;

      const publisher = yield* Effect.forkChild(
        publishing.publish(photoId, capturedOn(25))
      );

      yield* Deferred.await(hold.held);
      // The unpublish keeps the pages from before and removes the publish's new ones.
      expect((yield* publishing.unpublish(photoId))._tag).toBe("Draft");
      yield* Deferred.succeed(hold.release, true);
      yield* Fiber.join(publisher);

      expect(yield* tagOf(photoId)).toBe("Draft");
      expect(yield* listedIds).toEqual(shown);
      expect((yield* gallery).index.lists.all.pages).toEqual(pagesBefore);
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "when the pages land and the index put fails, the old index still reads in full, and publishing again lists the photo",
  () => {
    let failNextIndex = false;

    const { layer, publicBlobs } = harness({
      ...noHooks,
      before: (key) =>
        Effect.suspend(() => {
          if (key !== INDEX_KEY || !failNextIndex) {
            return Effect.void;
          }

          failNextIndex = false;

          return injected("put");
        }),
    });

    return Effect.gen(function* run() {
      const publishing = yield* Publishing;
      const shown = yield* publishCaptured([1, 2, 3]);
      const { photoId } = yield* draft(4);

      failNextIndex = true;
      expect(
        yield* Effect.flip(publishing.publish(photoId, capturedOn(25)))
      ).toMatchObject({ _tag: "StorageUnavailable", operation: "put" });
      expect(yield* listedIds).toEqual(shown);

      yield* publishing.publish(photoId, capturedOn(25));
      expect(yield* listedIds).toEqual([photoId, ...shown]);
      yield* expectGalleryMatchesD1(publicBlobs.objects);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "a draft reopened with its earlier sizes while they are being removed keeps every object and publishes",
  () => {
    const { layer, privateBlobs } = harness();

    return Effect.gen(function* run() {
      const photos = yield* Photos;
      const publishing = yield* Publishing;
      const first = yield* draft(1);
      const { photoId } = first;

      const other = yield* declare({
        ...first.bodies,
        w480: webp("VP8L", ...EDGES.w480),
      });

      const finalizeAs = ({ bodies, manifest }: typeof first) =>
        Effect.gen(function* finalizeManifest() {
          const view = yield* photos.begin(manifest);

          for (const kind of view._tag === "Uploading" ? view.missing : []) {
            yield* photos.store({
              body: Stream.make(bodies[kind]),
              contentLength: bodies[kind].length,
              kind,
              photoId,
            });
          }

          return yield* photos.finalize(photoId);
        });

      // The remove after the list is the one of superseded objects; the one before it clears staging.
      privateBlobs.faults.beforeNext(
        "list",
        Effect.sync(() => {
          privateBlobs.faults.beforeNext(
            "remove",
            finalizeAs(first).pipe(Effect.asVoid, Effect.orDie)
          );
        })
      );
      yield* finalizeAs(other);

      expect(yield* photos.finalize(photoId)).toMatchObject({
        _tag: "Draft",
        manifest: first.manifest,
      });
      expect(photoKeys(privateBlobs.objects)).toHaveLength(variantKinds.length);
      expect(yield* publishing.publish(photoId, {})).toMatchObject({
        _tag: "Published",
        manifest: first.manifest,
      });
    }).pipe(Effect.provide(layer));
  }
);
