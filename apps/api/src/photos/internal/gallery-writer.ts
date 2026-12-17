import { DateTime, Effect, Stream } from "effect";
import { Digest } from "effect/crypto";
import type { SqlClient } from "effect/sql";

import { BlobUnavailable, PublicBlobs } from "../blobs.ts";
import type { BlobKey, Expected } from "../blobs.ts";
import { ByteCount, Sha256 } from "../domain.ts";
import type { AlbumId, StorageUnavailable, Tag, TagId } from "../domain.ts";
import {
  albumListKey,
  albumPages,
  coverOf,
  encodeGalleryIndex,
  encodeGalleryPage,
  galleryIndex,
  GalleryPageSize,
  galleryPages,
  tagListKey,
} from "../gallery-manifest.ts";
import type {
  GalleryEntry,
  GalleryListKey,
  GalleryPage,
} from "../gallery-manifest.ts";
import { makeAlbumLedger } from "./album-ledger.ts";
import type { PublishedMember } from "./album-ledger.ts";
import {
  GALLERY_INDEX_KEY,
  GALLERY_PAGE_PREFIXES,
  galleryPageKey,
} from "./keys.ts";
import { makeLedger } from "./ledger.ts";
import { storage } from "./storage.ts";
import { makeTagLedger } from "./tag-ledger.ts";
import type { PublishedTag } from "./tag-ledger.ts";

type GalleryPageValue = typeof GalleryPage.Type;

interface TagEntries {
  readonly tag: Tag;
  readonly entries: GalleryEntry[];
}

/** Each tag that a published photo carries, ordered as the ledger lists them, with its photos. */
const byTag = (
  entries: readonly GalleryEntry[],
  tags: readonly PublishedTag[]
): readonly TagEntries[] => {
  const entryOf = new Map(entries.map((entry) => [entry.photoId, entry]));
  const lists = new Map<TagId, TagEntries>();

  for (const { photoId, tag } of tags) {
    const entry = entryOf.get(photoId);

    if (entry === undefined) {
      continue;
    }

    const list = lists.get(tag.id) ?? { entries: [], tag };
    list.entries.push(entry);
    lists.set(tag.id, list);
  }

  return [...lists.values()];
};

interface AlbumEntries {
  readonly albumId: AlbumId;
  readonly title: string;
  readonly entries: GalleryEntry[];
}

/** Each album that holds a published photo, ordered as the ledger lists them, with its photos in album order. */
const byAlbum = (
  entries: readonly GalleryEntry[],
  members: readonly PublishedMember[]
): readonly AlbumEntries[] => {
  const entryOf = new Map(entries.map((entry) => [entry.photoId, entry]));
  const lists = new Map<AlbumId, AlbumEntries>();

  for (const { albumId, photoId, title } of members) {
    const entry = entryOf.get(photoId);

    if (entry === undefined) {
      continue;
    }

    const list = lists.get(albumId) ?? { albumId, entries: [], title };
    list.entries.push(entry);
    lists.set(albumId, list);
  }

  return [...lists.values()];
};

/**
 * Derives the public gallery from D1 and writes it: the pages the bucket lacks, then the index,
 * then the removal of pages the index no longer names. Another call can change D1 between the
 * reads and these writes, and its own writes can land between them; the writer goes again until
 * D1's gallery version holds still across a pass, so the last index put lists the current rows.
 * Pages go before the index that names them. A writer removes a page only after it records the
 * key in D1 in one statement with its version check, so a newer writer either sees the record and
 * names other keys, or moved the version first and the record fails. A key recorded for removal
 * is never named again: its page takes the next revision, which changes its bytes and so its key.
 * Writers that read one gallery version read the same records, so they name the same keys.
 */
export const makeGalleryWriter: Effect.Effect<
  { readonly write: Effect.Effect<void, StorageUnavailable> },
  never,
  PublicBlobs | SqlClient.SqlClient | Digest.Digest
