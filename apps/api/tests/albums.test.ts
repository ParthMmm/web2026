import { expect, it } from "@effect/vitest";
import { Effect } from "effect";
import { SqlClient, Statement } from "effect/sql";

import { Albums } from "../src/photos/albums.ts";
import { ALBUM_PHOTO_LIMIT, AlbumId, PhotoId } from "../src/photos/domain.ts";
import { albumListKey } from "../src/photos/gallery-manifest.ts";
import type { GalleryIndex } from "../src/photos/gallery-manifest.ts";
import { Publishing } from "../src/photos/publishing.ts";
import {
  draft,
  galleryVersion,
  harness,
  listedIn,
  PAGE_SIZE,
  published,
  readIndex,
  snapshot,
} from "./support/gallery.ts";

const albumKeys = (index: typeof GalleryIndex.Type) =>
  Object.keys(index.lists).filter((key) => key.startsWith("albums/"));

it.effect(
  "makes one album per title, whatever its case and spacing, lists albums by title, and renames one",
  () =>
    Effect.gen(function* run() {
      const albums = yield* Albums;
      const trip = yield* albums.create("  Lisbon \t Trip ");
      const again = yield* albums.create("lisbon trip");
      const fog = yield* albums.create("Fog");

      expect(trip).toMatchObject({ photoCount: 0, title: "Lisbon Trip" });
      expect(again).toEqual(trip);
      expect(yield* albums.list).toEqual({ albums: [fog, trip] });

      const renamed = yield* albums.rename(trip.id, "Porto");
      expect(renamed).toEqual({ ...trip, title: "Porto" });
      expect(yield* albums.rename(trip.id, "PORTO")).toMatchObject({
        title: "PORTO",
      });
      const taken = yield* Effect.flip(albums.rename(trip.id, "fog"));
      expect(taken).toMatchObject({ _tag: "AlbumTitleTaken", albumId: fog.id });

      yield* albums.remove(fog.id);
      yield* albums.remove(fog.id);
      expect((yield* albums.list).albums.map(({ id }) => id)).toEqual([
        trip.id,
      ]);
      const gone = yield* Effect.flip(albums.get(fog.id));
      expect(gone).toMatchObject({ _tag: "AlbumNotFound" });
    }).pipe(Effect.provide(harness().layer))
);

it.effect(
  "adds photos last, refuses a photo twice, removes one and closes the gap, and keeps an order across reads",
  () =>
    Effect.gen(function* run() {
      const albums = yield* Albums;
      const album = yield* albums.create("Walks");
      const [a, b, c, d] = yield* Effect.forEach([1, 2, 3, 4], draft);

      if (
        a === undefined ||
        b === undefined ||
        c === undefined ||
        d === undefined
      ) {
        return yield* Effect.die(new Error("four photos"));
      }

      for (const photoId of [a, b, c, d]) {
        yield* albums.add(album.id, photoId);
      }

      expect((yield* albums.get(album.id)).photoIds).toEqual([a, b, c, d]);

      const twice = yield* Effect.flip(albums.add(album.id, b));
      expect(twice).toMatchObject({
        _tag: "AlbumPhotoAlreadyMember",
        photoId: b,
      });
      expect((yield* albums.get(album.id)).photoIds).toEqual([a, b, c, d]);

      expect((yield* albums.order(album.id, [d, b, a, c])).photoIds).toEqual([
        d,
        b,
        a,
        c,
      ]);

      for (const _ of [1, 2, 3]) {
        expect((yield* albums.get(album.id)).photoIds).toEqual([d, b, a, c]);
      }

      expect((yield* albums.drop(album.id, b)).photoIds).toEqual([d, a, c]);
      expect((yield* albums.drop(album.id, b)).photoIds).toEqual([d, a, c]);
      const [listed] = (yield* albums.list).albums;
      expect(listed?.photoCount).toBe(3);

      // A photo added after a removal goes after the rest, never into the gap.
      expect((yield* albums.add(album.id, b)).photoIds).toEqual([d, a, c, b]);
      expect((yield* albums.order(album.id, [b, c, a, d])).photoIds).toEqual([
        b,
        c,
        a,
        d,
      ]);

      return yield* Effect.void;
    }).pipe(Effect.provide(harness().layer))
);

