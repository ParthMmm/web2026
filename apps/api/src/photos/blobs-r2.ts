import * as Cloudflare from "@alchemy.run/cloudflare";
import { RuntimeContext } from "alchemy/RuntimeContext";
import { Array as Arr, Effect, Stream } from "effect";

import {
  BlobKey,
  BlobMissing,
  BlobRejected,
  BlobUnavailable,
} from "./blobs.ts";
import type { BlobStore, Expected } from "./blobs.ts";

const R2_BAD_DIGEST = /\(10037\)/u;

// R2 rejects a delete call with more keys than this.
const R2_DELETE_LIMIT = 1000;

const hex = (buffer: ArrayBuffer) =>
  Array.from(new Uint8Array(buffer), (byte) =>
    byte.toString(16).padStart(2, "0")
  ).join("");

const unavailable = (operation: string) => (cause: unknown) =>
  new BlobUnavailable({ cause, operation });

const rejectedOr = (key: BlobKey, operation: string) => (cause: unknown) =>
  cause instanceof Cloudflare.R2.R2Error && R2_BAD_DIGEST.test(cause.message)
    ? new BlobRejected({ key })
    : new BlobUnavailable({ cause, operation });

// The binding reads its env lazily and never touches RuntimeContext, so the phantom only satisfies the type.
const runtime = Effect.provide(RuntimeContext.phantom);

export const r2Blobs = (
  bucket: Cloudflare.R2.ReadWriteBucketClient
): BlobStore => {
  const write = (
    key: BlobKey,
    body: Stream.Stream<Uint8Array, BlobUnavailable>,
    expect: Expected,
    operation: string
  ) =>
    bucket
      .put(key, body, { contentLength: expect.bytes, sha256: expect.sha256 })
      .pipe(runtime, Effect.mapError(rejectedOr(key, operation)));

  return {
    copy: (from, to, expect) =>
      Effect.gen(function* copy() {
        const source = yield* bucket
          .get(from)
          .pipe(runtime, Effect.mapError(unavailable("copy.get")));

        if (source === null) {
          return yield* new BlobMissing({ key: from });
        }

        if (source.size !== expect.bytes) {
          return yield* new BlobRejected({ key: from });
        }

        return yield* write(
          to,
          Stream.mapError(source.body, unavailable("copy.get")),
          expect,
          "copy.put"
        ).pipe(Effect.asVoid);
      }),
    holds: (key, expect) =>
      bucket.head(key).pipe(
        runtime,
        Effect.map(
          (object) =>
            object !== null &&
            object.size === expect.bytes &&
            object.checksums.sha256 !== undefined &&
            hex(object.checksums.sha256) === expect.sha256
        ),
        Effect.mapError(unavailable("head"))
      ),
    list: (prefix) =>
      Effect.gen(function* list() {
        const keys: BlobKey[] = [];
        let cursor: string | undefined;

        do {
          const page = yield* bucket
            .list(cursor === undefined ? { prefix } : { cursor, prefix })
            .pipe(runtime, Effect.mapError(unavailable("list")));

          for (const object of page.objects) {
            keys.push(BlobKey.make(object.key));
          }

          cursor = page.truncated ? page.cursor : undefined;
        } while (cursor !== undefined);

        return keys;
      }),
    put: (key, body, expect) =>
      write(key, Stream.mapError(body, unavailable("put")), expect, "put").pipe(
        Effect.asVoid
      ),
    range: (key, offset, length) =>
      bucket.get(key, { range: { length, offset } }).pipe(
        runtime,
        Effect.flatMap((object) =>
          object === null ? Effect.succeed(null) : object.bytes()
        ),
        Effect.mapError(unavailable("range"))
      ),
    read: (key) =>
      bucket.get(key).pipe(
        runtime,
        Effect.map((object) =>
          object === null
            ? null
            : {
                body: Stream.mapError(object.body, unavailable("read")),
                size: object.size,
              }
        ),
        Effect.mapError(unavailable("read"))
      ),
    remove: (keys) =>
      Effect.forEach(
        Arr.chunksOf(keys, R2_DELETE_LIMIT),
        (batch) =>
          bucket
            .delete(batch)
            .pipe(runtime, Effect.mapError(unavailable("delete"))),
        { concurrency: 1, discard: true }
      ),
  };
};
