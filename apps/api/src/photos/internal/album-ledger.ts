import { Effect, Option, Schema } from "effect";
import { SqlClient, SqlSchema } from "effect/sql";

import { ALBUM_PHOTO_LIMIT, AlbumId, PhotoId } from "../domain.ts";
import type { Album } from "../domain.ts";
import { LedgerUnavailable } from "./ledger.ts";

const AlbumRow = Schema.Struct({
  id: AlbumId,
  photoCount: Schema.Int,
  title: Schema.String,
});

const MemberRow = Schema.Struct({ photoId: PhotoId });

const PublishedMemberRow = Schema.Struct({
  id: AlbumId,
  photoId: PhotoId,
  title: Schema.String,
});

/** One published photo of an album, listed in album order. */
export interface PublishedMember {
  readonly albumId: AlbumId;
  readonly title: string;
  readonly photoId: PhotoId;
}

const attempt =
  (operation: string) =>
  <A, E, R>(statement: Effect.Effect<A, E, R>) =>
    Effect.mapError(
      statement,
      (cause) => new LedgerUnavailable({ cause, operation })
    );

export interface AlbumLedger {
  /** The album whose key is `key`, made with `title` when none has it yet. */
  readonly create: (
    title: string,
    key: string
  ) => Effect.Effect<Album, LedgerUnavailable>;
  /** Every album, ordered by key. */
  readonly all: Effect.Effect<readonly Album[], LedgerUnavailable>;
  readonly find: (
    albumId: AlbumId
  ) => Effect.Effect<Option.Option<Album>, LedgerUnavailable>;
  /** The album other than `albumId` whose key is `key`, if one is. */
  readonly holder: (
    key: string,
    albumId: AlbumId
  ) => Effect.Effect<Option.Option<AlbumId>, LedgerUnavailable>;
  /** Renames the album, in one statement. False when it is gone or another album has `key`. */
  readonly rename: (
    albumId: AlbumId,
    title: string,
    key: string
  ) => Effect.Effect<boolean, LedgerUnavailable>;
  /** Removes the album and its members. Two statements, members first; running it again finishes a call that stopped between them. */
  readonly remove: (albumId: AlbumId) => Effect.Effect<void, LedgerUnavailable>;
  /** The album's photos in album order. */
  readonly members: (
    albumId: AlbumId
  ) => Effect.Effect<readonly PhotoId[], LedgerUnavailable>;
  /** Puts the photo last in the album, in one statement. False when it was a member already or the album is full. */
  readonly add: (
    albumId: AlbumId,
    photoId: PhotoId
  ) => Effect.Effect<boolean, LedgerUnavailable>;
  /**
   * Takes the photo out and closes the gap. Two statements; the second numbers every member
   * again from 0, so running it again finishes a call that stopped between them.
   */
  readonly drop: (
    albumId: AlbumId,
    photoId: PhotoId
  ) => Effect.Effect<void, LedgerUnavailable>;
  /**
   * Gives each member the place of its ID in `photoIds`, which names no ID twice, in one
   * statement. False, with nothing moved, when `photoIds` are not exactly the members.
   * An empty `photoIds` moves nothing and answers true.
   */
  readonly order: (
    albumId: AlbumId,
    photoIds: readonly PhotoId[]
  ) => Effect.Effect<boolean, LedgerUnavailable>;
  /** Whether the album has a Published member. */
  readonly hasPublished: (
    albumId: AlbumId
  ) => Effect.Effect<boolean, LedgerUnavailable>;
  /** Every Published member of every album, by album key, then album order. */
  readonly published: Effect.Effect<
    readonly PublishedMember[],
    LedgerUnavailable
  >;
}

export const makeAlbumLedger: Effect.Effect<
  AlbumLedger,
  never,
  SqlClient.SqlClient