it.effect(
  "removing a middle photo from a reversed album keeps the others in their order",
  () =>
    Effect.gen(function* run() {
      const albums = yield* Albums;
      const album = yield* albums.create("Walks");
      /* Members added in ID order, then reversed: each moves before the ones
         added ahead of it, so a renumber that reads its own writes ties two of
         them and the lower ID wins the tie. */
      const ids = (yield* Effect.forEach([1, 2, 3, 4, 5, 6], draft)).toSorted();

      for (const photoId of ids) {
        yield* albums.add(album.id, photoId);
      }

      const reversed = ids.toReversed();
      yield* albums.order(album.id, reversed);

      const middle = reversed.at(2);

      if (middle === undefined) {
        return yield* Effect.die(new Error("six photos"));
      }

      const rest = reversed.filter((photoId) => photoId !== middle);
      expect((yield* albums.drop(album.id, middle)).photoIds).toEqual(rest);
      expect((yield* albums.get(album.id)).photoIds).toEqual(rest);
      expect((yield* albums.add(album.id, middle)).photoIds).toEqual([
        ...rest,
        middle,
      ]);

      return yield* Effect.void;
    }).pipe(Effect.provide(harness().layer))
);

it.effect(
  "refuses an order that names a photo twice, leaves one out, or names one the album lacks, and changes nothing",
  () =>
    Effect.gen(function* run() {
      const albums = yield* Albums;
      const album = yield* albums.create("Walks");
      const [a, b, outsider] = yield* Effect.forEach([1, 2, 3], draft);

      if (a === undefined || b === undefined || outsider === undefined) {
        return yield* Effect.die(new Error("three photos"));
      }

      yield* albums.add(album.id, a);
      yield* albums.add(album.id, b);

      const duplicated = yield* Effect.flip(albums.order(album.id, [b, a, b]));
      expect(duplicated).toMatchObject({
        _tag: "AlbumOrderMismatch",
        duplicate: [b],
        extra: [],
        missing: [],
      });
      const short = yield* Effect.flip(albums.order(album.id, [b]));
      expect(short).toMatchObject({ duplicate: [], extra: [], missing: [a] });

      const extra = yield* Effect.flip(
        albums.order(album.id, [b, a, outsider])
      );

      expect(extra).toMatchObject({
        duplicate: [],
        extra: [outsider],
        missing: [],
      });
      expect((yield* albums.get(album.id)).photoIds).toEqual([a, b]);

      return yield* Effect.void;
    }).pipe(Effect.provide(harness().layer))
);

it.effect("refuses an unknown album or photo", () =>
  Effect.gen(function* run() {
    const albums = yield* Albums;
    const album = yield* albums.create("Walks");
    const photoId = yield* draft(1);
    const missingAlbum = AlbumId.make(999);
    const missingPhoto = PhotoId.make("f".repeat(64));

    const calls: Effect.Effect<void, { readonly _tag: string }>[] = [
      Effect.asVoid(albums.get(missingAlbum)),
      Effect.asVoid(albums.rename(missingAlbum, "x")),
      Effect.asVoid(albums.add(missingAlbum, photoId)),
      Effect.asVoid(albums.drop(missingAlbum, photoId)),
      Effect.asVoid(albums.order(missingAlbum, [])),
    ];

    for (const call of calls) {
      expect(yield* Effect.flip(call)).toMatchObject({
        _tag: "AlbumNotFound",
      });
    }

    expect(
      yield* Effect.flip(albums.add(album.id, missingPhoto))
    ).toMatchObject({ _tag: "PhotoNotFound" });
  }).pipe(Effect.provide(harness().layer))
);

