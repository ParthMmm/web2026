import type * as Cloudflare from "@alchemy.run/cloudflare";
import { makeHelpers } from "@alchemy.run/cloudflare/R2/BucketBinding";
import { makeReadWrite } from "@alchemy.run/cloudflare/R2/ReadWriteBucketBinding";
import type { D1Database, R2Bucket } from "@cloudflare/workers-types";
import { D1Client } from "@effect/sql-d1";
import { Cause, Effect, Exit, Layer } from "effect";
import { Digest } from "effect/crypto";

import { Albums } from "../../src/photos/albums.ts";
import { r2Blobs } from "../../src/photos/blobs-r2.ts";
import { Blobs, PublicBlobs } from "../../src/photos/blobs.ts";
import { Photos } from "../../src/photos/photos.ts";
import { PublicGallery } from "../../src/photos/public-gallery.ts";
import { Publishing } from "../../src/photos/publishing.ts";
import { Tags } from "../../src/photos/tags.ts";
import { blobsContract, contractKey } from "../support/blobs-contract.ts";
import { testUploadUrls } from "../support/upload-urls.ts";
import { photosScenarios } from "./scenarios.ts";

interface Env {
  readonly Private: R2Bucket;
  readonly Public: R2Bucket;
  readonly Db: D1Database;
}

// SAFETY: makeHelpers reads only `LogicalId` from the bucket resource, to find the binding in env.
// oxlint-disable-next-line typescript/no-unsafe-type-assertion -- makeHelpers reads only LogicalId from the bucket resource
const privateBucket = { LogicalId: "Private" } as Cloudflare.R2.Bucket;

// SAFETY: as above, for the public bucket.
// oxlint-disable-next-line typescript/no-unsafe-type-assertion -- makeHelpers reads only LogicalId from the bucket resource
const publicBucket = { LogicalId: "Public" } as Cloudflare.R2.Bucket;

const R2_DELETE_LIMIT = 1000;

// Miniflare takes a delete of any size; R2 rejects more than 1,000 keys, so the contract enforces it here.
const blobsOn = (env: Env, bucket: Cloudflare.R2.Bucket) => {
  const client = makeReadWrite(makeHelpers(env, bucket));

  return r2Blobs({
    ...client,
    delete: (keys) =>
      Array.isArray(keys) && keys.length > R2_DELETE_LIMIT
        ? Effect.die(new Error(`R2 delete got ${keys.length} keys`))
        : client.delete(keys),
  });
};

const run = async <E>(effect: Effect.Effect<void, E>) => {
  const exit = await Effect.runPromiseExit(effect);

  return Response.json(
    Exit.isSuccess(exit)
      ? { ok: true }
      : { error: Cause.pretty(exit.cause), ok: false }
  );
};

export default {
  fetch: async (request: Request, env: Env) => {
    const url = new URL(request.url);
    const name = url.searchParams.get("case");

    const blobs = Layer.succeed(Blobs, blobsOn(env, privateBucket));

    const contract = blobsContract.find((entry) => entry.name === name);

    if (url.pathname === "/blobs" && contract !== undefined) {
      return await run(
        contract
          .run(contractKey(crypto.randomUUID()))
          .pipe(Effect.provide(blobs))
      );
    }

    const scenario = photosScenarios.find((entry) => entry.name === name);

    if (url.pathname === "/photos" && scenario !== undefined) {
      const publicBlobs = Layer.succeed(
        PublicBlobs,
        blobsOn(env, publicBucket)
      );

      const photos = Layer.mergeAll(
        Photos.layer,
        Publishing.layer,
        Tags.layer,
        Albums.layer,
        PublicGallery.layer
      ).pipe(
        Layer.provideMerge(blobs),
        Layer.provideMerge(publicBlobs),
        Layer.provideMerge(testUploadUrls),
        // SAFETY: workerd builds the D1 binding itself, so no constructor in this bundle made it.
        // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- workerd supplies the D1 binding
        Layer.provide(D1Client.layer({ db: env.Db })),
        Layer.provideMerge(Digest.layerWebCrypto)
      );

      return await run(scenario.run.pipe(Effect.provide(photos)));
    }

    return new Response(`unknown case ${name}`, { status: 404 });
  },
};
