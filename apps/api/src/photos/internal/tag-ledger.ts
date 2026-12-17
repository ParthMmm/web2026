import { Effect, Schema } from "effect";
import { SqlClient, SqlSchema } from "effect/sql";

import { PhotoId, TagId } from "../domain.ts";
import type { Tag } from "../domain.ts";
import { LedgerUnavailable } from "./ledger.ts";

const TagRow = Schema.Struct({ id: TagId, label: Schema.String });

const PublishedTagRow = Schema.Struct({
  id: TagId,
  label: Schema.String,
  photoId: PhotoId,
});

/** One tag a published photo carries. */
export interface PublishedTag {
  readonly photoId: PhotoId;
  readonly tag: Tag;
}

/** A list of tag IDs as JSON text, which SQLite and D1 both read with `json_each`. */
const TagIds = Schema.fromJsonString(Schema.Array(TagId));

const attempt =
  (operation: string) =>
  <A, E, R>(statement: Effect.Effect<A, E, R>) =>
    Effect.mapError(
      statement,
      (cause) => new LedgerUnavailable({ cause, operation })
    );

export interface TagLedger {
  /** The tag whose key is `key`, made with `label` when none has it yet. */
  readonly create: (
    label: string,
    key: string
  ) => Effect.Effect<Tag, LedgerUnavailable>;
  /** Every tag, ordered by key. */
  readonly all: Effect.Effect<readonly Tag[], LedgerUnavailable>;
  /** Those of `tagIds` that name no tag. */
  readonly unknown: (
    tagIds: readonly TagId[]
  ) => Effect.Effect<readonly TagId[], LedgerUnavailable>;
  /** The photo's tags, ordered by key. */
  readonly ofPhoto: (
    photoId: PhotoId
  ) => Effect.Effect<readonly Tag[], LedgerUnavailable>;
  /**
   * Makes the photo carry exactly `tagIds`. Two statements, removals first; running it again
   * finishes a call that stopped between them.
   */
  readonly set: (
    photoId: PhotoId,
    tagIds: readonly TagId[]
  ) => Effect.Effect<void, LedgerUnavailable>;
  readonly remove: (
    photoId: PhotoId,
    tagId: TagId
  ) => Effect.Effect<void, LedgerUnavailable>;
  /** Every tag of every Published photo. */
  readonly published: Effect.Effect<readonly PublishedTag[], LedgerUnavailable>;
}

export const makeTagLedger: Effect.Effect<
  TagLedger,
  never,
  SqlClient.SqlClient
> = Effect.gen(function* makeTagLedger() {
  const sql = yield* SqlClient.SqlClient;

  // DO UPDATE, not DO NOTHING, so RETURNING answers the existing row; it changes no column.
  const upsert = SqlSchema.findOne({
    Request: Schema.Struct({ key: Schema.String, label: Schema.String }),
    Result: TagRow,
    execute: ({ key, label }) => sql`
      INSERT INTO tag (label, normalized) VALUES (${label}, ${key})
      ON CONFLICT (normalized) DO UPDATE SET normalized = excluded.normalized
      RETURNING tag_id AS id, label`,
  });

  const selectAll = SqlSchema.findAll({
    Request: Schema.Null,
    Result: TagRow,
    execute: () =>
      sql`SELECT tag_id AS id, label FROM tag ORDER BY normalized, tag_id`,
  });

  const selectKnown = SqlSchema.findAll({
    Request: TagIds,
    Result: Schema.Struct({ id: TagId }),
    execute: (ids) =>
      sql`SELECT tag_id AS id FROM tag WHERE tag_id IN (SELECT value FROM json_each(${ids}))`,
  });

  const selectOfPhoto = SqlSchema.findAll({
    Request: PhotoId,
    Result: TagRow,
    execute: (photoId) => sql`
      SELECT t.tag_id AS id, t.label FROM photo_tag pt JOIN tag t ON t.tag_id = pt.tag_id
      WHERE pt.photo_id = ${photoId} ORDER BY t.normalized, t.tag_id`,
  });

  const selectPublished = SqlSchema.findAll({
    Request: Schema.Null,
    Result: PublishedTagRow,
    execute: () => sql`
      SELECT pt.photo_id AS photoId, t.tag_id AS id, t.label
      FROM photo_tag pt
      JOIN tag t ON t.tag_id = pt.tag_id
      JOIN photo p ON p.photo_id = pt.photo_id
      WHERE p.publication = 'Published'
      ORDER BY t.normalized, t.tag_id, pt.photo_id`,
  });

  // Tag IDs are integers, so their JSON is plain text with no quoting to get wrong.
  const removeOthers = (photoId: PhotoId, tagIds: readonly TagId[]) => sql`
    DELETE FROM photo_tag WHERE photo_id = ${photoId}
    AND tag_id NOT IN (SELECT value FROM json_each(${JSON.stringify(tagIds)}))`;

  const addMissing = (photoId: PhotoId, tagIds: readonly TagId[]) => sql`
    INSERT INTO photo_tag (photo_id, tag_id)
    SELECT ${photoId}, tag_id FROM tag
    WHERE tag_id IN (SELECT value FROM json_each(${JSON.stringify(tagIds)}))
    ON CONFLICT (photo_id, tag_id) DO NOTHING`;

  const create: TagLedger["create"] = (label, key) =>
    upsert({ key, label }).pipe(attempt("tags.create"));

  const all: TagLedger["all"] = selectAll(null).pipe(attempt("tags.all"));

  const unknown: TagLedger["unknown"] = (tagIds) =>
    selectKnown(tagIds).pipe(
      attempt("tags.unknown"),
      Effect.map((rows) => {
        const known = new Set<number>(rows.map(({ id }) => id));

        return tagIds.filter((id) => !known.has(id));
      })
    );

  const ofPhoto: TagLedger["ofPhoto"] = (photoId) =>
    selectOfPhoto(photoId).pipe(attempt("tags.ofPhoto"));

  const set: TagLedger["set"] = (photoId, tagIds) =>
    removeOthers(photoId, tagIds).pipe(
      Effect.andThen(addMissing(photoId, tagIds)),
      Effect.asVoid,
      attempt("tags.set")
    );

  const remove: TagLedger["remove"] = (photoId, tagId) =>
    sql`DELETE FROM photo_tag WHERE photo_id = ${photoId} AND tag_id = ${tagId}`.pipe(
      Effect.asVoid,
      attempt("tags.remove")
    );

  const published: TagLedger["published"] = selectPublished(null).pipe(
    attempt("tags.published"),
    Effect.map((rows) =>
      rows.map(({ id, label, photoId }) => ({ photoId, tag: { id, label } }))
    )
  );

  return { all, create, ofPhoto, published, remove, set, unknown };
});
