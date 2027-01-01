/* oxlint-disable max-classes-per-file -- the ledger's two failure modes belong with it. */
/* oxlint-disable unicorn/throw-new-error -- Schema.TaggedError is a curried class factory, not an Error constructor. */
import { Effect, Option, Schema } from "effect";
import type { DateTime } from "effect";
import { SqlClient, SqlSchema } from "effect/sql";

import type { BlobKey } from "../blobs.ts";
import { Manifest, PhotoDetails, PhotoId } from "../domain.ts";

export class LedgerUnavailable extends Schema.TaggedError<
  LedgerUnavailable,
  { readonly brand: unique symbol }
>()("LedgerUnavailable", {
  cause: Schema.Defect(),
  operation: Schema.String,
}) {}

export class LedgerManifestConflict extends Schema.TaggedError<
  LedgerManifestConflict,
  { readonly brand: unique symbol }
>()("LedgerManifestConflict", { photoId: PhotoId }) {}

/** What every row holds, whatever its state. */
interface Row {
  readonly photoId: PhotoId;
  readonly manifest: Manifest;
  /** The photo's final object keys that a finalize recorded for removal. */
  readonly removedKeys: readonly string[];
  /** Rises when a publish, unpublish or reopen starts. */
  readonly revision: number;
  /** The revision of the publish that made the copies the gallery names (`copyKey`); 0 for copies older than revisions. */
  readonly generation: number;
}

export interface Uploading extends Row {
  readonly _tag: "Uploading";
}

export interface Draft extends Row {
  readonly _tag: "Draft";
  readonly finalizedAt: DateTime.Utc;
}

/** Published and Unpublishing rows carry the same facts; only the tag differs. */
export interface Public extends Row {
  readonly _tag: "Published" | "Unpublishing";
  readonly finalizedAt: DateTime.Utc;
  readonly publishedAt: DateTime.Utc;
  readonly details: PhotoDetails;
}

export interface Published extends Public {
  readonly _tag: "Published";
}

export interface Unpublishing extends Public {
  readonly _tag: "Unpublishing";
}

export type Stored = Uploading | Draft | Published | Unpublishing;

const PhotoRow = Schema.Struct({
  details: Schema.NullOr(Schema.fromJsonString(PhotoDetails)),
  finalizedAt: Schema.NullOr(Schema.DateTimeUtcFromMillis),
  generation: Schema.Int,
  manifest: Schema.fromJsonString(Manifest),
  photoId: PhotoId,
  publication: Schema.NullOr(Schema.Literals(["Published", "Unpublishing"])),
  publishedAt: Schema.NullOr(Schema.DateTimeUtcFromMillis),
  removedKeys: Schema.fromJsonString(Schema.Array(Schema.String)),
  revision: Schema.Int,
});

const Write = Schema.Struct({
  manifest: Schema.fromJsonString(Manifest),
  nowMillis: Schema.Int,
  photoId: PhotoId,
});

const MarkFinal = Schema.Struct({
  ...Write.fields,
  keys: Schema.fromJsonString(Schema.Array(Schema.String)),
});

const RemoveObjects = Schema.Struct({
  keys: Schema.fromJsonString(Schema.Array(Schema.String)),
  manifest: Schema.fromJsonString(Manifest),
  photoId: PhotoId,
});

const Publish = Schema.Struct({
  details: Schema.fromJsonString(PhotoDetails),
  generation: Schema.Int,
  manifest: Schema.fromJsonString(Manifest),
  nowMillis: Schema.Int,
  photoId: PhotoId,
  revision: Schema.Int,
});

const Page = Schema.Struct({
  after: Schema.NullOr(PhotoId),
  limit: Schema.Int,
});

// The migration's checks keep publication, published_at and details all null or all set.
const toStored = ({
  details,
  finalizedAt,
  generation,
  manifest,
  photoId,
  publication,
  publishedAt,
  removedKeys,
  revision,
}: typeof PhotoRow.Type): Stored => {
  const row = { generation, manifest, photoId, removedKeys, revision };

  if (finalizedAt === null) {
    return { _tag: "Uploading", ...row };
  }

  if (publication === null || publishedAt === null || details === null) {
    return { _tag: "Draft", ...row, finalizedAt };
  }

  return { _tag: publication, ...row, details, finalizedAt, publishedAt };
};

const isPublished = (stored: Stored): stored is Published =>
  stored._tag === "Published";

const isDraft = (stored: Stored): stored is Draft => stored._tag === "Draft";

const sameManifest = Schema.toEquivalence(Manifest);

const attempt =
  (operation: string) =>
  <A, E, R>(statement: Effect.Effect<A, E, R>) =>
    Effect.mapError(
      statement,
      (cause) => new LedgerUnavailable({ cause, operation })
    );