> = Effect.gen(function* makeGalleryWriter() {
  const publicBlobs = yield* PublicBlobs;
  const digest = yield* Digest.Digest;
  const pageSize = yield* GalleryPageSize;
  const ledger = yield* makeLedger;
  const tagLedger = yield* makeTagLedger;
  const albumLedger = yield* makeAlbumLedger;

  const hashed = (bytes: Uint8Array) =>
    digest.digestHex(Digest.sha256, bytes).pipe(
      Effect.map((hex) => ({
        bytes,
        expected: {
          bytes: ByteCount.make(bytes.length),
          sha256: Sha256.make(hex),
        },
      }))
    );

  const putFile = (file: {
    readonly key: BlobKey;
    readonly bytes: Uint8Array;
    readonly expected: Expected;
  }) => publicBlobs.put(file.key, Stream.make(file.bytes), file.expected);

  const pageFile = (
    list: GalleryListKey,
    page: GalleryPageValue,
    number: number,
    revision: number
  ) =>
    hashed(
      encodeGalleryPage(revision === 0 ? page : { ...page, revision })
    ).pipe(
      Effect.map((file) => ({
        ...file,
        key: galleryPageKey(list, number, file.expected.sha256),
        list,
        number,
        page,
        revision,
      }))
    );

  type PageFile = Effect.Success<ReturnType<typeof pageFile>>;

  const withoutRemovedKeys = Effect.fnUntraced(function* withoutRemovedKeys(
    first: readonly PageFile[]
  ) {
    let files = first;
    let removed = yield* ledger.removedPages(files.map((file) => file.key));

    while (removed.size > 0) {
      const stale = removed;

      const bumped = yield* Effect.all(
        files
          .filter((file) => stale.has(file.key))
          .map((file) =>
            pageFile(file.list, file.page, file.number, file.revision + 1)
          ),
        { concurrency: 1 }
      );

      const byPlace = new Map(
        bumped.map((file) => [`${file.list}/${file.number}`, file])
      );

      files = files.map(
        (file) => byPlace.get(`${file.list}/${file.number}`) ?? file
      );
      removed = yield* ledger.removedPages(bumped.map((file) => file.key));
    }

    return files;
  });

  const pageFiles = (
    list: GalleryListKey,
    pages: readonly GalleryPageValue[]
  ) =>
    Effect.all(
      pages.map((page, index) => pageFile(list, page, index + 1, 0)),
      { concurrency: 1 }
    );

  const listPages = (list: GalleryListKey, entries: readonly GalleryEntry[]) =>
    pageFiles(list, galleryPages(entries, pageSize));

  const writePass = Effect.fnUntraced(function* writePass(written: number) {
    const entries = yield* ledger.published;
    const tags = byTag(entries, yield* tagLedger.published);
    const albums = byAlbum(entries, yield* albumLedger.published);

    const lists = yield* Effect.all(
      [
        listPages("all", entries),
        ...tags.map(({ entries: tagged, tag }) =>
          listPages(tagListKey(tag.id), tagged)
        ),
        ...albums.map(({ albumId, entries: members }) =>
          pageFiles(albumListKey(albumId), albumPages(members, pageSize))
        ),
      ],
      { concurrency: 1 }
    );

    const files = yield* withoutRemovedKeys(lists.flat());

    const keysOf = (list: GalleryListKey) =>
      files.filter((file) => file.list === list).map((file) => file.key);

    const allPages = keysOf("all");

    const tagPages = tags.map(({ entries: tagged, tag }) => ({
      pages: keysOf(tagListKey(tag.id)),
      photoCount: tagged.length,
      tag,
    }));

    const index = yield* hashed(
      encodeGalleryIndex(
        galleryIndex(
          {
            pageSize,
            pages: allPages,
            photoCount: entries.length,
          },
          tagPages.map(({ pages, photoCount, tag }) => ({
            label: tag.label,
            pageSize,
            pages,
            photoCount,
            tagId: tag.id,
          })),
          albums.flatMap(({ albumId, entries: members, title }) => {
            const [first] = members;

            return first === undefined
              ? []
              : [
                  {
                    albumId,
                    cover: coverOf(first),
                    pageSize,
                    pages: keysOf(albumListKey(albumId)),
                    photoCount: members.length,
                    title,
                  },
                ];
          }),
          yield* DateTime.now
        )
      )
    );

    const pages = files;

    const stored = (yield* Effect.all(
      GALLERY_PAGE_PREFIXES.map((prefix) => publicBlobs.list(prefix)),
      { concurrency: 1 }
    )).flat();

    const storedKeys = new Set(stored);
    yield* Effect.forEach(
      pages.filter((page) => !storedKeys.has(page.key)),
      putFile,
      { concurrency: 3, discard: true }
    );
    yield* putFile({ ...index, key: GALLERY_INDEX_KEY });
    const listed = new Set<string>(pages.map((page) => page.key));
    const unlisted = stored.filter((key) => !listed.has(key));

    if (unlisted.length > 0) {
      const recorded = yield* ledger.recordRemovedPages(unlisted, written);
      const removable = unlisted.filter((key) => recorded.has(key));

      if (removable.length > 0) {
        yield* publicBlobs.remove(removable);
      }
    }
  });

  const write = Effect.gen(function* writeGallery() {
    let written: number;
    let current: number;

    do {
      written = yield* ledger.galleryVersion;
      yield* writePass(written);
      current = yield* ledger.galleryVersion;
    } while (current !== written);
  }).pipe(
    Effect.catchTag("BlobRejected", (cause) =>
      Effect.fail(new BlobUnavailable({ cause, operation: "gallery.put" }))
    ),
    storage
  );

  return { write };
});
