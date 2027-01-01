import { SqliteClient } from "@effect/sql-sqlite-node";
import { Effect, Layer } from "effect";
import { SqlClient } from "effect/sql";

import { applyMigrations } from "./migrate.ts";

/** Makes `batch` one transaction, as it is on D1. */
const atomicBatch = Layer.effect(
  SqlClient.SqlClient,
  Effect.gen(function* makeBatchAtomic() {
    const sql = yield* SqlClient.SqlClient;
    const { batch } = sql;

    return Object.assign(sql, {
      batch: ((statements) =>
        sql.withTransaction(batch(statements))) satisfies typeof batch,
    });
  })
);

export const migratedSqlite = Layer.effectDiscard(applyMigrations).pipe(
  Layer.provideMerge(atomicBatch),
  Layer.provideMerge(SqliteClient.layer({ filename: ":memory:" }))
);