it.effect(
  "an album of drafts rewrites nothing public and is absent from the index; changing a draft member of a public album rewrites nothing either",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const albums = yield* Albums;
      const shown = yield* published(1);
      const [hidden, other] = yield* Effect.forEach([2, 3], draft);

      if (hidden === undefined || other === undefined) {
        return yield* Effect.die(new Error("two drafts"));
      }

      const secret = yield* albums.create("Secret");
      const open = yield* albums.create("Open");
      yield* albums.add(open.id, shown);
      const before = snapshot(publicBlobs.objects);
      const version = yield* galleryVersion;
      // A gallery write puts the index even when its bytes match, so a put means a write.
      let puts = 0;
      publicBlobs.faults.beforeNext(
        "put",
        Effect.sync(() => {
          puts += 1;
        })
      );

      yield* albums.add(secret.id, hidden);
      yield* albums.add(secret.id, other);
      yield* albums.order(secret.id, [other, hidden]);
      yield* albums.rename(secret.id, "Still secret");
      yield* albums.add(open.id, hidden);
      yield* albums.drop(open.id, hidden);
      yield* albums.remove(secret.id);

      expect(puts).toBe(0);
      expect(snapshot(publicBlobs.objects)).toEqual(before);
      expect(yield* galleryVersion).toBe(version);
      const index = yield* readIndex;
      expect(albumKeys(index)).toEqual([albumListKey(open.id)]);
      expect(index.lists[albumListKey(open.id)]?.photoCount).toBe(1);
      expect(JSON.stringify(index)).not.toContain(hidden);
      expect(JSON.stringify(index)).not.toContain("secret");

      return yield* Effect.void;
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "an album's list holds only its published photos in album order and page size, with its title and first photo as cover; publishing and unpublishing a member move it in and out",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const albums = yield* Albums;
      const publishing = yield* Publishing;
      const [a, b, c] = yield* Effect.forEach([1, 2, 3], published);
      const late = yield* draft(4);

      if (a === undefined || b === undefined || c === undefined) {
        return yield* Effect.die(new Error("three photos"));
      }

      const album = yield* albums.create("Coast");

      // Oldest first: the gallery's own order would be newest first.
      for (const photoId of [a, late, b, c]) {
        yield* albums.add(album.id, photoId);
      }

      const list = albumListKey(album.id);

      expect(yield* listedIn(list)).toEqual([a, b, c]);
      const entry = (yield* readIndex).lists[list];
      expect(entry).toMatchObject({
        pageCount: 2,
        pageSize: PAGE_SIZE,
        photoCount: 3,
        title: "Coast",
      });
      expect(entry?.cover.path).toContain(`photos/${a}/w480-`);

      yield* albums.order(album.id, [c, late, a, b]);
      expect(yield* listedIn(list)).toEqual([c, a, b]);
      expect((yield* readIndex).lists[list]?.cover.path).toContain(
        `photos/${c}/`
      );

      yield* publishing.publish(late, { capturedAt: "2026-10-04T09:00:00" });
      expect(yield* listedIn(list)).toEqual([c, late, a, b]);
      yield* publishing.unpublish(c);
      expect(yield* listedIn(list)).toEqual([late, a, b]);

      yield* albums.rename(album.id, "Shore");
      expect((yield* readIndex).lists[list]?.title).toBe("Shore");

      yield* albums.drop(album.id, a);
      expect(yield* listedIn(list)).toEqual([late, b]);

      const listed = new Set<string>(
        Object.values((yield* readIndex).lists).flatMap((item) => item.pages)
      );

      const stored = [...publicBlobs.objects.keys()].filter(
        (key) => key.startsWith("v2/") && key !== "v2/index.json"
      );

      expect(stored.toSorted()).toEqual([...listed].toSorted());

      yield* albums.remove(album.id);
      expect(albumKeys(yield* readIndex)).toEqual([]);
      expect(
        [...publicBlobs.objects.keys()].filter((key) =>
          key.startsWith("v2/albums/")
        )
      ).toEqual([]);

      return yield* Effect.void;
    }).pipe(Effect.provide(layer));
  }
);

interface RetryCase {
  readonly name: string;
  /** The error a repeat of the change answers, when it answers one. */
  readonly repeatAnswers?: "AlbumPhotoAlreadyMember";
  /** The change to make, with the album and its two Published members. */
  readonly change: (
    albumId: AlbumId,
    a: PhotoId,
    b: PhotoId
  ) => Effect.Effect<void, { readonly _tag: string }, Albums>;
  /** The album's public list after the change, or null when the album leaves the gallery. */
  readonly expected: (a: PhotoId, b: PhotoId) => readonly PhotoId[] | null;
  readonly title: string;
  /** Whether the album starts with `b` as a member. */
  readonly withB: boolean;
}

const retryCases: readonly RetryCase[] = [
  {
    change: (albumId, _a, b) =>
      Albums.use((albums) => Effect.asVoid(albums.add(albumId, b))),
    expected: (a, b) => [a, b],
    name: "add",
    repeatAnswers: "AlbumPhotoAlreadyMember",
    title: "Coast",
    withB: false,
  },
  {
    change: (albumId, _a, b) =>
      Albums.use((albums) => Effect.asVoid(albums.drop(albumId, b))),
    expected: (a) => [a],
    name: "drop",
    title: "Coast",
    withB: true,
  },
  {
    change: (albumId) => Albums.use((albums) => albums.remove(albumId)),
    expected: () => null,
    name: "remove",
    title: "Coast",
    withB: true,
  },
  {
    change: (albumId) =>
      Albums.use((albums) => Effect.asVoid(albums.rename(albumId, "Shore"))),
    expected: (a, b) => [a, b],
    name: "rename",
    title: "Shore",
    withB: true,
  },
  {
    change: (albumId, a, b) =>
      Albums.use((albums) => Effect.asVoid(albums.order(albumId, [b, a]))),
    expected: (a, b) => [b, a],
    name: "order",
    title: "Coast",
    withB: true,
  },
];

