import { DateTime, Effect, Layer, Logger, Redacted, Schema } from "effect";
import { Digest } from "effect/crypto";
import { HttpRouter } from "effect/http";
import { afterEach, expect, it } from "vitest";

import type { BeginRequest } from "../src/http/contract.ts";
import { photosApp } from "../src/http/handlers.ts";
import { Albums } from "../src/photos/albums.ts";
import { makeMemoryBlobs } from "../src/photos/blobs-memory.ts";
import {
  Album,
  AlbumPhotos,
  OriginalUpload,
  PHOTO_CAPTION_LIMIT,
  PHOTO_TITLE_LIMIT,
  PhotoPage,
  Published,
  Tag,
  variantKinds,
} from "../src/photos/domain.ts";
import type { PhotoDetails } from "../src/photos/domain.ts";
import { GalleryIndex, GalleryPage } from "../src/photos/gallery-manifest.ts";
import { Photos } from "../src/photos/photos.ts";
import { PublicGallery } from "../src/photos/public-gallery.ts";
import { Publishing } from "../src/photos/publishing.ts";
import { Tags } from "../src/photos/tags.ts";
import {
  declare,
  fixture,
  publicName,
  publicPath,
  validBodies,
} from "./support/fixture.ts";
import { migratedSqlite } from "./support/sqlite.ts";
import { testUploadUrls } from "./support/upload-urls.ts";

const TOKEN = "owner-token-for-tests-only-0123456789";
const ORIGIN = "http://photos.test";

const disposers: (() => Promise<void>)[] = [];

afterEach(async () => {
  await Promise.all(
    disposers.splice(0).map(async (dispose) => {
      await dispose();
    })
  );
});

const parse = async <
  S extends Schema.Top & { readonly DecodingServices: never },
>(
  schema: S,
  response: Response
): Promise<S["Type"]> =>
  Schema.decodeSync(Schema.fromJsonString(schema))(await response.text());

const RawGalleryPage = Schema.Struct({
  photos: Schema.Array(Schema.Record(Schema.String, Schema.Json)),
});

const serve = () => {
  const lines: string[] = [];

  const capture = Logger.make((options) => {
    lines.push(Logger.formatJson.log(options));
  });

  const privateBlobs = makeMemoryBlobs();
  const publicBlobs = makeMemoryBlobs();

  const owner = Layer.mergeAll(
    Photos.layer,
    Publishing.layer,
    Tags.layer,
    Albums.layer
  ).pipe(
    Layer.provide([
      privateBlobs.layer,
      publicBlobs.publicLayer,
      testUploadUrls,
      migratedSqlite,
    ])
  );

  const gallery = PublicGallery.layer.pipe(
    Layer.provide(publicBlobs.publicLayer)
  );

  const { dispose, handler } = HttpRouter.toWebHandler(
    Layer.merge(
      photosApp(owner, gallery, Redacted.make(TOKEN)),
      Logger.layer([capture])
    )
  );

  disposers.push(dispose);

  const call = async (
    path: string,
    init: RequestInit = {},
    token: string | null = TOKEN
  ) => {
    const headers = new Headers(init.headers);

    if (token !== null) {
      headers.set("authorization", `Bearer ${token}`);
    }

    return await handler(new Request(`${ORIGIN}${path}`, { ...init, headers }));
  };

  const statusOf = async (...args: Parameters<typeof call>) => {
    const response = await call(...args);

    return response.status;
  };

  const decodeOf = async <
    S extends Schema.Top & { readonly DecodingServices: never },
  >(
    schema: S,
    ...args: Parameters<typeof call>
  ): Promise<S["Type"]> => await parse(schema, await call(...args));

  const jsonOf = async (...args: Parameters<typeof call>) =>
    await decodeOf(Schema.Json, ...args);

  return { call, decodeOf, jsonOf, lines, statusOf };
};

const json = (body: typeof BeginRequest.Encoded): RequestInit => ({
  body: JSON.stringify(body),
  headers: { "content-type": "application/json" },
  method: "POST",
});

const put = (body: Uint8Array): RequestInit => ({
  body: Uint8Array.from(body),
  headers: {
    "content-length": String(body.length),
    "content-type": "application/octet-stream",
  },
  method: "PUT",
});

const photo = async (seed?: number) =>
  await Effect.runPromise(
    (seed === undefined ? fixture : declare(validBodies(seed))).pipe(
      Effect.provide(Digest.layerWebCrypto)
    )
  );

const post = (body?: typeof PhotoDetails.Encoded): RequestInit =>
  body === undefined
    ? { method: "POST" }
    : {
        body: JSON.stringify(body),
        headers: { "content-type": "application/json" },
        method: "POST",
      };