> = Effect.gen(function* makeAlbumLedger() {
  const sql = yield* SqlClient.SqlClient;

  const withCount = sql`(SELECT COUNT(*) FROM album_photo ap WHERE ap.album_id = a.album_id)`;

  // DO UPDATE, not DO NOTHING, so RETURNING answers the existing row; it changes no column.
  const upsert = SqlSchema.findOne({
    Request: Schema.Struct({ key: Schema.String, title: Schema.String }),
    Result: Schema.Struct({ id: AlbumId }),
    execute: ({ key, title }) => sql`
      INSERT INTO album (title, normalized) VALUES (${title}, ${key})
      ON CONFLICT (normalized) DO UPDATE SET normalized = excluded.normalized
      RETURNING album_id AS id`,
  });

  const selectAll = SqlSchema.findAll({
    Request: Schema.Null,
    Result: AlbumRow,
    execute: () => sql`
      SELECT a.album_id AS id, a.title, ${withCount} AS photoCount
      FROM album a ORDER BY a.normalized, a.album_id`,
  });

  const selectOneQuery = (albumId: number) => sql`
    SELECT a.album_id AS id, a.title, ${withCount} AS photoCount
    FROM album a WHERE a.album_id = ${albumId}`;

  const selectOne = SqlSchema.findOneOption({
    Request: AlbumId,
    Result: AlbumRow,
    execute: selectOneQuery,
  });

  const selectMade = SqlSchema.findOne({
    Request: AlbumId,
    Result: AlbumRow,
    execute: selectOneQuery,
  });

  const selectHolder = SqlSchema.findOneOption({
    Request: Schema.Struct({ albumId: AlbumId, key: Schema.String }),
    Result: Schema.Struct({ id: AlbumId }),
    execute: ({ albumId, key }) => sql`
      SELECT album_id AS id FROM album WHERE normalized = ${key} AND album_id <> ${albumId}`,
  });

  const selectMembers = SqlSchema.findAll({
    Request: AlbumId,
    Result: MemberRow,
    execute: (albumId) => sql`
      SELECT photo_id AS photoId FROM album_photo
      WHERE album_id = ${albumId} ORDER BY position, photo_id`,
  });

  const selectPublished = SqlSchema.findAll({
    Request: Schema.Null,
    Result: PublishedMemberRow,
    execute: () => sql`
      SELECT a.album_id AS id, a.title, ap.photo_id AS photoId
      FROM album_photo ap
      JOIN album a ON a.album_id = ap.album_id
      JOIN photo p ON p.photo_id = ap.photo_id
      WHERE p.publication = 'Published'
      ORDER BY a.normalized, a.album_id, ap.position, ap.photo_id`,
  });

  const selectHasPublished = SqlSchema.findOne({
    Request: AlbumId,
    Result: Schema.Struct({ found: Schema.Int }),
    execute: (albumId) => sql`
      SELECT EXISTS (
        SELECT 1 FROM album_photo ap JOIN photo p ON p.photo_id = ap.photo_id
        WHERE ap.album_id = ${albumId} AND p.publication = 'Published'
      ) AS found`,
  });

  /* Numbers the members again from 0 in their current order, with the photo ID breaking a tie.
     The numbers come from a ranked snapshot: a subquery over album_photo per row would read
     the rows this UPDATE has already renumbered and give two members one position. */
  const renumber = (albumId: AlbumId) => sql`
    UPDATE album_photo SET position = ranked.position
    FROM (
      SELECT photo_id, ROW_NUMBER() OVER (ORDER BY position, photo_id) - 1 AS position
      FROM album_photo WHERE album_id = ${albumId}
    ) AS ranked
    WHERE album_photo.album_id = ${albumId} AND album_photo.photo_id = ranked.photo_id`;

  const create: AlbumLedger["create"] = (title, key) =>
    upsert({ key, title }).pipe(
      Effect.flatMap(({ id }) => selectMade(id)),
      attempt("albums.create")
    );

  const all: AlbumLedger["all"] = selectAll(null).pipe(attempt("albums.all"));

  const find: AlbumLedger["find"] = (albumId) =>
    selectOne(albumId).pipe(attempt("albums.find"));

  const holder: AlbumLedger["holder"] = (key, albumId) =>
    selectHolder({ albumId, key }).pipe(
      Effect.map(Option.map(({ id }) => id)),
      attempt("albums.holder")
    );

  const rename: AlbumLedger["rename"] = (albumId, title, key) =>
    sql<{ readonly id: number }>`
      UPDATE album SET title = ${title}, normalized = ${key}
      WHERE album_id = ${albumId} AND NOT EXISTS (
        SELECT 1 FROM album WHERE normalized = ${key} AND album_id <> ${albumId}
      )
      RETURNING album_id AS id`.pipe(
      Effect.map((rows) => rows.length > 0),
      attempt("albums.rename")
    );

  const remove: AlbumLedger["remove"] = (albumId) =>
    sql`DELETE FROM album_photo WHERE album_id = ${albumId}`.pipe(
      Effect.andThen(sql`DELETE FROM album WHERE album_id = ${albumId}`),
      Effect.asVoid,
      attempt("albums.remove")
    );

  const members: AlbumLedger["members"] = (albumId) =>
    selectMembers(albumId).pipe(
      Effect.map((rows) => rows.map(({ photoId }) => photoId)),
      attempt("albums.members")
    );

  const add: AlbumLedger["add"] = (albumId, photoId) =>
    sql<{ readonly photoId: string }>`
      INSERT INTO album_photo (album_id, photo_id, position)
      SELECT ${albumId}, ${photoId},
        (SELECT COALESCE(MAX(position) + 1, 0) FROM album_photo WHERE album_id = ${albumId})
      WHERE (SELECT COUNT(*) FROM album_photo WHERE album_id = ${albumId}) < ${ALBUM_PHOTO_LIMIT}
      ON CONFLICT (album_id, photo_id) DO NOTHING
      RETURNING photo_id AS photoId`.pipe(
      Effect.map((rows) => rows.length > 0),
      attempt("albums.add")
    );

  const drop: AlbumLedger["drop"] = (albumId, photoId) =>
    sql`DELETE FROM album_photo WHERE album_id = ${albumId} AND photo_id = ${photoId}`.pipe(
      Effect.andThen(renumber(albumId)),
      Effect.asVoid,
      attempt("albums.drop")
    );

  // Photo IDs are hex, so their JSON is plain text with no quoting to get wrong. SQLite and D1
  // both read it with `json_each`, whose key is each ID's place in the list. As many members as
  // IDs, and no member outside them, means the two sets are equal.
  const order: AlbumLedger["order"] = (albumId, photoIds) => {
    const ids = JSON.stringify(photoIds);

    return sql<{ readonly photoId: string }>`
      UPDATE album_photo SET position = (
        SELECT CAST(key AS INTEGER) FROM json_each(${ids})
        WHERE value = album_photo.photo_id
      ) WHERE album_id = ${albumId}
      AND (SELECT COUNT(*) FROM album_photo WHERE album_id = ${albumId}) = ${photoIds.length}
      AND NOT EXISTS (
        SELECT 1 FROM album_photo WHERE album_id = ${albumId}
        AND photo_id NOT IN (SELECT value FROM json_each(${ids}))
      )
      RETURNING photo_id AS photoId`.pipe(
      Effect.map((rows) => rows.length === photoIds.length),
      attempt("albums.order")
    );
  };

  const hasPublished: AlbumLedger["hasPublished"] = (albumId) =>
    selectHasPublished(albumId).pipe(
      Effect.map(({ found }) => found === 1),
      attempt("albums.hasPublished")
    );

  const published: AlbumLedger["published"] = selectPublished(null).pipe(
    attempt("albums.published"),
    Effect.map((rows) =>
      rows.map(({ id, photoId, title }) => ({ albumId: id, photoId, title }))
    )
  );

  return {
    add,
    all,
    create,
    drop,
    find,
    hasPublished,
    holder,
    members,
    order,
    published,
    remove,
    rename,
  };
});