export interface Ledger {
  readonly find: (
    photoId: PhotoId
  ) => Effect.Effect<Option.Option<Stored>, LedgerUnavailable>;
  /** Up to `limit` rows after `after`, in photo ID order. */
  readonly page: (
    after: PhotoId | null,
    limit: number
  ) => Effect.Effect<readonly Stored[], LedgerUnavailable>;
  /** A new manifest reopens a draft; a public photo keeps its manifest and answers a conflict. */
  readonly declare: (
    photoId: PhotoId,
    manifest: Manifest,
    nowMillis: number
  ) => Effect.Effect<Stored, LedgerManifestConflict | LedgerUnavailable>;
  /**
   * Marks the photo a draft of exactly `verified`, whose objects are at `keys`. A conflict when
   * the row holds another manifest, or when one of `keys` was recorded for removal since.
   */
  readonly markFinal: (
    photoId: PhotoId,
    verified: Manifest,
    keys: readonly BlobKey[],
    nowMillis: number
  ) => Effect.Effect<Draft, LedgerManifestConflict | LedgerUnavailable>;
  /** Raises a finalized photo's revision for a publish that starts, and answers the row that publish works from. None when the photo is not finalized. */
  readonly claimPublish: (
    photoId: PhotoId
  ) => Effect.Effect<Option.Option<Stored>, LedgerUnavailable>;
  /**
   * Marks a finalized photo published with `details` and the copies of
   * `generation`, only while it holds the
   * claim's manifest and revision. A published photo keeps its first
   * publishedAt. None when a later publish, unpublish or reopen has started.
   */
  readonly markPublished: (
    claim: Stored,
    generation: number,
    details: PhotoDetails,
    nowMillis: number
  ) => Effect.Effect<Option.Option<Published>, LedgerUnavailable>;
  /** Published becomes Unpublishing; any other state is left as it is. Raises the revision of a finalized photo either way. */
  readonly markUnpublishing: (
    photoId: PhotoId
  ) => Effect.Effect<void, LedgerUnavailable>;
  /** Unpublishing becomes Draft. None when the row was not Unpublishing. */
  readonly markPrivate: (
    photoId: PhotoId
  ) => Effect.Effect<Option.Option<Draft>, LedgerUnavailable>;
  /**
   * Records final object `keys` for removal only while the photo holds `manifest`, in one
   * statement. Answers every key in `keys` when it did, and none when the manifest had changed.
   * Only an answered key is safe to remove.
   */
  readonly recordRemovedObjects: (
    photoId: PhotoId,
    manifest: Manifest,
    keys: readonly BlobKey[]
  ) => Effect.Effect<ReadonlySet<string>, LedgerUnavailable>;
  readonly published: Effect.Effect<readonly Published[], LedgerUnavailable>;
  /** Rises with every change to the Published list or its details. */
  readonly galleryVersion: Effect.Effect<number, LedgerUnavailable>;
  /** The gallery page keys among `keys` that a writer recorded for removal. */
  readonly removedPages: (
    keys: readonly string[]
  ) => Effect.Effect<ReadonlySet<string>, LedgerUnavailable>;
  /**
   * Records `keys` for removal only while the gallery version is `version`,
   * in one statement. Answers every key in `keys` when it did, and none when
   * the version had moved. Only an answered key is safe to remove.
   */
  readonly recordRemovedPages: (
    keys: readonly string[],
    version: number
  ) => Effect.Effect<ReadonlySet<string>, LedgerUnavailable>;
}