type Call = ReturnType<typeof serve>["call"];

const uploadDraft = async (call: Call, seed?: number) => {
  const declared = await photo(seed);
  const { bodies, manifest, photoId } = declared;
  await call("/v1/photos", json({ manifest, photoId }));

  for (const kind of variantKinds) {
    // oxlint-disable-next-line no-await-in-loop -- uploads in order keep the test readable
    await call(`/v1/photos/${photoId}/${kind}`, put(bodies[kind]));
  }

  const finalized = await call(`/v1/photos/${photoId}/finalize`, post());
  expect(finalized.status).toBe(200);

  return declared;
};

const publicHeaders = (response: Response) => ({
  cacheControl: response.headers.get("cache-control"),
  cors: response.headers.get("access-control-allow-origin"),
  type: response.headers.get("content-type"),
});

it("rejects a missing or wrong bearer token with 401 Unauthorized", async () => {
  const { call } = serve();
  const { photoId } = await photo();

  const responses = await Promise.all(
    [null, "x".repeat(TOKEN.length)].map(
      async (token) => await call(`/v1/photos/${photoId}`, {}, token)
    )
  );

  for (const response of responses) {
    expect(response.status).toBe(401);
  }

  const bodies = await Promise.all(
    responses.map(async (response) => await parse(Schema.Json, response))
  );

  expect(bodies).toEqual([{ _tag: "Unauthorized" }, { _tag: "Unauthorized" }]);
});

it("rejects a photoId that is not the original's sha256 with 400", async () => {
  const { call } = serve();
  const { manifest } = await photo();

  const response = await call(
    "/v1/photos",
    json({ manifest, photoId: "b".repeat(64) })
  );

  expect(response.status).toBe(400);
  const malformed = await call("/v1/photos/not-a-hash");
  expect(malformed.status).toBe(400);
});

it("uploads every object over HTTP and finalizes the photo into a draft", async () => {
  const { call } = serve();
  const { bodies, manifest, photoId } = await photo();

  const begun = await call("/v1/photos", json({ manifest, photoId }));
  expect(begun.status).toBe(200);
  expect(await begun.json()).toMatchObject({
    _tag: "Uploading",
    missing: variantKinds,
  });

  const stored = await Promise.all(
    variantKinds.map(
      async (kind) =>
        await call(`/v1/photos/${photoId}/${kind}`, put(bodies[kind]))
    )
  );

  expect(stored.map((response) => response.status)).toEqual(
    variantKinds.map(() => 204)
  );

  const finalized = await call(`/v1/photos/${photoId}/finalize`, {
    method: "POST",
  });

  expect(finalized.status).toBe(200);
  const draft: unknown = await finalized.json();
  expect(draft).toMatchObject({ _tag: "Draft", manifest, photoId });

  const again = await call(`/v1/photos/${photoId}/finalize`, {
    method: "POST",
  });

  expect(await again.json()).toEqual(draft);
});

it("answers a body with the wrong hash with 422 HashMismatch", async () => {
  const { call } = serve();
  const { bodies, manifest, photoId } = await photo();
  await call("/v1/photos", json({ manifest, photoId }));
  const tampered = Uint8Array.from(bodies.w480);
  tampered[tampered.length - 1] = 0xff - (tampered.at(-1) ?? 0);

  const response = await call(`/v1/photos/${photoId}/w480`, put(tampered));
  expect(response.status).toBe(422);
  expect(await response.json()).toEqual({ _tag: "HashMismatch", kind: "w480" });
});

it("logs one request line per call with the operation and outcome, and never the token", async () => {
  const { call, lines } = serve();
  const { photoId } = await photo();
  await call(`/v1/photos/${photoId}`);

  const requests = lines.filter((line) => line.includes('"request"'));
  expect(requests).toHaveLength(1);
  expect(JSON.parse(requests[0] ?? "{}")).toMatchObject({
    annotations: { operation: "photos.get", photoId },
    message: ["request", { outcome: "PhotoNotFound" }],
  });
  expect(lines.join("\n")).not.toContain(TOKEN);
});

it("serves an index with no pages to anyone before the first publish, not a 404", async () => {
  const { call } = serve();
  const response = await call("/gallery/v2/index.json", {}, null);
  expect(response.status).toBe(200);
  expect(publicHeaders(response)).toEqual({
    cacheControl: "public, max-age=60",
    cors: "*",
    type: "application/json",
  });
  expect(await response.json()).toMatchObject({
    lists: { all: { pageCount: 0, pages: [], photoCount: 0 } },
    version: 2,
  });
});

