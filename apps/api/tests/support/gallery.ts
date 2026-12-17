import { Effect, Layer, Schema, Stream } from "effect";
import { Digest } from "effect/crypto";
import { SqlClient } from "effect/sql";

import { Albums } from "../../src/photos/albums.ts";
import { makeMemoryBlobs } from "../../src/photos/blobs-memory.ts";
import type { BlobBody, BlobKey } from "../../src/photos/blobs.ts";
import { Sha256, variantKinds } from "../../src/photos/domain.ts";
import {
  GalleryIndex,
  GalleryPage,
  GalleryPageSize,
} from "../../src/photos/gallery-manifest.ts";
import type { GalleryListKey } from "../../src/photos/gallery-manifest.ts";
import { Photos } from "../../src/photos/photos.ts";
import { PublicGallery } from "../../src/photos/public-gallery.ts";
import { Publishing } from "../../src/photos/publishing.ts";
import { Tags } from "../../src/photos/tags.ts";
import { declare, validBodies } from "./fixture.ts";
import { migratedSqlite } from "./sqlite.ts";
import { testUploadUrls } from "./upload-urls.ts";

/** The service layers over in-memory buckets and SQLite, and the helpers that read the public gallery as a visitor does. */

/** Small, so a few photos fill several pages. */
export const PAGE_SIZE = 2;
export const INDEX_KEY = "v2/index.json";
const PAGE_FILE = /\/page-(?<number>\d+)-(?<sha256>[0-9a-f]{64})\.json$/u;

export const harness = () => {
  const publicBlobs = makeMemoryBlobs();

  const layer = Layer.mergeAll(
    Photos.layer,
    Publishing.layer,
    Tags.layer,
    Albums.layer,
    PublicGallery.layer
  ).pipe(
    Layer.provideMerge(makeMemoryBlobs().layer),
    Layer.provideMerge(publicBlobs.publicLayer),
    Layer.provideMerge(testUploadUrls),
    Layer.provideMerge(migratedSqlite),
    Layer.provideMerge(Digest.layerWebCrypto),
    Layer.provideMerge(Layer.succeed(GalleryPageSize, PAGE_SIZE))
  );

  return { layer, publicBlobs };
};

/** A draft of a distinct photo per seed. */
export const draft = (seed: number) =>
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

    return declared.photoId;
  });

/** A published photo per seed, captured on day `seed` of October so the gallery orders them newest seed first. */
export const published = (seed: number) =>
  Effect.gen(function* makePublished() {
    const photoId = yield* draft(seed);
    yield* Publishing.use((publishing) =>
      publishing.publish(photoId, {
        capturedAt: `2026-10-${String(seed).padStart(2, "0")}T09:00:00`,
      })
    );

    return photoId;
  });

const textOf = ({ body }: BlobBody) =>
  Stream.runCollect(body).pipe(
    Effect.map((chunks) =>
      new TextDecoder().decode(
        Uint8Array.from(chunks.flatMap((chunk) => [...chunk]))
      )
    )
  );

export const readIndex = Effect.gen(function* readIndex() {
  const reader = yield* PublicGallery;

  return yield* Schema.decodeUnknownEffect(Schema.fromJsonString(GalleryIndex))(
    yield* textOf(yield* reader.index)
  );
});

/** The IDs a list's pages hold, in page order, read as a visitor reads them. */
export const listedIn = (list: GalleryListKey) =>
  Effect.gen(function* readList() {
    const reader = yield* PublicGallery;
    const index = yield* readIndex;
    const found = index.lists[list];

    if (found === undefined) {
      return null;
    }

    const ids: string[] = [];

    for (const path of found.pages) {
      const { number, sha256 } = PAGE_FILE.exec(path)?.groups ?? {};

      const body = yield* reader.page(
        list,
        Number(number),
        Sha256.make(sha256 ?? "")
      );

      if (body === null) {
        return yield* Effect.die(new Error(`${path} is missing`));
      }

      const page = yield* Schema.decodeUnknownEffect(
        Schema.fromJsonString(GalleryPage)
      )(yield* textOf(body));

      ids.push(...page.photos.map((photo) => photo.id));
    }

    return ids;
  });

/** Every public object, with its bytes as text, by key. */
export const snapshot = (
  objects: ReadonlyMap<BlobKey, { readonly bytes: Uint8Array }>
): ReadonlyMap<string, string> =>
  new Map(
    [...objects].map(([key, { bytes }]) => [
      key,
      new TextDecoder().decode(bytes),
    ])
  );

export const galleryVersion = SqlClient.SqlClient.use(
  (sql) =>
    sql<{ readonly version: number }>`SELECT version FROM gallery WHERE id = 1`
).pipe(Effect.map(([row]) => row?.version));