export const makeLedger: Effect.Effect<Ledger, never, SqlClient.SqlClient> =
  Effect.gen(function* makeLedger() {
    const sql = yield* SqlClient.SqlClient;

    const columns = sql.unsafe(
      `photo_id AS photoId, manifest, finalized_at AS finalizedAt, publication, published_at AS publishedAt, details, revision, generation,
      (SELECT json_group_array(r.key) FROM photo_removed_object r WHERE r.photo_id = photo.photo_id) AS removedKeys`
    );

    const select = SqlSchema.findOneOption({
      Request: PhotoId,
      Result: PhotoRow,
      execute: (photoId) =>
        sql`SELECT ${columns} FROM photo WHERE photo_id = ${photoId}`,
    });

    const selectPage = SqlSchema.findAll({
      Request: Page,
      Result: PhotoRow,
      execute: ({ after, limit }) =>
        after === null
          ? sql`SELECT ${columns} FROM photo ORDER BY photo_id LIMIT ${limit}`
          : sql`SELECT ${columns} FROM photo WHERE photo_id > ${after} ORDER BY photo_id LIMIT ${limit}`,
    });

    const selectPublished = SqlSchema.findAll({
      Request: Schema.Null,
      Result: PhotoRow,
      execute: () =>
        sql`SELECT ${columns} FROM photo WHERE publication = 'Published' ORDER BY photo_id`,
    });

    const upsert = SqlSchema.findOne({
      Request: Write,
      Result: PhotoRow,
      execute: ({ manifest, nowMillis, photoId }) => sql`
        INSERT INTO photo (photo_id, manifest, created_at)
        VALUES (${photoId}, ${manifest}, ${nowMillis})
        ON CONFLICT (photo_id) DO UPDATE SET
          finalized_at = CASE
            WHEN photo.manifest = excluded.manifest OR photo.publication IS NOT NULL
            THEN photo.finalized_at
          END,
          manifest = CASE
            WHEN photo.publication IS NULL THEN excluded.manifest
            ELSE photo.manifest
          END,
          revision = CASE
            WHEN photo.manifest = excluded.manifest OR photo.publication IS NOT NULL
            THEN photo.revision
            ELSE photo.revision + 1
          END
        RETURNING ${columns}`,
    });

    const compareAndMark = SqlSchema.findOneOption({
      Request: MarkFinal,
      Result: PhotoRow,
      execute: ({ keys, manifest, nowMillis, photoId }) => sql`
        UPDATE photo SET finalized_at = ${nowMillis}
        WHERE photo_id = ${photoId} AND finalized_at IS NULL AND manifest = ${manifest}
        AND NOT EXISTS (
          SELECT 1 FROM photo_removed_object
          WHERE photo_id = ${photoId} AND key IN (SELECT value FROM json_each(${keys}))
        )
        RETURNING ${columns}`,
    });

    const selectGalleryVersion = SqlSchema.findOne({
      Request: Schema.Null,
      Result: Schema.Struct({ version: Schema.Int }),
      execute: () => sql`SELECT version FROM gallery WHERE id = 1`,
    });

    const RemovedKey = Schema.Struct({ key: Schema.String });

    const selectRemovedPages = SqlSchema.findAll({
      Request: Schema.fromJsonString(Schema.Array(Schema.String)),
      Result: RemovedKey,
      execute: (keys) => sql`
        SELECT key FROM gallery_removed_page
        WHERE key IN (SELECT value FROM json_each(${keys}))`,
    });

    // The upsert answers keys an earlier writer recorded too, so a remove that failed after its record is retried.
    const insertRemovedPages = SqlSchema.findAll({
      Request: Schema.Struct({
        keys: Schema.fromJsonString(Schema.Array(Schema.String)),
        version: Schema.Int,
      }),
      Result: RemovedKey,
      execute: ({ keys, version }) => sql`
        INSERT INTO gallery_removed_page (key)
        SELECT value FROM json_each(${keys})
        WHERE (SELECT version FROM gallery WHERE id = 1) = ${version}
        ON CONFLICT (key) DO UPDATE SET key = excluded.key
        RETURNING key`,
    });

    // The upsert answers keys recorded before too, so a remove that failed after its record is retried.
    const insertRemovedObjects = SqlSchema.findAll({
      Request: RemoveObjects,
      Result: RemovedKey,
      execute: ({ keys, manifest, photoId }) => sql`
        INSERT INTO photo_removed_object (photo_id, key)
        SELECT ${photoId}, value FROM json_each(${keys})
        WHERE EXISTS (SELECT 1 FROM photo WHERE photo_id = ${photoId} AND manifest = ${manifest})
        ON CONFLICT (photo_id, key) DO UPDATE SET key = excluded.key
        RETURNING key`,
    });

    const raiseForPublish = SqlSchema.findOneOption({
      Request: PhotoId,
      Result: PhotoRow,
      execute: (photoId) => sql`
        UPDATE photo SET revision = revision + 1
        WHERE photo_id = ${photoId} AND finalized_at IS NOT NULL
        RETURNING ${columns}`,
    });

    const compareAndPublish = SqlSchema.findOneOption({
      Request: Publish,
      Result: PhotoRow,
      execute: ({
        details,
        generation,
        manifest,
        nowMillis,
        photoId,
        revision,
      }) => sql`
        UPDATE photo SET
          publication = 'Published',
          published_at = CASE
            WHEN publication = 'Published' THEN published_at
            ELSE ${nowMillis}
          END,
          details = ${details},
          generation = ${generation}
        WHERE photo_id = ${photoId} AND finalized_at IS NOT NULL
          AND manifest = ${manifest} AND revision = ${revision}
        RETURNING ${columns}`,
    });

    const compareAndPrivate = SqlSchema.findOneOption({
      Request: PhotoId,
      Result: PhotoRow,
      execute: (photoId) => sql`
        UPDATE photo SET publication = NULL, published_at = NULL, details = NULL
        WHERE photo_id = ${photoId} AND publication = 'Unpublishing'
        RETURNING ${columns}`,
    });

    const find: Ledger["find"] = (photoId) =>
      select(photoId).pipe(
        attempt("ledger.find"),
        Effect.map(Option.map(toStored))
      );

    const page: Ledger["page"] = (after, limit) =>
      selectPage({ after, limit }).pipe(
        attempt("ledger.page"),
        Effect.map((rows) => rows.map(toStored))
      );

    const declare: Ledger["declare"] = (photoId, manifest, nowMillis) =>
      Effect.gen(function* declarePhoto() {
        const stored = toStored(
          yield* upsert({ manifest, nowMillis, photoId }).pipe(
            attempt("ledger.declare")
          )
        );

        if (!sameManifest(stored.manifest, manifest)) {
          return yield* new LedgerManifestConflict({ photoId });
        }

        return stored;
      });

    const markFinal: Ledger["markFinal"] = (
      photoId,
      verified,
      keys,
      nowMillis
    ) =>
      Effect.gen(function* markPhotoFinal() {
        const marked = yield* compareAndMark({
          keys,
          manifest: verified,
          nowMillis,
          photoId,
        }).pipe(attempt("ledger.markFinal"));

        const stored = Option.isSome(marked)
          ? Option.some(toStored(marked.value))
          : yield* find(photoId);

        if (
          Option.isSome(stored) &&
          isDraft(stored.value) &&
          sameManifest(stored.value.manifest, verified)
        ) {
          return stored.value;
        }

        return yield* new LedgerManifestConflict({ photoId });
      });

    const claimPublish: Ledger["claimPublish"] = (photoId) =>
      raiseForPublish(photoId).pipe(
        attempt("ledger.claimPublish"),
        Effect.map(Option.map(toStored))
      );

    const markPublished: Ledger["markPublished"] = (
      { manifest, photoId, revision },
      generation,
      details,
      nowMillis
    ) =>
      compareAndPublish({
        details,
        generation,
        manifest,
        nowMillis,
        photoId,
        revision,
      }).pipe(
        attempt("ledger.markPublished"),
        Effect.map(Option.map(toStored)),
        Effect.map(Option.filter(isPublished))
      );

    const markUnpublishing: Ledger["markUnpublishing"] = (photoId) =>
      sql`
        UPDATE photo SET
          publication = CASE
            WHEN publication = 'Published' THEN 'Unpublishing'
            ELSE publication
          END,
          revision = revision + 1
        WHERE photo_id = ${photoId} AND finalized_at IS NOT NULL`.pipe(
        Effect.asVoid,
        attempt("ledger.markUnpublishing")
      );

    const markPrivate: Ledger["markPrivate"] = (photoId) =>
      compareAndPrivate(photoId).pipe(
        attempt("ledger.markPrivate"),
        Effect.map(Option.map(toStored)),
        Effect.map(Option.filter(isDraft))
      );

    const published: Ledger["published"] = selectPublished(null).pipe(
      attempt("ledger.published"),
      Effect.map((rows) => rows.map(toStored).filter(isPublished))
    );

    const galleryVersion: Ledger["galleryVersion"] = selectGalleryVersion(
      null
    ).pipe(
      attempt("ledger.galleryVersion"),
      Effect.map(({ version }) => version)
    );

    const keySet = (rows: readonly (typeof RemovedKey.Type)[]) =>
      new Set(rows.map((row) => row.key));

    const removedPages: Ledger["removedPages"] = (keys) =>
      selectRemovedPages(keys).pipe(
        attempt("ledger.removedPages"),
        Effect.map(keySet)
      );

    const recordRemovedObjects: Ledger["recordRemovedObjects"] = (
      photoId,
      manifest,
      keys
    ) =>
      insertRemovedObjects({ keys, manifest, photoId }).pipe(
        attempt("ledger.recordRemovedObjects"),
        Effect.map(keySet)
      );

    const recordRemovedPages: Ledger["recordRemovedPages"] = (keys, version) =>
      insertRemovedPages({ keys, version }).pipe(
        attempt("ledger.recordRemovedPages"),
        Effect.map(keySet)
      );

    return {
      claimPublish,
      declare,
      find,
      galleryVersion,
      markFinal,
      markPrivate,
      markPublished,
      markUnpublishing,
      page,
      published,
      recordRemovedObjects,
      recordRemovedPages,
      removedPages,
    };
  });