it("publishes a draft, serves the gallery index, its page and the derivatives without a token, and unpublishes it", async () => {
  const { call, decodeOf, jsonOf, statusOf } = serve();
  const { bodies, manifest, photoId } = await uploadDraft(call);

  const details = {
    alt: "Fog",
    capturedAt: "2026-10-03T07:12:00",
    film: "HP5",
  };

  const published = await call(`/v1/photos/${photoId}/publish`, post(details));
  expect(published.status).toBe(200);
  const view: unknown = await published.json();
  expect(view).toMatchObject({ _tag: "Published", details, photoId });
  const again = await call(`/v1/photos/${photoId}/publish`, post(details));
  expect(await again.json()).toEqual(view);

  const index = await decodeOf(
    GalleryIndex,
    "/gallery/v2/index.json",
    {},
    null
  );

  expect(index.lists.all).toMatchObject({ pageCount: 1, photoCount: 1 });
  const [pagePath] = index.lists.all.pages;
  const page = await call(`/gallery/${pagePath}`, {}, null);
  expect(page.status).toBe(200);
  expect(publicHeaders(page)).toEqual({
    cacheControl: "public, max-age=31536000, immutable",
    cors: "*",
    type: "application/json",
  });
  const listed = await parse(GalleryPage, page);
  expect(listed.photos).toHaveLength(1);
  const path = listed.photos[0]?.sizes.w480.path;
  expect(path).toBe(publicPath(manifest, "w480"));

  const image = await call(`/gallery/${path}`, {}, null);
  expect(image.status).toBe(200);
  expect(publicHeaders(image)).toEqual({
    cacheControl: "public, max-age=31536000, immutable",
    cors: "*",
    type: "image/webp",
  });
  expect(new Uint8Array(await image.arrayBuffer())).toEqual(bodies.w480);

  const unpublished = await call(`/v1/photos/${photoId}/unpublish`, post());
  expect(unpublished.status).toBe(200);
  expect(await unpublished.json()).toMatchObject({ _tag: "Draft", photoId });
  expect(await jsonOf("/gallery/v2/index.json", {}, null)).toMatchObject({
    lists: { all: { pages: [], photoCount: 0 } },
  });
  // The page path names its bytes, so once the gallery changes it is gone, never different.
  expect(await statusOf(`/gallery/${pagePath}`, {}, null)).toBe(404);
  const gone = await call(`/gallery/${path}`, {}, null);
  expect(gone.status).toBe(404);
  expect(gone.headers.get("cache-control")).toBe("no-store");

  // Published again, the photo has new paths, and the old one stays gone.
  await call(`/v1/photos/${photoId}/publish`, post(details));

  const relisted = await decodeOf(
    GalleryIndex,
    "/gallery/v2/index.json",
    {},
    null
  );

  const newPage = await decodeOf(
    GalleryPage,
    `/gallery/${relisted.lists.all.pages[0]}`,
    {},
    null
  );

  const newPath = newPage.photos[0]?.sizes.w480.path;
  // The second publish of a draft comes after one publish, its repeat and an unpublish.
  expect(newPath).toBe(publicPath(manifest, "w480", 4));
  const newImage = await call(`/gallery/${newPath}`, {}, null);
  expect(new Uint8Array(await newImage.arrayBuffer())).toEqual(bodies.w480);
  expect(await statusOf(`/gallery/${path}`, {}, null)).toBe(404);
});

it("never serves an original, a draft's derivative, or a path outside the derivative scheme", async () => {
  const { call, statusOf } = serve();
  const draft = await uploadDraft(call, 1);
  const shown = await uploadDraft(call, 2);
  await call(`/v1/photos/${shown.photoId}/publish`, post({}));

  const paths = [
    `/gallery/photos/${shown.photoId}/original-${shown.manifest.original.sha256}.webp`,
    `/gallery/photos/${shown.photoId}/original-${shown.manifest.original.sha256}`,
    `/gallery/${publicPath(draft.manifest, "w480")}`,
    `/gallery/photos/${draft.photoId}/w480-${draft.manifest.w480.sha256}.webp`,
    `/gallery/photos/${shown.photoId}/w480-${publicName(shown.manifest, "w480")}`,
    `/gallery/photos/${shown.photoId}/w480-${publicName(shown.manifest, "w1200")}.webp`,
    "/gallery/photos/not-a-photo/w480-x.webp",
    "/gallery/v1.json",
    `/gallery/v2/all/page-0-${"a".repeat(64)}.json`,
    `/gallery/v2/all/page-1-${"a".repeat(64)}.json`,
    "/gallery/v2/all/page-1-x.json",
  ];

  const statuses = await Promise.all(
    paths.map(async (path) => await statusOf(path, {}, null))
  );

  expect(statuses).toEqual(paths.map(() => 404));

  const shownImage = await call(
    `/gallery/${publicPath(shown.manifest, "w480")}`,
    {},
    null
  );

  expect(shownImage.status).toBe(200);
});

