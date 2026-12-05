import { expect, it } from "@effect/vitest";
import { Effect, Layer, Schema, Stream } from "effect";
import { Digest } from "effect/crypto";
import { SqlClient } from "effect/sql";

import { makeMemoryBlobs } from "../src/photos/blobs-memory.ts";
import type { BlobBody, BlobKey } from "../src/photos/blobs.ts";
import { PhotoId, Sha256, TagId, variantKinds } from "../src/photos/domain.ts";
import {
  GalleryIndex,
  GalleryPage,
  GalleryPageSize,
  tagListKey,
} from "../src/photos/gallery-manifest.ts";
import type { GalleryListKey } from "../src/photos/gallery-manifest.ts";
import { Photos } from "../src/photos/photos.ts";
import { PublicGallery } from "../src/photos/public-gallery.ts";
import { Publishing } from "../src/photos/publishing.ts";
import { Tags } from "../src/photos/tags.ts";
import { declare, validBodies } from "./support/fixture.ts";
import { migratedSqlite } from "./support/sqlite.ts";
import { testUploadUrls } from "./support/upload-urls.ts";

/** Small, so a few photos fill several pages. */
const PAGE_SIZE = 2;
const INDEX_KEY = "v2/index.json";
const PAGE_FILE = /\/page-(?<number>\d+)-(?<sha256>[0-9a-f]{64})\.json$/u;

const harness = () => {
  const publicBlobs = makeMemoryBlobs();
  const layer = Layer.mergeAll(
    Photos.layer,
    Publishing.layer,
    Tags.layer,
    PublicGallery.layer
  ).pipe(
    Layer.provideMerge(makeMemoryBlobs().layer),
    Layer.provideMerge(publicBlobs.publicLayer),
    Layer.provideMerge(testUploadUrls),
    Layer.provideMerge(migratedSqlite()),
    Layer.provideMerge(Digest.layerWebCrypto),
    Layer.provideMerge(Layer.succeed(GalleryPageSize, PAGE_SIZE))
  );
  return { layer, publicBlobs };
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
    return declared.photoId;
  });

/** A published photo per seed, captured on day `seed` of October so the gallery orders them newest seed first. */
const published = (seed: number) =>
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

const readIndex = Effect.gen(function* readIndex() {
  const reader = yield* PublicGallery;
  return Schema.decodeUnknownSync(Schema.fromJsonString(GalleryIndex))(
    yield* textOf(yield* reader.index)
  );
});

/** The IDs a list's pages hold, in page order, read as a visitor reads them. */
const listedIn = (list: GalleryListKey) =>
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
      const page = Schema.decodeUnknownSync(Schema.fromJsonString(GalleryPage))(
        yield* textOf(body)
      );
      ids.push(...page.photos.map((photo) => photo.id));
    }
    return ids;
  });

/** Every public object, with its bytes as text, by key. */
const snapshot = (
  objects: ReadonlyMap<BlobKey, { readonly bytes: Uint8Array }>
): ReadonlyMap<string, string> =>
  new Map(
    [...objects].map(([key, { bytes }]) => [
      key,
      new TextDecoder().decode(bytes),
    ])
  );

const galleryVersion = SqlClient.SqlClient.use(
  (sql) =>
    sql<{ readonly version: number }>`SELECT version FROM gallery WHERE id = 1`
).pipe(Effect.map(([row]) => row?.version));

const tagKeys = (index: typeof GalleryIndex.Type) =>
  Object.keys(index.lists).filter((key) => key !== "all");

it.effect(
  "makes one tag per label, whatever its case and spacing, and lists tags by label",
  () =>
    Effect.gen(function* run() {
      const tags = yield* Tags;
      const street = yield* tags.create("  Street \t Photos ");
      const again = yield* tags.create("street photos");
      const film = yield* tags.create("Film");

      expect(street.label).toBe("Street Photos");
      expect(again).toEqual(street);
      expect(yield* tags.list).toEqual({ tags: [film, street] });
    }).pipe(Effect.provide(harness().layer))
);

