import { Effect, Schema } from "effect";
import { HttpRouter, HttpServerResponse } from "effect/http";

import type { BlobBody } from "../photos/blobs.ts";
import { AlbumId, PhotoId, Sha256, TagId } from "../photos/domain.ts";
import type { StorageUnavailable } from "../photos/domain.ts";
import { albumListKey, tagListKey } from "../photos/gallery-manifest.ts";
import type { GalleryListKey } from "../photos/gallery-manifest.ts";
import { PublicGallery } from "../photos/public-gallery.ts";

const ANYONE = { "access-control-allow-origin": "*" };
const INDEX_MAX_AGE = "public, max-age=60";
const IMMUTABLE = "public, max-age=31536000, immutable";

const DERIVATIVE_FILE =
  /^(?<kind>w480|w1200|w2400)-(?<sha256>[0-9a-f]{64})\.webp$/u;

const PAGE_FILE =
  /^page-(?<number>[1-9]\d{0,8})-(?<sha256>[0-9a-f]{64})\.json$/u;

/** A tag or album ID as a path names it: digits with no leading zero, so one list has one path. */
const ID_SEGMENT = /^[1-9]\d{0,9}$/u;
const isPhotoId = Schema.is(PhotoId);
const isTagId = Schema.is(TagId);
const isAlbumId = Schema.is(AlbumId);
const isSha256 = Schema.is(Sha256);
const isDerivativeKind = Schema.is(Schema.Literals(["w480", "w1200", "w2400"]));

const found = (
  { body, size }: BlobBody,
  contentType: string,
  cacheControl: string
) =>
  HttpServerResponse.stream(body, {
    contentLength: size,
    contentType,
    headers: { ...ANYONE, "cache-control": cacheControl },
  });

const refused = (status: 404 | 503) =>
  HttpServerResponse.empty({
    headers: { ...ANYONE, "cache-control": "no-store" },
    status,
  });

const orUnavailable = <A, R>(effect: Effect.Effect<A, StorageUnavailable, R>) =>
  effect.pipe(
    Effect.catchTag("StorageUnavailable", () => Effect.succeed(refused(503)))
  );

/** Unauthenticated reads of the public bucket. They never touch the private bucket or D1. */
export const galleryRoutes = HttpRouter.addAll(
  Effect.gen(function* buildGalleryRoutes() {
    const gallery = yield* PublicGallery;

    const index = gallery.index.pipe(
      Effect.map((body) => found(body, "application/json", INDEX_MAX_AGE)),
      orUnavailable
    );

    // A page's path names its hash, so its bytes never change and a browser may keep it.
    const servePage = (list: GalleryListKey, file: string | undefined) =>
      Effect.gen(function* readPage() {
        const { number, sha256 } = PAGE_FILE.exec(file ?? "")?.groups ?? {};

        if (number === undefined || !isSha256(sha256)) {
          return refused(404);
        }

        const body = yield* gallery.page(list, Number(number), sha256);

        return body === null
          ? refused(404)
          : found(body, "application/json", IMMUTABLE);
      }).pipe(orUnavailable);

    const allPage = HttpRouter.params.pipe(
      Effect.flatMap(({ file }) => servePage("all", file))
    );

    const tagPage = HttpRouter.params.pipe(
      Effect.flatMap(({ file, tagId }) => {
        const id = Number(tagId);

        return ID_SEGMENT.test(tagId ?? "") && isTagId(id)
          ? servePage(tagListKey(id), file)
          : Effect.succeed(refused(404));
      })
    );

    const albumPage = HttpRouter.params.pipe(
      Effect.flatMap(({ albumId, file }) => {
        const id = Number(albumId);

        return ID_SEGMENT.test(albumId ?? "") && isAlbumId(id)
          ? servePage(albumListKey(id), file)
          : Effect.succeed(refused(404));
      })
    );

    const derivative = Effect.gen(function* serveDerivative() {
      const { file, photoId } = yield* HttpRouter.params;
      const { kind, sha256 } = DERIVATIVE_FILE.exec(file ?? "")?.groups ?? {};

      if (!isPhotoId(photoId) || !isDerivativeKind(kind) || !isSha256(sha256)) {
        return refused(404);
      }

      const body = yield* gallery.derivative(photoId, kind, sha256);

      return body === null
        ? refused(404)
        : found(body, "image/webp", IMMUTABLE);
    }).pipe(orUnavailable);

    return [
      HttpRouter.route("GET", "/gallery/v2/index.json", index),
      HttpRouter.route("GET", "/gallery/v2/all/:file", allPage),
      HttpRouter.route("GET", "/gallery/v2/tags/:tagId/:file", tagPage),
      HttpRouter.route("GET", "/gallery/v2/albums/:albumId/:file", albumPage),
      HttpRouter.route("GET", "/gallery/photos/:photoId/:file", derivative),
    ];
  })
);
