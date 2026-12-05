import * as Http from "alchemy/Http";
import { Effect, Layer } from "effect";
import type { Redacted } from "effect";
import { Digest } from "effect/crypto";
import { HttpApiBuilder } from "effect/http-api";

import { Albums } from "../photos/albums.ts";
import { Photos } from "../photos/photos.ts";
import type { PublicGallery } from "../photos/public-gallery.ts";
import { Publishing } from "../photos/publishing.ts";
import { Tags } from "../photos/tags.ts";
import { Api } from "./contract.ts";
import { galleryRoutes } from "./gallery-routes.ts";
import { ownerTokenAuth } from "./owner-auth.ts";
import { requestLog } from "./request-log.ts";

const PhotosHandlers = HttpApiBuilder.group(
  Api,
  "photos",
  Effect.fn(function* handlePhotos(handlers) {
    const photos = yield* Photos;
    const publishing = yield* Publishing;
    return handlers.handleAll({
      begin: ({ payload }) => photos.begin(payload.manifest),
      finalize: ({ params }) => photos.finalize(params.photoId),
      get: ({ params }) => photos.get(params.photoId),
      list: ({ query }) => photos.list(query),
      originalUpload: ({ params }) => photos.originalUpload(params.photoId),
      publish: ({ params, payload }) =>
        publishing.publish(params.photoId, payload),
      put: ({ headers, params, payload }) =>
        photos.store({
          body: payload,
          contentLength: headers["content-length"],
          kind: params.kind,
          photoId: params.photoId,
        }),
      unpublish: ({ params }) => publishing.unpublish(params.photoId),
    });
  })
);

const TagsHandlers = HttpApiBuilder.group(
  Api,
  "tags",
  Effect.fn(function* handleTags(handlers) {
    const tags = yield* Tags;
    return handlers.handleAll({
      create: ({ payload }) => tags.create(payload.label),
      list: () => tags.list,
      ofPhoto: ({ params }) => tags.ofPhoto(params.photoId),
      remove: ({ params }) => tags.remove(params.photoId, params.tagId),
      set: ({ params, payload }) => tags.set(params.photoId, payload.tagIds),
    });
  })
);

const AlbumsHandlers = HttpApiBuilder.group(
  Api,
  "albums",
  Effect.fn(function* handleAlbums(handlers) {
    const albums = yield* Albums;
    return handlers.handleAll({
      add: ({ params, payload }) => albums.add(params.albumId, payload.photoId),
      create: ({ payload }) => albums.create(payload.title),
      drop: ({ params }) => albums.drop(params.albumId, params.photoId),
      get: ({ params }) => albums.get(params.albumId),
      list: () => albums.list,
      order: ({ params, payload }) =>
        albums.order(params.albumId, payload.photoIds),
      remove: ({ params }) => albums.remove(params.albumId),
      rename: ({ params, payload }) =>
        albums.rename(params.albumId, payload.title),
    });
  })
);

/**
 * The owner's API and the public gallery routes on one router. The gallery
 * gets only its own layer, which reads only the public bucket.
 */
export const photosApp = <E, G>(
  owner: Layer.Layer<Photos | Publishing | Tags | Albums, E, Digest.Digest>,
  gallery: Layer.Layer<PublicGallery, G, Digest.Digest>,
  ownerToken: Redacted.Redacted<string>
) =>
  Layer.mergeAll(
    HttpApiBuilder.layer(Api).pipe(
      Layer.provide([PhotosHandlers, TagsHandlers, AlbumsHandlers]),
      Layer.provide([owner, ownerTokenAuth(ownerToken), requestLog])
    ),
    galleryRoutes.pipe(Layer.provide(gallery))
  ).pipe(Layer.provide([Digest.layerWebCrypto, Http.Platform]));
