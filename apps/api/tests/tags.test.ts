import { expect, it } from "@effect/vitest";
import { Effect } from "effect";
import { SqlClient, Statement } from "effect/sql";

import { PhotoId, TagId } from "../src/photos/domain.ts";
import { tagListKey } from "../src/photos/gallery-manifest.ts";
import type { GalleryIndex } from "../src/photos/gallery-manifest.ts";
import { Publishing } from "../src/photos/publishing.ts";
import { Tags } from "../src/photos/tags.ts";
import {
  draft,
  galleryVersion,
  harness,
  INDEX_KEY,
  listedIn,
  PAGE_SIZE,
  published,
  readIndex,
  snapshot,
} from "./support/gallery.ts";

const tagKeys = (index: typeof GalleryIndex.Type) =>
  Object.keys(index.lists).filter((key) => key !== "all");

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

it.effect("two overlapping sets leave exactly one of the two lists", () =>
  Effect.gen(function* run() {
    const tags = yield* Tags;
    const photoId = yield* draft(1);
    const fog = yield* tags.create("fog");
    const sea = yield* tags.create("sea");
    const sun = yield* tags.create("sun");

    // Each statement waits a turn before it runs, so the two calls go in step.
    yield* Effect.all(
      [tags.set(photoId, [fog.id, sea.id]), tags.set(photoId, [sun.id])],
      { concurrency: 2 }
    ).pipe(
      Effect.provideService(Statement.CurrentTransformer, (statement) =>
        Effect.as(Effect.yieldNow, statement)
      )
    );

    expect([[fog, sea], [sun]]).toContainEqual(
      (yield* tags.ofPhoto(photoId)).tags
    );
  }).pipe(Effect.provide(harness().layer))
);

it.effect("a set that fails part way keeps the photo's earlier tags", () =>
  Effect.gen(function* run() {
    const tags = yield* Tags;
    const sql = yield* SqlClient.SqlClient;
    const photoId = yield* draft(1);
    const fog = yield* tags.create("fog");
    const sea = yield* tags.create("sea");
    yield* tags.set(photoId, [fog.id]);

    yield* sql.unsafe(
      "CREATE TRIGGER refuse_tag BEFORE INSERT ON photo_tag BEGIN SELECT RAISE(ABORT, 'injected'); END"
    );
    expect(yield* Effect.flip(tags.set(photoId, [sea.id]))).toMatchObject({
      _tag: "StorageUnavailable",
      operation: "tags.set",
    });
    expect((yield* tags.ofPhoto(photoId)).tags).toEqual([fog]);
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

      return yield* Effect.void;
    }).pipe(Effect.provide(layer));
  }
);