for (const retry of retryCases) {
  it.effect(
    `${retry.name} sent again after its gallery write failed rewrites the public gallery`,
    () => {
      const { layer, publicBlobs } = harness();

      return Effect.gen(function* run() {
        const albums = yield* Albums;
        const [a, b] = yield* Effect.forEach([1, 2], published);

        if (a === undefined || b === undefined) {
          return yield* Effect.die(new Error("two photos"));
        }

        const album = yield* albums.create("Coast");
        yield* albums.add(album.id, a);

        if (retry.withB) {
          yield* albums.add(album.id, b);
        }

        const list = albumListKey(album.id);
        const before = snapshot(publicBlobs.objects);

        publicBlobs.faults.failNext("put");
        expect(yield* Effect.flip(retry.change(album.id, a, b))).toMatchObject({
          _tag: "StorageUnavailable",
        });
        expect(snapshot(publicBlobs.objects)).toEqual(before);

        // The retry repeats a change D1 already holds, and answers as any repeat does.
        const again = retry.change(album.id, a, b);

        const repeatTag = yield* Effect.match(again, {
          onFailure: (error) => error._tag,
          onSuccess: () => null,
        });

        expect(repeatTag).toBe(retry.repeatAnswers ?? null);

        const expected = retry.expected(a, b);
        expect(yield* listedIn(list)).toEqual(expected);
        expect((yield* readIndex).lists[list]?.title).toBe(
          expected === null ? undefined : retry.title
        );

        return yield* Effect.void;
      }).pipe(Effect.provide(layer));
    }
  );
}

/** Puts `count` draft photos last in the album straight in SQLite, so a test can fill it fast. */
const fillWithDrafts = (albumId: AlbumId, count: number) =>
  SqlClient.SqlClient.use((sql) =>
    sql`
      WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ${count})
      INSERT INTO photo (photo_id, manifest, created_at, finalized_at)
      SELECT printf('%064x', i), '{}', 0, 0 FROM n`.pipe(
      Effect.andThen(
        sql`
          INSERT INTO album_photo (album_id, photo_id, position)
          SELECT ${albumId}, photo_id,
            (SELECT COALESCE(MAX(position), -1) FROM album_photo WHERE album_id = ${albumId})
              + ROW_NUMBER() OVER (ORDER BY photo_id)
          FROM photo WHERE publication IS NULL AND manifest = '{}'`
      )
    )
  ).pipe(Effect.orDie);

it.effect(
  "the add that fills an album, sent again after its gallery write failed, rewrites the public gallery; a new photo at the limit is refused",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const albums = yield* Albums;
      const [a, b, c] = yield* Effect.forEach([1, 2, 3], published);

      if (a === undefined || b === undefined || c === undefined) {
        return yield* Effect.die(new Error("three photos"));
      }

      const album = yield* albums.create("Coast");
      yield* albums.add(album.id, a);
      yield* fillWithDrafts(album.id, ALBUM_PHOTO_LIMIT - 2);
      const list = albumListKey(album.id);

      publicBlobs.faults.failNext("put");
      expect(yield* Effect.flip(albums.add(album.id, b))).toMatchObject({
        _tag: "StorageUnavailable",
      });
      const [full] = (yield* albums.list).albums;
      expect(full?.photoCount).toBe(ALBUM_PHOTO_LIMIT);
      expect(yield* listedIn(list)).toEqual([a]);

      expect(yield* Effect.flip(albums.add(album.id, b))).toMatchObject({
        _tag: "AlbumPhotoAlreadyMember",
        photoId: b,
      });
      expect(yield* listedIn(list)).toEqual([a, b]);

      expect(yield* Effect.flip(albums.add(album.id, c))).toMatchObject({
        _tag: "AlbumFull",
        limit: ALBUM_PHOTO_LIMIT,
      });
      expect((yield* albums.get(album.id)).photoIds).toHaveLength(
        ALBUM_PHOTO_LIMIT
      );

      return yield* Effect.void;
    }).pipe(Effect.provide(layer));
  }
);

