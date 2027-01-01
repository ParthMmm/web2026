# Photo API

[Issue #7](https://github.com/ParthMmm/web2026/issues/7) and PAL-858, PAL-854, PAL-2204. The desktop uploads one photo, an original and three WebP derivatives, as a verified private draft. The original goes straight to R2 through a presigned URL; the derivatives go through the Worker. The owner then publishes the draft to the public gallery, or unpublishes it.

## Calls

Every owner call needs `Authorization: Bearer <OWNER_TOKEN>`. Every call is safe to repeat.

| Call | Route | Result |
| --- | --- | --- |
| `photos.begin` | `POST /v1/photos` with `{ manifest, photoId }` | The photo's view. A new photo is `Uploading` and lists the missing objects |
| `photos.list` | `GET /v1/photos?after=<photoId>&limit=<1..200>` | `{ photos, next }`, in photo ID order. `limit` defaults to 100. Pass `next` as `after` until it is `null` |
| `photos.get` | `GET /v1/photos/{photoId}` | The photo's view |
| `photos.originalUpload` | `POST /v1/photos/{photoId}/original/upload-url` | `{ url, method, headers, expiresAt }`: a presigned R2 PUT for the original. `PhotoAlreadyDraft` (409) once the photo is past upload |
| `photos.put` | `PUT /v1/photos/{photoId}/{kind}` with the raw bytes and `Content-Length` | 204. For derivatives, and for an original of at most 100 MB |
| `photos.finalize` | `POST /v1/photos/{photoId}/finalize` | `Draft` view, or the view of a photo that is already past upload |
| `photos.publish` | `POST /v1/photos/{photoId}/publish` with `{ title?, caption?, alt?, capturedAt?, film?, iso?, exposure?, fNumber?, focalLengthMm?, camera?, lens? }` | `Published` view |
| `photos.unpublish` | `POST /v1/photos/{photoId}/unpublish` | `Draft` view |
| `tags.create` | `POST /v1/tags` with `{ label }` | `{ id, label }`. A label that matches an existing tag returns that tag |
| `tags.list` | `GET /v1/tags` | `{ tags }`, in label order without case |
| `tags.ofPhoto` | `GET /v1/photos/{photoId}/tags` | `{ photoId, tags }` |
| `tags.set` | `PUT /v1/photos/{photoId}/tags` with `{ tagIds }` | `{ photoId, tags }`. The photo carries exactly these tags. `TagNotFound` (404) names any unknown ID |
| `tags.remove` | `DELETE /v1/photos/{photoId}/tags/{tagId}` | `{ photoId, tags }` |
| `albums.create` | `POST /v1/albums` with `{ title }` | `{ id, title, photoCount }`. A title that matches an existing album returns that album |
| `albums.list` | `GET /v1/albums` | `{ albums }`, in title order without case |
| `albums.get` | `GET /v1/albums/{albumId}` | `{ id, title, photoIds }`, in album order, drafts included |
| `albums.rename` | `PATCH /v1/albums/{albumId}` with `{ title }` | `{ id, title, photoCount }`. `AlbumTitleTaken` (409) when another album has the title |
| `albums.remove` | `DELETE /v1/albums/{albumId}` | 204. The photos stay. Removing an album that is gone also answers 204 |
| `albums.add` | `POST /v1/albums/{albumId}/photos` with `{ photoId }` | `{ id, title, photoIds }`, the photo last. `AlbumPhotoAlreadyMember` (409) when it is there; `AlbumFull` (409) at 2,000 photos |
| `albums.drop` | `DELETE /v1/albums/{albumId}/photos/{photoId}` | `{ id, title, photoIds }`; the photos after it move up |
| `albums.order` | `PUT /v1/albums/{albumId}/order` with `{ photoIds }` | `{ id, title, photoIds }`. `photoIds` names every member once; `AlbumOrderMismatch` (422) lists each `duplicate`, `extra` and `missing` ID otherwise |

A view is one of `Uploading`, `Draft`, `Published` or `Unpublishing`. `Published` adds `publishedAt` and `details`. `Unpublishing` means public removal started and has not finished; another `unpublish` finishes it. `publish` and `unpublish` answer `PhotoNotDraft` (409) while the photo is `Uploading`. `publish` also answers it when a later `unpublish` or reopen overtook it and the photo is no longer `Published`.

`publish` details are all optional: `title` up to 120 and `caption` up to 1,000 (UTF-16 units, as a JavaScript string's `length` counts them; the site shows both as plain text), `alt` up to 300 characters, `capturedAt` up to 40 (the camera's local date-time, with no zone), `film` up to 64, and the shooting details read from EXIF. These are `iso` (a whole number), `exposure` (`{ numerator, denominator }`, whole numbers of a second, such as `1/250`), `fNumber` and `focalLengthMm` (positive numbers), and `camera` and `lens` (up to 100 characters each). Integers stop at 4,294,967,295, the EXIF limit. The schema drops any other key, so nothing outside this list reaches the gallery. Publishing a published photo again replaces its details and keeps its first `publishedAt`.

`begin` with a new manifest for a `Draft` reopens it for upload, so the desktop can send re-rendered derivatives. Objects it already holds under the new manifest count as uploaded. The next `finalize` removes the objects of the old manifest. `begin` with a new manifest for a `Published` or `Unpublishing` photo answers `PhotoManifestConflict`; unpublish it first.

`photoId` is the SHA-256 of the original. The manifest declares the size and SHA-256 of each object, and the width and height of each derivative. `kind` is `original`, `w480`, `w1200` or `w2400`. An original may be up to 5 GB, the most R2 takes in one PUT. A derivative may be up to 100 MB, the most the Worker takes in one request.

The Worker never trusts a declared hash. It passes the hash to R2 with each write, and R2 refuses bytes that do not match before it stores them. For the original, `originalUpload` signs the declared `content-length` and `x-amz-checksum-sha256` into a SigV4 URL for the original's final key, valid for 15 minutes. The client sends the bytes to that URL with exactly those headers. R2 refuses another length or other headers (403), and bytes whose SHA-256 differs (400 `BadDigest`), before it stores them. The original's bytes never pass through the Worker, so the Worker's 100 MB request limit and its upload speed do not apply. The URL can write only that one key, and only those bytes. The signing key comes from an API token that Alchemy mints at deploy, scoped to writing objects in the private bucket. `finalize` reads each WebP header, refuses metadata, animation and wrong dimensions, then copies the objects from `staging/` to `photos/`. R2 checks that copy too. `publish` checks each copy into the public bucket the same way.

A tag label is trimmed and its runs of spaces collapse to one. It is 1 to 64 characters after that. Two labels that differ only in case are the same tag; the first spelling is kept. A tag change on a `Published` photo rewrites the gallery before the answer. A tag change on a draft rewrites nothing public. Tags have no hierarchy.

An album title follows the same rules as a tag label, up to 100 characters; a rename keeps the new spelling. Any photo the API holds can be in an album, in any state, and in any number of albums. A change that touches a `Published` member, or the title of an album that has one, rewrites the gallery before the answer; one that touches only drafts rewrites nothing public. Changing an album never copies or uploads a photo. Albums do not nest.

Errors are tagged JSON bodies. `fixtures/contract.json` holds one of each, and the TypeScript and Rust tests both read it.

## Public gallery

Anyone can read these routes. They need no token, and they read only the public bucket.

| Route | Result |
| --- | --- |
| `GET /gallery/v2/index.json` | The gallery index. `Cache-Control: public, max-age=60`. Before the first publish it is an index with no pages, not a 404 |
| `GET /gallery/v2/all/page-{n}-{sha256}.json` | Page `n` of the gallery, counted from 1. `Cache-Control: public, max-age=31536000, immutable` |
| `GET /gallery/v2/tags/{tagId}/page-{n}-{sha256}.json` | Page `n` of one tag's list, cached the same way |
| `GET /gallery/v2/albums/{albumId}/page-{n}-{sha256}.json` | Page `n` of one album's list, cached the same way |
| `GET /gallery/photos/{photoId}/{kind}-{name}.webp` | One derivative; `name` is 64 hex digits, given by the gallery page. `Content-Type: image/webp`, `Cache-Control: public, max-age=31536000, immutable` |

All three send `Access-Control-Allow-Origin: *`. Any other path under `/gallery/`, an original, or a draft's derivative answers 404 with `Cache-Control: no-store`.

The index is `{ version: 2, generatedAt, lists: { all, "tags/<tagId>"..., "albums/<albumId>"... } }`. Each tag that a published photo carries has a list under `tags/<tagId>`, with its `label` added. It holds only that tag's published photos, in the same order as `all`, and its `photoCount` counts only them. A tag with no published photo has no list, and a draft's tags appear in no list. Each album that holds a published photo has a list under `albums/<albumId>`, with its `title` and a `cover` added. It holds only the album's published photos, in the owner's order, and `cover` is the first one's `sizes.w480`. An album with no published photo has no list, and no draft member or count of drafts appears anywhere. A list is `{ photoCount, pageSize, pageCount, pages }`; `pages` holds each page's path, and a page is `{ photos }` with up to `pageSize` photos. The writer uses 48 photos a page. Each photo has `id`, `publishedAt`, the optional details that `publish` takes, and `sizes.w480`, `sizes.w1200` and `sizes.w2400`, each `{ width, height, path }`. `path` is relative to the gallery base, so the site fetches `<base>/gallery/<path>`. The pages list photos with a `capturedAt` first, newest first by that text, then the rest; ties go newest `publishedAt` first, then by `id`. The gallery holds no original, no private key and no EXIF beyond these fields. `id` is the photo ID, which is the original's SHA-256: it names the photo but cannot recover it.

A page's path holds the SHA-256 of its bytes, so a path never serves other bytes. Each publish and unpublish puts only the pages whose bytes changed, then the index, then deletes the pages the index no longer names. It first records their keys in D1, in one statement that holds only while the gallery version has not changed since it read the rows, and deletes only recorded keys. No write names a recorded key again: a page whose bytes would hash to one carries a `revision`, which gives it a new key. A write that sees a newer change records and deletes nothing and writes again. A reader whose cached index names a deleted page gets a 404; the `/photos/` page then reads the index again. Readers ignore lists they do not know, so a later version can add lists. A page keeps its list in its path (`all/`, `tags/<tagId>/` or `albums/<albumId>/`), so a recorded key never names a page of another list.

`GalleryIndex` and `GalleryPage` in `src/photos/gallery-manifest.ts` are the schemas. `fixtures/gallery-v2.json` is a shared example of an index and its page that the tests decode.

A browser or proxy that already holds an image or the index keeps it until its cache expires: a minute for the index, a year for a page or an image. Unpublishing cannot recall a copy that someone downloaded or that a cache kept.

## State model

One D1 row per photo. Its state follows from its columns, so there is no state column to keep in step:

| State | `finalized_at` | `publication` | `published_at`, `details` |
| --- | --- | --- | --- |
| `Uploading` | null | null | null |
| `Draft` | set | null | null |
| `Published` | set | `'Published'` | set |
| `Unpublishing` | set | `'Unpublishing'` | set |

Migration `0002_publication.sql` adds checks that refuse any other combination. Every transition is one `UPDATE`. D1 runs a `batch()` of statements atomically, and `tags.set` uses one, but it has no explicit SQL transactions, and R2 shares none with it. The gallery is derived: every `publish` and `unpublish` rewrites its index, and the pages that changed, from the `Published` rows. Migration `0003_gallery_version.sql` adds a one-row `gallery` table whose `version` a trigger raises whenever a photo's `publication` or `details` changes. A gallery writer reads the version before it reads the rows and again after its writes, and writes again until the two match. So when two writes overlap, the last index put lists the current rows. Migration `0005_tag.sql` adds the `tag` and `photo_tag` tables, and triggers that raise the version when a `Published` photo gains or loses a tag. Migration `0006_album.sql` adds the `album` and `album_photo` tables, and triggers that raise the version when a `Published` member joins, leaves or moves, or its album's title changes. Migration `0007_photo_removed_object.sql` adds the `photo_removed_object` table. Before `finalize` deletes the objects of an earlier manifest, it records their keys there, in one statement that holds only while the photo keeps its manifest, and it deletes only recorded keys. No write uses a recorded key again: bytes that come back to the photo must be uploaded again, and go to the same key with `-r1`, `-r2` and so on added. `finalize` marks a photo only while none of the keys it checked is recorded. A member's `position` counts from 0 with no gaps: an order rewrites every position in one `UPDATE`, which moves nothing unless the order names exactly the current members, and a removal deletes the row, then numbers the rest again in one `UPDATE`, so repeating it finishes a removal that stopped between the two. Migration `0008_photo_revision.sql` adds a `revision` to each photo, which every `publish`, `unpublish` and reopen raises when it starts, and a `generation`, which names the public copies the gallery lists. Each `publish` of a draft makes copies under names of its own, and its mark sets `generation` to that publish's `revision`. A copy's name is its SHA-256 plus the generation, as one 256-bit number in hex. Generation 0 is copies made before the migration; their name is the SHA-256. A trigger raises the gallery version when a `Published` row's `generation` changes.

`publish` runs these steps, and each step only does what is still missing:

1. Raise the row's `revision`, and read the row in the same statement.
2. Copy the three derivatives from `photos/` in the private bucket to the public bucket, each verified against its hash, under names that only this `publish` uses. A `Published` photo whose three copies are there keeps them. The original is never copied.
3. Mark the row `Published` with the details and the copies' `generation`, only if it still holds that revision and manifest.
4. Rewrite the gallery.
5. Delete the public copies under `photos/<photoId>/` except those the row lists and those the latest `publish` may be making.

`unpublish` runs these steps:

1. Raise the row's `revision`, and mark a `Published` row `Unpublishing`.
2. Rewrite the gallery, which now leaves the photo out.
3. Delete the public copies under `photos/<photoId>/` that earlier calls made.
4. Mark an `Unpublishing` row `Draft`.

A failure at any step leaves a state that is safe for visitors, and the same call repeated finishes the work. A visitor never sees a listed photo whose copies are missing: copies exist before the mark, and the gallery drops the photo before the delete. A delete lists the keys before it reads the row, and removes only copies that no `publish` can still mark, so a delete that lands late never removes a newer publish's copies.

A `publish` overtaken before its mark, because a later `publish`, `unpublish` or reopen of the same photo has started, never marks the row, so it cannot bring back a photo that was taken down, or older details. Its copies were never listed and share no name with listed ones, so a path that a takedown removed stays gone, also while that `publish` copies and cleans up. It first deletes its own copies, which needs neither the gallery nor the row, then settles the gallery and any other left-over copies. It tries each up to three times and then answers from the row: the `Published` view, or `PhotoNotDraft` when the photo is not `Published`. It answers `StorageUnavailable`, which makes a client send its details again, only when it cannot read the row. A failed delete, a mark whose result is unknown or a stopped Worker can leave unlisted copies, and a failed index write can leave an index that names a deleted page. The next `publish` or `unpublish` of the photo repairs both. That holds also when it answers `PhotoNotDraft` because a reopened photo is `Uploading`: it rewrites the gallery and deletes the copies first. An `unpublish` that finds the photo published again while it deletes the copies starts again.

## Layout

- `src/photos/photos.ts`: the `Photos` module, with `begin`, `list`, `get`, `store` and `finalize`.
- `src/photos/publishing.ts`: the `Publishing` module, with `publish` and `unpublish`.
- `src/photos/tags.ts`: the `Tags` module, with `create`, `list`, `ofPhoto`, `set` and `remove`. A change to a published photo's tags rewrites the gallery.
- `src/photos/albums.ts`: the `Albums` module, with `create`, `list`, `get`, `rename`, `remove`, `add`, `drop` and `order`. A change that raises the gallery version rewrites the gallery.
- `src/photos/public-gallery.ts`: the `PublicGallery` module, which reads the index, its pages and the derivatives. Its layer needs only the public bucket.
- `src/photos/gallery-manifest.ts`: the `GalleryIndex` and `GalleryPage` schemas and the functions that build them.
- `src/photos/upload-urls.ts`: the `UploadUrls` port, which signs the original's presigned PUT with the private bucket's S3 credentials (Alchemy's `R2.S3Credentials`).
- `src/photos/blobs.ts`: the blob port, under two tags: `Blobs` for the private bucket and `PublicBlobs` for the public one. `blobs-r2.ts` is the Worker adapter. `blobs-memory.ts` is the test adapter.
- `src/photos/internal/`: object keys, the D1 ledger, the tag ledger, the album ledger, the gallery writer and the WebP header reader. Only `src/photos` may import it.
- `src/photos/infra.ts`: the private R2 bucket, with a 7-day expiry on `staging/`, the public R2 bucket and the D1 database. All three are retained in the `prod` stage.
- `src/http/`: the HttpApi contract, the handlers, owner auth, the request log and the public gallery routes.
- `src/worker.ts` and `alchemy.run.ts`: the `PhotosApi` Worker in the `web2026-photos` stack.
- `client/`: the hand-written Rust client, its `Gallery` reader for the public routes, and the smoke binary.

## Local checks

```sh
cd apps/api
bun install --frozen-lockfile
bun run typecheck
bun run test
bun run test:workerd
bun run openapi --check
cargo fmt --manifest-path client/Cargo.toml --all -- --check
cargo test --locked --manifest-path client/Cargo.toml
bun run smoke
```

- `test` runs on Node. It covers `Photos`, `Publishing`, `Tags` and `Albums` on in-memory blobs and the real migrations on SQLite, with faults injected between every step of publish and unpublish. It also covers the HTTP routes, including the public ones without a token, the OpenAPI export, the shared fixtures, the stack's removal policies and the import boundaries.
- `test:workerd` runs in workerd through Miniflare. It runs the same blob contract on the R2 adapter with a real R2 binding, and upload, publish, unpublish, list, tagging a published photo, and ordering an album on real R2 and D1. It also bundles the Worker the way Alchemy does, checks that runtime init answers with 401, not a crash, and reads the public gallery from the bundled Worker.
- `smoke` bundles the Worker into workerd with local R2 and D1, then runs the Rust client over HTTP. The original is 100 MiB plus one byte, larger than the Worker takes. `scripts/local-s3.ts` stands in for R2's S3 endpoint: it checks each presigned PUT's signature and expiry and refuses bytes that do not match the signed SHA-256 with `BadDigest`, as R2 does, then writes them into the local bucket. Alchemy's own local S3 endpoint ignores `x-amz-checksum-sha256`, so it cannot show that refusal. The client sends a wrong-hash upload, a short upload, a wrong-hash original to storage, all four objects with the original straight to storage, and two finalize calls. It then publishes twice, lists, reads the gallery index, its page and all three derivatives without a token, checks that the draft's derivatives and the original were never public, unpublishes twice, and checks that the public copies are gone.
- `bun run dev` serves the same local Worker, with the local S3 stand-in. Set `OWNER_TOKEN` first.

No check deploys or needs Cloudflare credentials.

## Cloud proof

Run this by hand on a throwaway stage. Alchemy's `default` profile can authenticate. Keep Cloudflare credentials out of this directory. Create an ignored `.env` with a fresh `OWNER_TOKEN` of at least 32 random characters and mode 0600. See `.env.example`.

```sh
umask 077
bun run alchemy plan --stage photos-proof
bun run alchemy deploy --stage photos-proof --yes
set -a; . ./.env; set +a
bun scripts/photo-fixture.ts /tmp/photo-proof
cargo run --locked --manifest-path client/Cargo.toml -- https://THE-RETURNED-HOST.workers.dev /tmp/photo-proof
bun run alchemy destroy --stage photos-proof --yes
```

Also check these by hand before destroy. The wrong-hash upload leaves no object in the bucket. That fixture's original is small; also run the client against a fixture with an original over 100 MB (`bun scripts/photo-fixture.ts /tmp/photo-proof-large 104857601`), and check that R2 answered the wrong-hash original with 400 `BadDigest` and that `finalize` found the presigned original. `finalize` finds it only if R2 records the SHA-256 from `x-amz-checksum-sha256` in the object's checksums, which the local stand-in cannot prove. The deploy mints an account API token for the Worker, so Alchemy's credentials must be allowed to create one. The `staging/` and `photos/` keys are not reachable from a public URL. Empty the bucket before destroy, because only the `prod` stage retains it.

Last run on 2026-11-06 against real R2 and D1: the full Rust client flow passed, including wrong-hash and short uploads. The final objects matched their SHA-256, staging was empty after finalize, the private bucket had no r2.dev URL or custom domain, and the `staging/` rule was live. Repeat it before each Effect or Alchemy upgrade.

## Cost

Counted from the code, one upload costs about 7 R2 writes, about 15 R2 reads and about 10 D1 statements. At list price that is a small fraction of a cent, and it fits inside the R2 and D1 free tiers. Storage costs most: about $0.015 per GB-month after the 10 GB free tier. Staged copies live until `finalize` deletes them, or at most 7 days. The original is written to its final key, not to `staging/`, because R2 checks it as it arrives. If its upload never finishes, the original stays there; the `staging/` rule does not remove it.

One first publish costs 8 + k R2 Class A operations (3 copies, 3 lists of pages, the index, the list of the photo's copies, and the k pages that change), 3 Class B operations (reads in the private bucket) and 10 D1 statements. Two statements raise the revision and mark the row, and two read the row around the gallery write. Of the other six, three read the published rows, their tags and their albums, one reads which page keys are recorded for removal, and two read the gallery version around the writes. Publishing again with copies in place costs 5 + k Class A, 3 Class B (checks in the public bucket) and 10 D1 statements, where k is 1 when only the details of a photo with no tag or album change. One unpublish costs 5 + k Class A operations (3 lists of pages, the index, the k changed pages and the list of copies; deletes are free) and 11 D1 statements. A gallery write that deletes pages records their keys first, which adds one D1 statement to each of these, and a page that takes a new revision adds one more read. A gallery write that overlaps another change repeats its writes and its statements. Published derivatives are stored twice, once in each bucket.

Each public read is one Worker request and one Class B operation, because the Worker does not cache. Browsers keep images and pages for a year and the index for a minute, which limits repeat reads from one visitor. At list price ($4.50 per million Class A, $0.36 per million Class B), a gallery of a few hundred photos stays inside the free tiers.

## Contract drift

CI in `.github/workflows/api-contract.yml` runs the local checks above and **oasdiff 1.31.0** against `baseline/openapi-v1.json`:

```sh
oasdiff breaking --allow-external-refs=false --fail-on WARN baseline/openapi-v1.json openapi.json
```

The baseline was reset once, to the first export of this API. The old baseline described the contract probe, and no client was ever installed against it, so the reset hides no break.

The baseline was reset a second time for publishing (PAL-858, PAL-854). The `Published` and `Unpublishing` view tags extend the views of `begin` and `get`, and `finalize` now answers the photo's real view instead of only `Draft`. oasdiff reports both as breaking. No desktop release has ever called this API, because the desktop app had no upload yet, so the reset hides no break from an installed client. From now on, do not regenerate the baseline to pass a breaking change.

The baseline was reset a third time for originals that go straight to R2 (PAL-2204). The original's `bytes` maximum rose from 100 MiB to 5 GB, the most R2 takes in one PUT, and every photo view echoes the manifest, so oasdiff reports a raised response maximum as breaking. The only clients are the Rust client and the desktop app, and neither checks that maximum. Gandalf decided the reset over a v2 contract on 2026-11-14 (Gandalf-app message `df9250c7-c053-4598-9313-c6d172b3d1e2`). The same reset added `originalUpload`, which breaks nothing.

The baseline was reset a fourth time for the photo's shooting details (PAL-852). Each photo view now has its tag as its schema `title`, because oasdiff pairs inline `anyOf` members only by title. Without titles, a view that only gains an optional field reads as a removed view and an added one, which oasdiff reports as breaking. The new baseline is the old one with those four titles added and nothing else changed. Against it, the shooting details report only `response-optional-property-added`.

Keep the operation IDs stable. Installed clients ignore unknown fields, so new optional response fields are safe. Removing a field, requiring a new request field or adding a view or error variant breaks installed clients. Add a new version and a migration window for those.

## Rust generator decision

The client in `client/` is hand-written on `reqwest` **0.13.5** and Serde, and checked against `fixtures/contract.json`.

OpenAPI Generator **7.23.0**, generator `rust`, library `reqwest`, says its OpenAPI 3.1 support is beta. Against the probe's validated document it generated `ProbePhotoState` as a struct that required `_tag: Published` and `url`. It lost the valid `Draft` branch of Effect's `anyOf`. Compilation succeeded, but fixture decoding failed:

```text
"Draft": Err(Error("unknown variant `Draft`, expected `Published`", ...))
"Published": Ok(...)
```

The experiment crate was removed because CI never ran it. This result is its record. It is evidence about one generator, configuration and version, not a claim that all generators fail.

## Client transport

The client keeps idle connections open and reuses them. The Worker can refuse an upload before it reads the body, for example a `LengthMismatch`, and then close the connection. When a request fails to send on a connection that closed, the client sends it once more on a new connection. A timeout is never retried. `client/tests/transport.rs` proves the retry against a server that closes a reused connection, and fails when the retry is removed.

`put_file(photo_id, kind, path)` streams a file from disk with its `Content-Length`, so a camera original is never read into memory. `put` takes `Bytes`, so a retry reuses the body without a copy.

Measured on 2026-11-12 against `bun scripts/serve.ts` on localhost. Each run sent 20 uploads and 2 refused short uploads. The figure is the median of 5 interleaved runs, under a load average of 18 to 30 on 10 cores:

| Upload             | New connection each time | Reused connection |
| ------------------ | ------------------------ | ----------------- |
| 8 MiB original     | 173.2 ms                 | 171.8 ms          |
| 64-byte derivative | 4.4 ms                   | 3.8 ms            |

On localhost there is no TLS handshake to save, so the gain is small. Repeat the run with `client/examples/upload_bench.rs`:

```sh
bun scripts/photo-fixture.ts /tmp/bench-photo 8388608
OWNER_TOKEN=... cargo run --release --manifest-path client/Cargo.toml --example upload_bench -- http://127.0.0.1:8787 /tmp/bench-photo 20 original
```

## Versions

Effect **4.2.2**, Alchemy **2.0.0-beta.85** and their supporting packages are pinned exactly in `package.json` and `bun.lock`. Bun **1.5.0** owns this directory's TypeScript dependencies. Cargo owns `client/`. The Worker runs with compatibility date 2026-08-01, the newest date the pinned Miniflare supports.

References: [Effect HTTP API](https://alchemy.run/cloudflare/apis/effect-http-api), [Alchemy Worker](https://alchemy.run/providers/cloudflare/workers/worker/), [oasdiff](https://github.com/oasdiff/oasdiff).
