import { expect, it } from "@effect/vitest";
import { Exit, Schema } from "effect";

import fixtures from "../fixtures/contract.json" with { type: "json" };
import gallery from "../fixtures/gallery-v2.json" with { type: "json" };
import { BeginRequest, Unauthorized } from "../src/http/contract.ts";
import {
  AddAlbumPhoto,
  Album,
  AlbumFull,
  AlbumList,
  AlbumNotFound,
  AlbumOrderMismatch,
  AlbumPhotoAlreadyMember,
  AlbumPhotos,
  AlbumTitleTaken,
  CreateAlbum,
  FinalizeRejected,
  HashMismatch,
  LengthMismatch,
  PhotoAlreadyDraft,
  PhotoDetails,
  PhotoManifestConflict,
  PhotoNotDraft,
  PhotoNotFound,
  PhotoPage,
  PhotoTags,
  PhotoView,
  SetAlbumOrder,
  SetPhotoTags,
  StorageUnavailable,
  Tag,
  TagList,
  TagNotFound,
} from "../src/photos/domain.ts";
import { GalleryIndex, GalleryPage } from "../src/photos/gallery-manifest.ts";

const errors = [
  Unauthorized,
  PhotoNotFound,
  PhotoManifestConflict,
  PhotoAlreadyDraft,
  PhotoNotDraft,
  LengthMismatch,
  HashMismatch,
  FinalizeRejected,
  StorageUnavailable,
  TagNotFound,
  AlbumNotFound,
  AlbumTitleTaken,
  AlbumPhotoAlreadyMember,
  AlbumFull,
  AlbumOrderMismatch,
];

/** One JSON document from fixtures/contract.json, which the Rust client tests share. */
type FixtureDocument =
  | (typeof fixtures)["begin"]
  | (typeof fixtures)["views"][number]
  | (typeof fixtures)["errors"][number]["body"]
  | (typeof fixtures)["publish"]
  | (typeof fixtures)["page"]
  | (typeof fixtures)["tags"][keyof (typeof fixtures)["tags"]]
  | (typeof fixtures)["albums"][keyof (typeof fixtures)["albums"]]
  | (typeof gallery)["index"]
  | (typeof gallery)["page"];

const roundTrip = <S extends Schema.Codec<unknown, unknown>>(
  schema: S,
  value: FixtureDocument | undefined
) => Schema.encodeUnknownSync(schema)(Schema.decodeUnknownSync(schema)(value));

it("every shared view fixture decodes and re-encodes to the same JSON", () => {
  for (const view of fixtures.views) {
    expect(roundTrip(PhotoView, view)).toEqual(view);
  }

  expect(roundTrip(BeginRequest, fixtures.begin)).toEqual(fixtures.begin);
  expect(roundTrip(PhotoDetails, fixtures.publish)).toEqual(fixtures.publish);
  expect(roundTrip(PhotoPage, fixtures.page)).toEqual(fixtures.page);
  const { list, photo, set, tag } = fixtures.tags;
  expect(roundTrip(Tag, tag)).toEqual(tag);
  expect(roundTrip(TagList, list)).toEqual(list);
  expect(roundTrip(PhotoTags, photo)).toEqual(photo);
  expect(roundTrip(SetPhotoTags, set)).toEqual(set);
  const { albums } = fixtures;
  expect(roundTrip(Album, albums.album)).toEqual(albums.album);
  expect(roundTrip(AlbumList, albums.list)).toEqual(albums.list);
  expect(roundTrip(AlbumPhotos, albums.photos)).toEqual(albums.photos);
  expect(roundTrip(CreateAlbum, albums.create)).toEqual(albums.create);
  expect(roundTrip(AddAlbumPhoto, albums.add)).toEqual(albums.add);
  expect(roundTrip(SetAlbumOrder, albums.order)).toEqual(albums.order);
  expect(fixtures.views.map((view) => view._tag)).toEqual([
    "Uploading",
    "Uploading",
    "Draft",
    "Published",
    "Unpublishing",
  ]);
});

it("every shared error fixture carries its error's tag and status and round-trips", () => {
  expect(fixtures.errors).toHaveLength(errors.length);

  for (const [index, error] of errors.entries()) {
    const fixture = fixtures.errors[index];
    expect(error.ast.annotations?.httpApiStatus).toBe(fixture?.status);
    expect(roundTrip(error, fixture?.body)).toEqual(fixture?.body);
  }
});

it("every invalid begin fixture fails the request schema", () => {
  for (const begin of fixtures.invalidBegins) {
    expect(Exit.isFailure(Schema.decodeUnknownExit(BeginRequest)(begin))).toBe(
      true
    );
  }
});

it("the shared gallery index and page fixtures decode and re-encode to the same JSON", () => {
  expect(roundTrip(GalleryIndex, gallery.index)).toEqual(gallery.index);
  expect(roundTrip(GalleryPage, gallery.page)).toEqual(gallery.page);
});

it("the gallery index schema refuses another version, a page count that does not match, and a page path outside the scheme", () => {
  const { index } = gallery;
  const { all } = index.lists;
  const sea = index.lists["tags/1"];
  const coast = index.lists["albums/2"];

  for (const invalid of [
    { ...index, lists: { ...index.lists, "albums/2": { ...sea } } },
    {
      ...index,
      lists: { ...index.lists, "albums/2": { ...coast, title: undefined } },
    },
    {
      ...index,
      lists: { ...index.lists, "albums/2": { ...coast, cover: undefined } },
    },
    { ...index, lists: { ...index.lists, "tags/1": { ...sea, label: 1 } } },
    { ...index, lists: { ...index.lists, "tags/1": { ...all } } },
    {
      ...index,
      lists: { ...index.lists, "tags/1": { ...sea, photoCount: 49 } },
    },
    { ...index, version: 1 },
    { ...index, lists: { all: { ...all, pageCount: 2 } } },
    { ...index, lists: { all: { ...all, photoCount: 49 } } },
    { ...index, lists: { all: { ...all, pages: ["v2/all/page-1.json"] } } },
    { ...index, lists: { all: { ...all, pages: ["photos/x/original.json"] } } },
  ]) {
    expect(
      Exit.isFailure(Schema.decodeUnknownExit(GalleryIndex)(invalid))
    ).toBe(true);
  }
});

it("the gallery page schema refuses a photo without its sizes", () => {
  const [photo] = gallery.page.photos;
  expect(
    Exit.isFailure(
      Schema.decodeUnknownExit(GalleryPage)({
        photos: [{ ...photo, sizes: undefined }],
      })
    )
  ).toBe(true);
});