/** Runs `rival` once, after every read `call` makes and just before its first statement with `text`. */
const beforeStatement = <A, E, R>(
  text: string,
  call: Effect.Effect<A, E, R>,
  rival: Effect.Effect<void>
) => {
  let ran = false;

  return call.pipe(
    Effect.provideService(Statement.CurrentTransformer, (statement) => {
      if (ran || !statement.compile()[0].includes(text)) {
        return Effect.succeed(statement);
      }

      ran = true;

      return Effect.as(rival, statement);
    })
  );
};

for (const [name, rivalCall] of [
  [
    "rename",
    (albumId: AlbumId) =>
      Albums.use((albums) => albums.rename(albumId, "Shore")),
  ],
  ["create", () => Albums.use((albums) => albums.create("Shore"))],
] as const) {
  it.effect(
    `a rename that loses its title to a concurrent ${name} answers AlbumTitleTaken and leaves the gallery with the winner`,
    () => {
      const { layer, publicBlobs } = harness();

      return Effect.gen(function* run() {
        const albums = yield* Albums;
        const [a, b] = yield* Effect.forEach([1, 2], published);

        if (a === undefined || b === undefined) {
          return yield* Effect.die(new Error("two photos"));
        }

        const loser = yield* albums.create("Coast");
        const other = yield* albums.create("Walks");
        yield* albums.add(loser.id, a);
        yield* albums.add(other.id, b);

        let winner: AlbumId | undefined;
        let settled: ReadonlyMap<string, string> | undefined;

        const rival = rivalCall(other.id).pipe(
          Effect.tap(({ id }) =>
            Effect.sync(() => {
              winner = id;
              settled = snapshot(publicBlobs.objects);
            })
          ),
          Effect.provideService(Albums, albums),
          Effect.orDie,
          Effect.asVoid
        );

        const refused = yield* Effect.flip(
          beforeStatement(
            "UPDATE album SET",
            albums.rename(loser.id, "SHORE"),
            rival
          )
        );

        expect(refused).toMatchObject({
          _tag: "AlbumTitleTaken",
          albumId: winner,
        });
        expect((yield* albums.get(loser.id)).title).toBe("Coast");
        expect(snapshot(publicBlobs.objects)).toEqual(settled);

        const { lists } = yield* readIndex;
        expect(lists[albumListKey(loser.id)]?.title).toBe("Coast");
        expect(lists[albumListKey(other.id)]?.title).toBe(
          name === "rename" ? "Shore" : "Walks"
        );

        return yield* Effect.void;
      }).pipe(Effect.provide(layer));
    }
  );
}

it.effect(
  "a rename of an album removed meanwhile answers AlbumNotFound and writes no gallery",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const albums = yield* Albums;
      const album = yield* albums.create("Coast");
      yield* albums.add(album.id, yield* published(1));
      let puts = 0;

      // The removal writes the gallery itself; only a put after it is the rename's.
      const rival = albums.remove(album.id).pipe(
        Effect.andThen(
          Effect.sync(() => {
            publicBlobs.faults.beforeNext(
              "put",
              Effect.sync(() => {
                puts += 1;
              })
            );
          })
        ),
        Effect.orDie
      );

      const refused = yield* Effect.flip(
        beforeStatement(
          "UPDATE album SET",
          albums.rename(album.id, "Shore"),
          rival
        )
      );

      expect(refused).toMatchObject({
        _tag: "AlbumNotFound",
        albumId: album.id,
      });
      expect(puts).toBe(0);
      expect(albumKeys(yield* readIndex)).toEqual([]);
    }).pipe(Effect.provide(layer));
  }
);

it.effect(
  "an add that loses the last place to a concurrent add answers AlbumFull and leaves the album at the limit",
  () => {
    const { layer, publicBlobs } = harness();

    return Effect.gen(function* run() {
      const albums = yield* Albums;
      const [a, b] = yield* Effect.forEach([1, 2], published);

      if (a === undefined || b === undefined) {
        return yield* Effect.die(new Error("two photos"));
      }

      const album = yield* albums.create("Coast");
      yield* fillWithDrafts(album.id, ALBUM_PHOTO_LIMIT - 1);
      let settled: ReadonlyMap<string, string> | undefined;

      const rival = albums.add(album.id, a).pipe(
        Effect.andThen(
          Effect.sync(() => {
            settled = snapshot(publicBlobs.objects);
          })
        ),
        Effect.orDie
      );

      const refused = yield* Effect.flip(
        beforeStatement(
          "INSERT INTO album_photo",
          albums.add(album.id, b),
          rival
        )
      );

      expect(refused).toMatchObject({
        _tag: "AlbumFull",
        albumId: album.id,
        limit: ALBUM_PHOTO_LIMIT,
      });
      const [full] = (yield* albums.list).albums;
      expect(full?.photoCount).toBe(ALBUM_PHOTO_LIMIT);
      expect((yield* albums.get(album.id)).photoIds.at(-1)).toBe(a);
      expect(yield* listedIn(albumListKey(album.id))).toEqual([a]);
      expect(snapshot(publicBlobs.objects)).toEqual(settled);

      return yield* Effect.void;
    }).pipe(Effect.provide(layer));
  }
);