it.effect(
  "sets a photo's tags, removes one, and refuses an unknown tag or photo",
  () =>
    Effect.gen(function* run() {
      const tags = yield* Tags;
      const photoId = yield* draft(1);
      const sea = yield* tags.create("sea");
      const fog = yield* tags.create("fog");

      expect(yield* tags.set(photoId, [sea.id, fog.id, sea.id])).toEqual({
        photoId,
        tags: [fog, sea],
      });
      expect(yield* tags.set(photoId, [sea.id, fog.id])).toEqual({
        photoId,
        tags: [fog, sea],
      });
      expect(yield* tags.remove(photoId, fog.id)).toEqual({
        photoId,
        tags: [sea],
      });
      expect(yield* tags.remove(photoId, fog.id)).toEqual({
        photoId,
        tags: [sea],
      });
      expect(yield* tags.set(photoId, [])).toEqual({ photoId, tags: [] });

      const unknownTag = yield* Effect.flip(
        tags.set(photoId, [sea.id, TagId.make(999)])
      );
      expect(unknownTag).toMatchObject({ _tag: "TagNotFound", tagIds: [999] });
      expect((yield* tags.ofPhoto(photoId)).tags).toEqual([]);

      const missing = PhotoId.make("f".repeat(64));
      const unknownPhoto = yield* Effect.flip(tags.set(missing, [sea.id]));
      expect(unknownPhoto).toMatchObject({ _tag: "PhotoNotFound" });
    }).pipe(Effect.provide(harness().layer))
);

it.effect(
  "tagging a draft rewrites nothing public, and its tags are in no list or count",
  () => {
    const { layer, publicBlobs } = harness();
    return Effect.gen(function* run() {
      const tags = yield* Tags;
      const shown = yield* published(1);
      const hidden = yield* draft(2);
      const sea = yield* tags.create("sea");
      const fog = yield* tags.create("fog");
      yield* tags.set(shown, [sea.id]);
      const before = snapshot(publicBlobs.objects);
      const version = yield* galleryVersion;

      yield* tags.set(hidden, [sea.id, fog.id]);
      yield* tags.remove(hidden, fog.id);

      expect(snapshot(publicBlobs.objects)).toEqual(before);
      expect(yield* galleryVersion).toBe(version);
      const index = yield* readIndex;
      expect(tagKeys(index)).toEqual([tagListKey(sea.id)]);
      expect(index.lists[tagListKey(sea.id)]?.photoCount).toBe(1);
      expect(yield* listedIn(tagListKey(sea.id))).toEqual([shown]);
      expect(yield* listedIn("all")).toEqual([shown]);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "tagging a published photo rewrites its tag list and the index; losing the last photo removes the list and its pages",
  () => {
    const { layer, publicBlobs } = harness();
    return Effect.gen(function* run() {
      const tags = yield* Tags;
      const photoId = yield* published(1);
      const sea = yield* tags.create("Sea");
      const indexBefore = snapshot(publicBlobs.objects).get(INDEX_KEY);

      yield* tags.set(photoId, [sea.id]);

      const index = yield* readIndex;
      expect(snapshot(publicBlobs.objects).get(INDEX_KEY)).not.toBe(
        indexBefore
      );
      expect(index.lists[tagListKey(sea.id)]).toMatchObject({
        label: "Sea",
        pageCount: 1,
        photoCount: 1,
      });
      expect(yield* listedIn(tagListKey(sea.id))).toEqual([photoId]);

      yield* tags.remove(photoId, sea.id);

      expect(tagKeys(yield* readIndex)).toEqual([]);
      expect(
        [...publicBlobs.objects.keys()].filter((key) =>
          key.startsWith("v2/tags/")
        )
      ).toEqual([]);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "a tag's list holds only its published photos, in the gallery's order and page size; unpublishing takes a photo out",
  () => {
    const { layer, publicBlobs } = harness();
    return Effect.gen(function* run() {
      const tags = yield* Tags;
      const publishing = yield* Publishing;
      const sea = yield* tags.create("sea");
      const ids = yield* Effect.forEach([1, 2, 3, 4], published);
      const [first, second, third, fourth] = ids;
      if (
        first === undefined ||
        second === undefined ||
        third === undefined ||
        fourth === undefined
      ) {
        return yield* Effect.die(new Error("four photos"));
      }
      const draftId = yield* draft(5);
      for (const photoId of [first, third, fourth, draftId]) {
        yield* tags.set(photoId, [sea.id]);
      }

      const list = tagListKey(sea.id);
      expect(yield* listedIn(list)).toEqual([fourth, third, first]);
      expect((yield* readIndex).lists[list]).toMatchObject({
        pageCount: 2,
        pageSize: PAGE_SIZE,
        photoCount: 3,
      });

      yield* publishing.unpublish(fourth);
      yield* publishing.publish(draftId, { capturedAt: "2026-10-05T09:00:00" });

      expect(yield* listedIn(list)).toEqual([draftId, third, first]);
      const listed = new Set<string>(
        Object.values((yield* readIndex).lists).flatMap((entry) => entry.pages)
      );
      const stored = [...publicBlobs.objects.keys()].filter(
        (key) => key.startsWith("v2/") && key !== "v2/index.json"
      );
      expect(stored.toSorted()).toEqual([...listed].toSorted());
    }).pipe(Effect.provide(layer));
  }
);