it("guards publish and unpublish with the owner token, the photo's state and the details' limits", async () => {
  const { call } = serve();
  const draft = await uploadDraft(call, 1);
  const uploading = await photo(2);
  await call(
    "/v1/photos",
    json({ manifest: uploading.manifest, photoId: uploading.photoId })
  );

  const anonymous = await call(
    `/v1/photos/${draft.photoId}/publish`,
    post({}),
    null
  );

  expect(anonymous.status).toBe(401);

  const notDraft = await call(
    `/v1/photos/${uploading.photoId}/publish`,
    post({})
  );

  expect(notDraft.status).toBe(409);
  expect(await notDraft.json()).toEqual({
    _tag: "PhotoNotDraft",
    photoId: uploading.photoId,
  });

  const unpublishing = await call(
    `/v1/photos/${uploading.photoId}/unpublish`,
    post()
  );

  expect(unpublishing.status).toBe(409);

  const tooLong = await call(
    `/v1/photos/${draft.photoId}/publish`,
    post({ alt: "a".repeat(301) })
  );

  expect(tooLong.status).toBe(400);

  const longest = await call(
    `/v1/photos/${draft.photoId}/publish`,
    post({
      alt: "a".repeat(300),
      capturedAt: "c".repeat(40),
      film: "f".repeat(64),
    })
  );

  expect(longest.status).toBe(200);

  const unpublishedDraft = await call(
    `/v1/photos/${draft.photoId}/unpublish`,
    post(),
    null
  );

  expect(unpublishedDraft.status).toBe(401);
});

it("publishes every shooting detail to the gallery, drops keys outside the allowlist, and refuses a wrong type", async () => {
  const { call, decodeOf } = serve();
  const { photoId } = await uploadDraft(call);

  const shooting = {
    camera: "FUJIFILM X-T5",
    exposure: { denominator: 250, numerator: 1 },
    fNumber: 2.8,
    focalLengthMm: 85,
    iso: 400,
    lens: "XF56mmF1.2 R WR",
  };

  const published = await call(`/v1/photos/${photoId}/publish`, {
    body: JSON.stringify({
      ...shooting,
      gps: { latitude: 37.8, longitude: -122.4 },
      serialNumber: "5CA12345",
    }),
    headers: { "content-type": "application/json" },
    method: "POST",
  });

  expect(published.status).toBe(200);
  const view = await parse(Published, published);
  expect(view.details).toEqual(shooting);

  const index = await decodeOf(
    GalleryIndex,
    "/gallery/v2/index.json",
    {},
    null
  );

  const [pagePath] = index.lists.all.pages;
  const page = await call(`/gallery/${pagePath}`, {}, null);
  const text = await page.text();

  const [listed] = Schema.decodeSync(Schema.fromJsonString(RawGalleryPage))(
    text
  ).photos;

  expect(listed).toBeDefined();
  expect(Object.keys(listed ?? {}).toSorted()).toEqual(
    [...Object.keys(shooting), "id", "publishedAt", "sizes"].toSorted()
  );
  expect(listed).toMatchObject(shooting);
  expect(text).not.toMatch(/gps|latitude|serial/iu);

  const wrong = await Promise.all(
    [
      { iso: "400" },
      { iso: 0 },
      { iso: 1.5 },
      { exposure: "1/250" },
      { exposure: { denominator: 0, numerator: 1 } },
      { fNumber: -2.8 },
      { focalLengthMm: "85 mm" },
      { camera: "c".repeat(101) },
      { lens: 35 },
    ].map(async (body) => {
      const response = await call(`/v1/photos/${photoId}/publish`, {
        body: JSON.stringify(body),
        headers: { "content-type": "application/json" },
        method: "POST",
      });

      return response.status;
    })
  );

  expect(wrong).toEqual(wrong.map(() => 400));
});