/** Each member with its stored position, in album order. */
const storedPositions = (albumId: AlbumId) =>
  SqlClient.SqlClient.use(
    (sql) => sql<{ readonly photoId: string; readonly position: number }>`
      SELECT photo_id AS photoId, position FROM album_photo
      WHERE album_id = ${albumId} ORDER BY position, photo_id`
  ).pipe(
    Effect.map((rows) =>
      rows.map(({ photoId, position }) => [photoId, position])
    ),
    Effect.orDie
  );

interface OrderRace {
  readonly name: string;
  /** The change that lands first, to an album that holds `a`, then `b`. */
  readonly rival: (
    albumId: AlbumId,
    b: PhotoId,
    c: PhotoId
  ) => Effect.Effect<void, { readonly _tag: string }, Albums>;
  /** What the order `[b, a]` then names wrongly. */
  readonly problems: (
    b: PhotoId,
    c: PhotoId
  ) => { readonly extra: PhotoId[]; readonly missing: PhotoId[] };
  readonly expected: (a: PhotoId, b: PhotoId, c: PhotoId) => PhotoId[];
}

const orderRaces: readonly OrderRace[] = [
  {
    expected: (a) => [a],
    name: "drop",
    problems: (b) => ({ extra: [b], missing: [] }),
    rival: (albumId, b) =>
      Albums.use((albums) => Effect.asVoid(albums.drop(albumId, b))),
  },
  {
    expected: (a, b, c) => [a, b, c],
    name: "add",
    problems: (_b, c) => ({ extra: [], missing: [c] }),
    rival: (albumId, _b, c) =>
      Albums.use((albums) => Effect.asVoid(albums.add(albumId, c))),
  },
  {
    expected: (a, _b, c) => [a, c],
    name: "drop and add",
    problems: (b, c) => ({ extra: [b], missing: [c] }),
    rival: (albumId, b, c) =>
      Albums.use((albums) =>
        albums
          .drop(albumId, b)
          .pipe(Effect.andThen(albums.add(albumId, c)), Effect.asVoid)
      ),
  },
];

for (const race of orderRaces) {
  it.effect(
    `an order that loses to a concurrent ${race.name} answers AlbumOrderMismatch and moves nothing`,
    () => {
      const { layer, publicBlobs } = harness();

      return Effect.gen(function* run() {
        const albums = yield* Albums;
        const [a, b, c] = yield* Effect.forEach([1, 2, 3], published);

        if (a === undefined || b === undefined || c === undefined) {
          return yield* Effect.die(new Error("three photos"));
        }

        const album = yield* albums.create("Coast");
        yield* albums.add(album.id, a);
        yield* albums.add(album.id, b);
        let settled: ReadonlyMap<string, string> | undefined;

        const rival = race.rival(album.id, b, c).pipe(
          Effect.andThen(
            Effect.sync(() => {
              settled = snapshot(publicBlobs.objects);
            })
          ),
          Effect.provideService(Albums, albums),
          Effect.orDie
        );

        const answer = yield* Effect.result(
          beforeStatement(
            "UPDATE album_photo SET position",
            albums.order(album.id, [b, a]),
            rival
          )
        );

        expect(yield* storedPositions(album.id)).toEqual(
          race.expected(a, b, c).map((photoId, position) => [photoId, position])
        );
        expect(answer).toMatchObject({
          _tag: "Failure",
          failure: {
            _tag: "AlbumOrderMismatch",
            albumId: album.id,
            duplicate: [],
            ...race.problems(b, c),
          },
        });
        expect(snapshot(publicBlobs.objects)).toEqual(settled);

        return yield* Effect.void;
      }).pipe(Effect.provide(layer));
    }
  );
}