it("publishes a title and caption to the gallery as given, takes them away on unpublish, and refuses one over its limit", async () => {
  const { call, decodeOf } = serve();
  const { photoId } = await uploadDraft(call);

  const words = {
    caption: `<script>alert("tide")</script>\nThe harbour wall at low tide.`,
    title: "Low tide, Alfama",
  };

  const longest = {
    caption: "c".repeat(PHOTO_CAPTION_LIMIT),
    title: "t".repeat(PHOTO_TITLE_LIMIT),
  };

  const listedPhotos = async () => {
    const index = await decodeOf(
      GalleryIndex,
      "/gallery/v2/index.json",
      {},
      null
    );

    const pages = await Promise.all(
      index.lists.all.pages.map(
        async (page) =>
          await decodeOf(GalleryPage, `/gallery/${page}`, {}, null)
      )
    );

    return pages.flatMap((page) => page.photos);
  };

  const atLimit = await call(`/v1/photos/${photoId}/publish`, post(longest));
  expect(atLimit.status).toBe(200);
  const published = await call(`/v1/photos/${photoId}/publish`, post(words));
  expect(published.status).toBe(200);
  const view = await parse(Published, published);
  expect(view.details).toEqual(words);
  const [listed] = await listedPhotos();
  expect(listed).toMatchObject({ ...words, id: photoId });

  const refused = await Promise.all(
    [
      { title: "t".repeat(PHOTO_TITLE_LIMIT + 1) },
      { caption: "c".repeat(PHOTO_CAPTION_LIMIT + 1) },
      // Each emoji is two UTF-16 units, as JavaScript and the Rust client count them.
      { title: "📷".repeat(PHOTO_TITLE_LIMIT / 2 + 1) },
      { title: 7 },
      { caption: ["a"] },
    ].map(async (body) => {
      const response = await call(`/v1/photos/${photoId}/publish`, {
        body: JSON.stringify(body),
        headers: { "content-type": "application/json" },
        method: "POST",
      });

      return response.status;
    })
  );

  expect(refused).toEqual(refused.map(() => 400));
  const [unchanged] = await listedPhotos();
  expect(unchanged).toMatchObject(words);

  await call(`/v1/photos/${photoId}/unpublish`, post());
  expect(await listedPhotos()).toEqual([]);
  const views = await decodeOf(PhotoPage, "/v1/photos");
  expect(views.photos).toHaveLength(1);
  expect(views.photos[0]?._tag).toBe("Draft");
  expect("details" in (views.photos[0] ?? {})).toBe(false);
});

it("lists photos one page at a time and refuses a limit outside 1 to 200", async () => {
  const { call, decodeOf, statusOf } = serve();
  const ids = [];

  for (const seed of [1, 2, 3]) {
    // oxlint-disable-next-line no-await-in-loop -- each photo is declared in turn
    const { manifest, photoId } = await photo(seed);
    // oxlint-disable-next-line no-await-in-loop -- each photo is declared in turn
    await call("/v1/photos", json({ manifest, photoId }));
    ids.push(photoId);
  }

  ids.sort();

  const first = await decodeOf(PhotoPage, "/v1/photos?limit=2");
  expect(first.photos.map((view) => view.photoId)).toEqual(ids.slice(0, 2));
  expect(first.next).toBe(ids[1]);

  const second = await decodeOf(
    PhotoPage,
    `/v1/photos?limit=2&after=${first.next}`
  );

  expect(second).toMatchObject({ next: null, photos: [{ photoId: ids[2] }] });
  const all = await decodeOf(PhotoPage, "/v1/photos");
  expect(all.photos).toHaveLength(3);

  const refused = await Promise.all(
    ["?limit=0", "?limit=201", "?limit=two", "?after=nope"].map(
      async (query) => await statusOf(`/v1/photos${query}`)
    )
  );

  expect(refused).toEqual([400, 400, 400, 400]);
  expect(await statusOf("/v1/photos", {}, null)).toBe(401);
});

it("signs an original upload for the owner only, and only while the photo is uploading", async () => {
  const { call, decodeOf, jsonOf, statusOf } = serve();
  const { manifest, photoId } = await photo();
  const path = `/v1/photos/${photoId}/original/upload-url`;

  expect(await statusOf(path, post(), null)).toBe(401);
  expect(await jsonOf(path, post())).toMatchObject({
    _tag: "PhotoNotFound",
  });

  await call("/v1/photos", json({ manifest, photoId }));
  const upload = await decodeOf(OriginalUpload, path, post());
  expect(upload).toMatchObject({
    headers: { "content-length": String(manifest.original.bytes) },
    method: "PUT",
  });
  expect(new URL(upload.url).pathname).toBe(
    `/private/photos/${photoId}/original-${manifest.original.sha256}`
  );
  expect(DateTime.toEpochMillis(upload.expiresAt)).toBeGreaterThan(Date.now());

  await uploadDraft(call);
  expect(await jsonOf(path, post())).toMatchObject({
    _tag: "PhotoAlreadyDraft",
  });
});

const sendJson = (
  method: string,
  body:
    | { readonly label?: string }
    | { readonly tagIds: readonly number[] }
    | { readonly title: string }
    | { readonly photoId: string }
    | { readonly photoIds: readonly string[] }
): RequestInit => ({
  body: JSON.stringify(body),
  headers: { "content-type": "application/json" },
  method,
});

it("makes one tag per label over HTTP, lists tags, and refuses an empty or long label with 400", async () => {
  const { decodeOf, jsonOf, statusOf } = serve();

  const street = await decodeOf(
    Tag,
    "/v1/tags",
    sendJson("POST", { label: "  Street \n Photos " })
  );

  expect(street.label).toBe("Street Photos");
  expect(
    await jsonOf("/v1/tags", sendJson("POST", { label: "STREET photos" }))
  ).toEqual(street);
  const film = await jsonOf("/v1/tags", sendJson("POST", { label: "film" }));
  expect(await jsonOf("/v1/tags")).toEqual({ tags: [film, street] });

  expect(await statusOf("/v1/tags", sendJson("POST", { label: " \t " }))).toBe(
    400
  );
  expect(
    await statusOf("/v1/tags", sendJson("POST", { label: "x".repeat(65) }))
  ).toBe(400);
  expect(await statusOf("/v1/tags", sendJson("POST", {}))).toBe(400);
});

it("sets, reads and removes a photo's tags over HTTP, and answers 404 for an unknown photo or tag", async () => {
  const { call, decodeOf, jsonOf, statusOf } = serve();
  const { photoId } = await uploadDraft(call);

  const sea = await decodeOf(
    Tag,
    "/v1/tags",
    sendJson("POST", { label: "sea" })
  );

  const fog = await decodeOf(
    Tag,
    "/v1/tags",
    sendJson("POST", { label: "fog" })
  );

  expect(
    await jsonOf(
      `/v1/photos/${photoId}/tags`,
      sendJson("PUT", { tagIds: [sea.id, fog.id] })
    )
  ).toEqual({ photoId, tags: [fog, sea] });
  expect(await jsonOf(`/v1/photos/${photoId}/tags`)).toEqual({
    photoId,
    tags: [fog, sea],
  });
  expect(
    await jsonOf(`/v1/photos/${photoId}/tags/${fog.id}`, { method: "DELETE" })
  ).toEqual({ photoId, tags: [sea] });

  const unknownTag = await call(
    `/v1/photos/${photoId}/tags`,
    sendJson("PUT", { tagIds: [987_654] })
  );

  expect(unknownTag.status).toBe(404);
  expect(await unknownTag.json()).toEqual({
    _tag: "TagNotFound",
    tagIds: [987_654],
  });
  const missing = "e".repeat(64);
  expect(
    await statusOf(
      `/v1/photos/${missing}/tags`,
      sendJson("PUT", { tagIds: [sea.id] })
    )
  ).toBe(404);
  expect(
    await statusOf(`/v1/photos/${photoId}/tags/0`, { method: "DELETE" })
  ).toBe(400);
});

it("refuses every tag call without the owner token, and changes nothing", async () => {
  const { call, decodeOf, jsonOf, statusOf } = serve();
  const { photoId } = await uploadDraft(call);

  const sea = await decodeOf(
    Tag,
    "/v1/tags",
    sendJson("POST", { label: "sea" })
  );

  const calls: [string, RequestInit][] = [
    ["/v1/tags", sendJson("POST", { label: "intruder" })],
    ["/v1/tags", {}],
    [`/v1/photos/${photoId}/tags`, {}],
    [`/v1/photos/${photoId}/tags`, sendJson("PUT", { tagIds: [sea.id] })],
    [`/v1/photos/${photoId}/tags/${sea.id}`, { method: "DELETE" }],
  ];

  const statuses = await Promise.all(
    calls.map(async ([path, init]) => await statusOf(path, init, null))
  );

  expect(statuses).toEqual([401, 401, 401, 401, 401]);
  expect(await jsonOf("/v1/tags")).toEqual({ tags: [sea] });
  expect(await jsonOf(`/v1/photos/${photoId}/tags`)).toEqual({
    photoId,
    tags: [],
  });
});

it("serves a published photo's tag list to anyone, and no draft's tag in any list or count", async () => {
  const { call, decodeOf } = serve();
  const shown = await uploadDraft(call, 1);
  const hidden = await uploadDraft(call, 2);

  const sea = await decodeOf(
    Tag,
    "/v1/tags",
    sendJson("POST", { label: "Sea" })
  );

  const fog = await decodeOf(
    Tag,
    "/v1/tags",
    sendJson("POST", { label: "Fog" })
  );

  await call(`/v1/photos/${shown.photoId}/publish`, post({}));
  await call(
    `/v1/photos/${shown.photoId}/tags`,
    sendJson("PUT", { tagIds: [sea.id] })
  );
  await call(
    `/v1/photos/${hidden.photoId}/tags`,
    sendJson("PUT", { tagIds: [sea.id, fog.id] })
  );

  const index = await decodeOf(
    GalleryIndex,
    "/gallery/v2/index.json",
    {},
    null
  );

  expect(Object.keys(index.lists).toSorted()).toEqual([
    "all",
    `tags/${sea.id}`,
  ]);
  const list = index.lists[`tags/${sea.id}`];
  expect(list).toMatchObject({ label: "Sea", pageCount: 1, photoCount: 1 });
  const firstPage = list?.pages[0];
  expect(firstPage).toBeDefined();
  const page = await call(`/gallery/${firstPage}`, {}, null);
  expect(page.status).toBe(200);
  expect(publicHeaders(page)).toEqual({
    cacheControl: "public, max-age=31536000, immutable",
    cors: "*",
    type: "application/json",
  });
  const { photos } = await parse(GalleryPage, page);
  expect(photos.map((listed) => listed.id)).toEqual([shown.photoId]);

  const [, file] = /\/(?<file>page-[^/]+)$/u.exec(firstPage ?? "") ?? [];

  for (const path of [
    `/gallery/v2/tags/${fog.id}/${file}`,
    `/gallery/v2/tags/0${sea.id}/${file}`,
    `/gallery/v2/tags/x/${file}`,
    `/gallery/v2/tags/${sea.id}/page-1.json`,
  ]) {
    // oxlint-disable-next-line no-await-in-loop -- one path at a time keeps a failure readable
    const refused = await call(path, {}, null);
    expect(refused.status, path).toBe(404);
  }
});

it("makes, renames, fills, orders and empties an album over HTTP, and refuses a duplicate member, a mismatched order and a taken title", async () => {
  const { call, decodeOf, jsonOf, statusOf } = serve();
  const a = await uploadDraft(call, 1);
  const b = await uploadDraft(call, 2);

  const album = await decodeOf(
    Album,
    "/v1/albums",
    sendJson("POST", { title: "Walks" })
  );

  expect(album).toMatchObject({ photoCount: 0, title: "Walks" });
  expect(
    await jsonOf("/v1/albums", sendJson("POST", { title: " WALKS " }))
  ).toEqual(album);

  const other = await decodeOf(
    Album,
    "/v1/albums",
    sendJson("POST", { title: "Fog" })
  );

  expect(await jsonOf("/v1/albums")).toEqual({ albums: [other, album] });

  const path = `/v1/albums/${album.id}`;
  await call(`${path}/photos`, sendJson("POST", { photoId: a.photoId }));
  expect(
    await jsonOf(`${path}/photos`, sendJson("POST", { photoId: b.photoId }))
  ).toEqual({ id: album.id, photoIds: [a.photoId, b.photoId], title: "Walks" });

  const twice = await call(
    `${path}/photos`,
    sendJson("POST", { photoId: a.photoId })
  );

  expect(twice.status).toBe(409);
  expect(await twice.json()).toMatchObject({ _tag: "AlbumPhotoAlreadyMember" });

  expect(
    await jsonOf(
      `${path}/order`,
      sendJson("PUT", { photoIds: [b.photoId, a.photoId] })
    )
  ).toMatchObject({ photoIds: [b.photoId, a.photoId] });
  const reread = await decodeOf(AlbumPhotos, path);
  expect(reread.photoIds).toEqual([b.photoId, a.photoId]);

  const mismatch = await call(
    `${path}/order`,
    sendJson("PUT", { photoIds: [b.photoId] })
  );

  expect(mismatch.status).toBe(422);
  expect(await mismatch.json()).toMatchObject({
    _tag: "AlbumOrderMismatch",
    missing: [a.photoId],
  });

  expect(
    await jsonOf(path, sendJson("PATCH", { title: "Long walks" }))
  ).toMatchObject({ photoCount: 2, title: "Long walks" });
  expect(await statusOf(path, sendJson("PATCH", { title: "fog" }))).toBe(409);
  expect(await statusOf(path, sendJson("PATCH", { title: " " }))).toBe(400);

  expect(
    await jsonOf(`${path}/photos/${b.photoId}`, { method: "DELETE" })
  ).toMatchObject({ photoIds: [a.photoId] });
  expect(await statusOf(path, { method: "DELETE" })).toBe(204);
  expect(await statusOf(path)).toBe(404);
  expect(await statusOf("/v1/albums/0")).toBe(400);
  expect(
    await statusOf("/v1/albums", sendJson("POST", { title: "x".repeat(101) }))
  ).toBe(400);
});

it("refuses every album call without the owner token, and changes nothing", async () => {
  const { call, decodeOf, jsonOf, statusOf } = serve();
  const { photoId } = await uploadDraft(call);

  const album = await decodeOf(
    Album,
    "/v1/albums",
    sendJson("POST", { title: "Walks" })
  );

  await call(`/v1/albums/${album.id}/photos`, sendJson("POST", { photoId }));
  const path = `/v1/albums/${album.id}`;

  const calls: [string, RequestInit][] = [
    ["/v1/albums", sendJson("POST", { title: "intruder" })],
    ["/v1/albums", {}],
    [path, {}],
    [path, sendJson("PATCH", { title: "renamed" })],
    [path, { method: "DELETE" }],
    [`${path}/photos`, sendJson("POST", { photoId })],
    [`${path}/photos/${photoId}`, { method: "DELETE" }],
    [`${path}/order`, sendJson("PUT", { photoIds: [photoId] })],
  ];

  const statuses = await Promise.all(
    calls.map(async ([target, init]) => await statusOf(target, init, null))
  );

  expect(statuses).toEqual(calls.map(() => 401));
  expect(await jsonOf("/v1/albums")).toEqual({
    albums: [{ ...album, photoCount: 1 }],
  });
  const kept = await decodeOf(AlbumPhotos, path);
  expect(kept.photoIds).toEqual([photoId]);
});

it("serves an album's published photos to anyone in album order, and no draft member or draft-only album", async () => {
  const { call, decodeOf } = serve();
  const older = await uploadDraft(call, 1);
  const newer = await uploadDraft(call, 2);
  const hidden = await uploadDraft(call, 3);

  for (const [{ photoId }, capturedAt] of [
    [older, "2026-10-01T09:00:00"],
    [newer, "2026-10-02T09:00:00"],
  ] as const) {
    // oxlint-disable-next-line no-await-in-loop -- publishes in order keep the test readable
    await call(`/v1/photos/${photoId}/publish`, post({ capturedAt }));
  }

  const album = await decodeOf(
    Album,
    "/v1/albums",
    sendJson("POST", { title: "Coast" })
  );

  const secret = await decodeOf(
    Album,
    "/v1/albums",
    sendJson("POST", { title: "Secret" })
  );

  for (const { photoId } of [older, hidden, newer]) {
    // oxlint-disable-next-line no-await-in-loop -- members in order keep the test readable
    await call(`/v1/albums/${album.id}/photos`, sendJson("POST", { photoId }));
  }

  await call(
    `/v1/albums/${secret.id}/photos`,
    sendJson("POST", { photoId: hidden.photoId })
  );

  const index = await decodeOf(
    GalleryIndex,
    "/gallery/v2/index.json",
    {},
    null
  );

  expect(Object.keys(index.lists).toSorted()).toEqual([
    `albums/${album.id}`,
    "all",
  ]);
  const list = index.lists[`albums/${album.id}`];
  expect(list).toMatchObject({ pageCount: 1, photoCount: 2, title: "Coast" });
  expect(list?.cover.path).toContain(older.photoId);
  expect(JSON.stringify(index)).not.toContain(hidden.photoId);
  expect(JSON.stringify(index)).not.toContain("Secret");
  const firstPage = list?.pages[0];
  expect(firstPage).toBeDefined();
  const page = await call(`/gallery/${firstPage}`, {}, null);
  expect(page.status).toBe(200);
  expect(publicHeaders(page)).toEqual({
    cacheControl: "public, max-age=31536000, immutable",
    cors: "*",
    type: "application/json",
  });
  const { photos } = await parse(GalleryPage, page);
  expect(photos.map((listed) => listed.id)).toEqual([
    older.photoId,
    newer.photoId,
  ]);

  const [, file] = /\/(?<file>page-[^/]+)$/u.exec(firstPage ?? "") ?? [];

  for (const path of [
    `/gallery/v2/albums/${secret.id}/${file}`,
    `/gallery/v2/albums/0${album.id}/${file}`,
    `/gallery/v2/albums/x/${file}`,
    `/gallery/v2/albums/${album.id}/page-1.json`,
  ]) {
    // oxlint-disable-next-line no-await-in-loop -- one path at a time keeps a failure readable
    const refused = await call(path, {}, null);
    expect(refused.status, path).toBe(404);
  }
});
