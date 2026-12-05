import { expect, test } from "bun:test";

import type { Photo } from "../../src/lib/gallery";
import {
  altText,
  metaLine,
  firstRowCount,
  galleryBase,
  idFromHash,
  sizesFor,
  srcset,
  step,
  swipeStep,
  tileSizes,
} from "../../src/lib/gallery";
import { parseIndex, parsePage } from "../../src/lib/gallery-manifest";

const BASE = "https://photos.example/gallery";
const ID = "a".repeat(64);
const SHA = "b".repeat(64);

const size = (key: string, width: number, height: number) => ({
  height,
  path: `photos/${ID}/${key}-${SHA}.webp`,
  width,
});

/** Fields a test sets on a photo as it would arrive over the wire, including
    ones the contract forbids, such as a number for `alt`. */
interface WireFields {
  id?: string;
  alt?: string | number;
  capturedAt?: string;
  film?: string;
  iso?: unknown;
  exposure?: unknown;
  fNumber?: unknown;
  focalLengthMm?: unknown;
  camera?: unknown;
  lens?: unknown;
  title?: unknown;
  caption?: unknown;
  gps?: unknown;
}

/** Every shooting detail the desktop app reads, as the gallery carries them. */
const SHOOTING = {
  camera: "FUJIFILM X-T5",
  exposure: { denominator: 250, numerator: 1 },
  fNumber: 2.8,
  focalLengthMm: 85,
  iso: 400,
  lens: "XF56mmF1.2 R WR",
};

const rawPhoto = (extra: WireFields = {}) => ({
  id: ID,
  publishedAt: "2026-11-10T18:04:00.000Z",
  sizes: {
    w1200: size("w1200", 1200, 800),
    w2400: size("w2400", 2400, 1600),
    w480: size("w480", 480, 320),
  },
  ...extra,
});

const manifest = (photos: unknown[]) => ({ photos });

const pagePath = (number: number) => `v2/all/page-${number}-${SHA}.json`;

/** Fields a test sets on the index's `all` list, including ones the
    contract forbids. */
interface ListFields {
  pageCount?: number;
  pageSize?: number;
  pages?: string[];
  photoCount?: number;
}

const index = (all: ListFields) => ({
  generatedAt: "2026-11-10T18:05:00.000Z",
  lists: {
    all: {
      pageCount: 2,
      pageSize: 2,
      pages: [pagePath(1), pagePath(2)],
      photoCount: 3,
      ...all,
    },
  },
  version: 2,
});

const photo = (extra: WireFields = {}): Photo => {
  const parsed = parsePage(manifest([rawPhoto(extra)]));
  if (parsed === null) {
    throw new Error("The test photo should be valid.");
  }
  const [first] = parsed;
  if (first === undefined) {
    throw new Error("The test manifest should hold one photo.");
  }
  return first;
};

test("a page that follows the contract parses", () => {
  expect(parsePage(manifest([]))).toEqual([]);
  expect(
    parsePage(manifest([rawPhoto({ alt: "A pier", film: "Portra 400" })]))
  ).toHaveLength(1);
});

test("an index that follows the contract parses, with an empty gallery as a normal state, and ignores lists it does not know", () => {
  expect(parseIndex(index({}))).toEqual({
    pageSize: 2,
    pages: [pagePath(1), pagePath(2)],
    photoCount: 3,
  });
  expect(parseIndex(index({ pageCount: 0, pages: [], photoCount: 0 }))).toEqual(
    { pageSize: 2, pages: [], photoCount: 0 }
  );
  const withTags = index({});
  expect(
    parseIndex({ ...withTags, lists: { ...withTags.lists, tags: {} } })
  ).not.toBeNull();
});

test("an index that does not follow the contract is a failed load", () => {
  const broken: [string, unknown][] = [
    ["not an object", "<html>"],
    ["version 1", { ...index({}), version: 1 }],
    ["no lists", { generatedAt: "x", version: 2 }],
    ["a page count that is not the pages'", index({ pageCount: 3 })],
    ["too few pages for the photos", index({ photoCount: 5 })],
    ["a zero page size", index({ pageSize: 0 })],
    ["pages out of order", index({ pages: [pagePath(2), pagePath(1)] })],
    [
      "a page outside the scheme",
      index({ pages: [pagePath(1), `photos/${ID}/w480-${SHA}.webp`] }),
    ],
    [
      "a page that climbs out",
      index({
        pages: [pagePath(1), `v2/all/../../private/page-2-${SHA}.json`],
      }),
    ],
    [
      "an absolute page URL",
      index({ pages: [pagePath(1), `https://evil.example/${pagePath(2)}`] }),
    ],
  ];

  expect(
    broken
      .filter(([, value]) => parseIndex(value) !== null)
      .map(([name]) => name)
  ).toEqual([]);
});

test("a page that does not follow the contract is a failed load", () => {
  const broken: [string, unknown][] = [
    ["not an object", "<html>"],
    ["null", null],
    ["no photos array", { generatedAt: "x", version: 1 }],
    ["a short id", manifest([rawPhoto({ id: "abc" })])],
    [
      "a missing size",
      manifest([{ ...rawPhoto(), sizes: { w480: size("w480", 480, 320) } }]),
    ],
    [
      "a zero width",
      manifest([
        {
          ...rawPhoto(),
          sizes: { ...rawPhoto().sizes, w480: size("w480", 0, 320) },
        },
      ]),
    ],
    [
      "an absolute path",
      manifest([
        {
          ...rawPhoto(),
          sizes: {
            ...rawPhoto().sizes,
            w480: {
              height: 320,
              path: "https://evil.example/x.webp",
              width: 480,
            },
          },
        },
      ]),
    ],
    [
      "a path outside the photo",
      manifest([
        {
          ...rawPhoto(),
          sizes: {
            ...rawPhoto().sizes,
            w480: {
              height: 320,
              path: `private/${ID}/original.jpg`,
              width: 480,
            },
          },
        },
      ]),
    ],
    [
      "a path that climbs out",
      manifest([
        {
          ...rawPhoto(),
          sizes: {
            ...rawPhoto().sizes,
            w480: {
              height: 320,
              path: `photos/${ID}/../../originals/w480-${SHA}.webp`,
              width: 480,
            },
          },
        },
      ]),
    ],
    [
      "a path for another size",
      manifest([
        {
          ...rawPhoto(),
          sizes: { ...rawPhoto().sizes, w480: size("w2400", 480, 320) },
        },
      ]),
    ],
    ["an alt that is not text", manifest([rawPhoto({ alt: 4 })])],
    ["an ISO that is text", manifest([rawPhoto({ iso: "400" })])],
    ["an ISO that is not whole", manifest([rawPhoto({ iso: 400.5 })])],
    ["a zero ISO", manifest([rawPhoto({ iso: 0 })])],
    ["an exposure as text", manifest([rawPhoto({ exposure: "1/250" })])],
    [
      "an exposure over zero",
      manifest([rawPhoto({ exposure: { denominator: 0, numerator: 1 } })]),
    ],
    [
      "an exposure that is not whole",
      manifest([rawPhoto({ exposure: { denominator: 2.5, numerator: 1 } })]),
    ],
    ["a negative f-number", manifest([rawPhoto({ fNumber: -2.8 })])],
    ["a focal length as text", manifest([rawPhoto({ focalLengthMm: "85" })])],
    ["a camera that is not text", manifest([rawPhoto({ camera: 5 })])],
    ["a lens that is not text", manifest([rawPhoto({ lens: null })])],
    ["a title that is not text", manifest([rawPhoto({ title: 7 })])],
    ["a caption that is not text", manifest([rawPhoto({ caption: ["a"] })])],
    ["a duplicate id", manifest([rawPhoto(), rawPhoto()])],
  ];

  const parsed = broken
    .filter(([, value]) => parsePage(value) !== null)
    .map(([name]) => name);

  expect(parsed).toEqual([]);
});

test("srcset lists each distinct width once, so an unscaled small original is not offered twice", () => {
  const small = photo();
  const sizes = {
    w1200: size("w1200", 900, 600),
    w2400: { ...size("w2400", 900, 600) },
    w480: size("w480", 480, 320),
  };

  expect(srcset(BASE, { ...small, sizes })).toBe(
    `${BASE}/photos/${ID}/w480-${SHA}.webp 480w, ${BASE}/photos/${ID}/w1200-${SHA}.webp 900w`
  );
});

test("srcset can stop below the largest size", () => {
  expect(srcset(BASE, photo(), ["w480", "w1200"])).toBe(
    `${BASE}/photos/${ID}/w480-${SHA}.webp 480w, ${BASE}/photos/${ID}/w1200-${SHA}.webp 1200w`
  );
});

test("the larger view sizes the image to whichever of the viewport's width or height limits it", () => {
  expect(sizesFor(photo())).toBe("min(100vw - 2rem, (100dvh - 7rem) * 1.5)");
});

test("a grid tile asks for about one and a half rows of its own width, and never more than the column", () => {
  expect(tileSizes(photo())).toBe(
    "(min-width: 48rem) min(60rem, 1.5 * 22.5rem), min(100vw - 3rem, 1.5 * 16.5rem)"
  );
});

test("alt text is the photo's own description when it has one", () => {
  expect(altText(photo({ alt: "  Fog over the Golden Gate  " }))).toBe(
    "Fog over the Golden Gate"
  );
});

test("without a description, alt text comes from the capture date and film, never the file", () => {
  const cases = [
    altText(photo({ capturedAt: "2024:05:03 14:22:01", film: "Portra 400" })),
    altText(photo({ capturedAt: "2024-05-03T14:22:01" })),
    altText(photo({ film: "HP5 Plus" })),
    altText(photo({ alt: "   " })),
    altText(photo({ capturedAt: "not a date" })),
  ];

  expect(cases).toEqual([
    "Photo taken 3 May 2024 on Portra 400",
    "Photo taken 3 May 2024",
    "Photo on HP5 Plus",
    "Photo published 10 November 2026",
    "Photo published 10 November 2026",
  ]);
  expect(cases.join(" ")).not.toContain(ID.slice(0, 8));
});

test("the details line names the date and film when the photo has them", () => {
  expect(
    metaLine(photo({ capturedAt: "2024:05:03 14:22:01", film: "Portra 400" }))
  ).toBe("3 May 2024 · Portra 400");
  expect(metaLine(photo())).toBe("");
});

test("the details line reads a full set of shooting details as the desktop inspector does, then camera and lens", () => {
  expect(
    metaLine(
      photo({
        capturedAt: "2024:05:03 14:22:01",
        film: "Classic Chrome",
        ...SHOOTING,
      })
    )
  ).toBe(
    "3 May 2024 · Classic Chrome · ISO 400 · 1/250 s · f/2.8 · 85 mm · FUJIFILM X-T5 · XF56mmF1.2 R WR"
  );
});

test("the details line leaves out each absent detail, with no placeholder or stray separator", () => {
  expect(metaLine(photo({ fNumber: 8, iso: 200 }))).toBe("ISO 200 · f/8");
  expect(metaLine(photo({ lens: "XF23mmF1.4 R LM WR" }))).toBe(
    "XF23mmF1.4 R LM WR"
  );
  expect(metaLine(photo({ camera: "  ", lens: "" }))).toBe("");
  expect(metaLine(photo({}))).toBe("");
});

const exposure = (numerator: number, denominator: number) =>
  metaLine(photo({ exposure: { denominator, numerator } }));

test("an exposure reads as the camera's fraction, or in seconds once it is long, as in metadata.rs", () => {
  expect(exposure(1, 250)).toBe("1/250 s");
  expect(exposure(10, 4000)).toBe("1/400 s");
  expect(exposure(1, 4)).toBe("1/4 s");
  expect(exposure(3, 10)).toBe("0.3 s");
  expect(exposure(5, 2)).toBe("2.5 s");
  expect(exposure(30, 1)).toBe("30 s");
});

const settings = (fNumber: number, focalLengthMm: number) =>
  metaLine(photo({ fNumber, focalLengthMm }));

test("apertures and focal lengths trim zeros and round an exact tie to even, as Rust's format! does", () => {
  expect(settings(2, 23)).toBe("f/2 · 23 mm");
  expect(settings(1.4, 4.5)).toBe("f/1.4 · 4.5 mm");
  expect(settings(2.25, 12.5)).toBe("f/2.2 · 12 mm");
  expect(settings(2.75, 13.5)).toBe("f/2.8 · 14 mm");
  expect(settings(5.6, 35.6)).toBe("f/5.6 · 36 mm");
});

test("a page copies only the allowlisted details, whatever else a photo holds", () => {
  const parsed = photo({ ...SHOOTING, gps: { latitude: 37.8 } });
  expect(parsed).toMatchObject(SHOOTING);
  expect(parsed).not.toHaveProperty("gps");
});

test("a page keeps the owner's title and caption as given, line breaks included", () => {
  const words = { caption: "Low tide.\nThe ferry was late.", title: "Alfama" };
  expect(photo(words)).toMatchObject(words);
  expect(photo({})).not.toHaveProperty("title");
  expect(photo({})).not.toHaveProperty("caption");
});

test("next and previous stop at the ends instead of wrapping, and Home and End go to them", () => {
  expect(step(0, 1, 3)).toBe(1);
  expect(step(2, 1, 3)).toBe(2);
  expect(step(0, -1, 3)).toBe(0);
  expect(step(2, -1, 3)).toBe(1);
  expect(step(1, Number.POSITIVE_INFINITY, 3)).toBe(2);
  expect(step(1, Number.NEGATIVE_INFINITY, 3)).toBe(0);
});

test("a shared link opens the photo it names, and other hashes open nothing", () => {
  expect(idFromHash(`#${ID}`)).toBe(ID);
  expect(idFromHash("#main")).toBeNull();
  expect(idFromHash("")).toBeNull();
});

test("the gallery address is used only when it is set, without a trailing slash", () => {
  expect(galleryBase()).toBeNull();
  expect(galleryBase("  ")).toBeNull();
  expect(galleryBase(`${BASE}/`)).toBe(BASE);
  expect(galleryBase("not a url")).toBeNull();
});

const START = { x: 200, y: 400 };

test("a swipe to the left moves to the next photo", () => {
  expect(swipeStep(START, { x: 120, y: 410 })).toBe(1);
});

test("a swipe to the right moves to the previous photo", () => {
  expect(swipeStep(START, { x: 280, y: 390 })).toBe(-1);
});

test("a tap or a drag under the threshold does not move", () => {
  expect(swipeStep(START, START)).toBe(0);
  expect(swipeStep(START, { x: 170, y: 400 })).toBe(0);
  expect(swipeStep(START, { x: 230, y: 400 })).toBe(0);
});

test("a mostly vertical drag does not move", () => {
  expect(swipeStep(START, { x: 140, y: 700 })).toBe(0);
  expect(swipeStep(START, { x: 260, y: 100 })).toBe(0);
});

/* 16px rem; a phone's column is its width less the page's 1.5rem margins. */
const PHONE = { column: 342, rem: 16, viewport: 390 };
const DESKTOP = { column: 960, rem: 16, viewport: 1440 };
const WIDE = 1.5;
const TALL = 0.667;

test("the first row holds fewer wide photos on a phone than tall ones on a desktop", () => {
  const wide = Array.from({ length: 12 }, () => WIDE);
  const tall = Array.from({ length: 12 }, () => TALL);
  /* 1.5 × 176px is 264px, so a second wide photo cannot fit beside it. */
  expect(firstRowCount(wide, PHONE)).toBe(1);
  /* 0.667 × 240px is 160px; six with five 8px gaps take 1000px > 960px. */
  expect(firstRowCount(tall, DESKTOP)).toBe(5);
});

test("the first row follows the width and the shapes of the photos", () => {
  const tall = Array.from({ length: 12 }, () => TALL);
  const wide = Array.from({ length: 12 }, () => WIDE);
  /* 0.667 × 176px is about 117px; two and a gap fit 342px, three do not. */
  expect(firstRowCount(tall, PHONE)).toBe(2);
  expect(firstRowCount(wide, DESKTOP)).toBe(2);
  expect(firstRowCount([TALL, TALL, WIDE, TALL], DESKTOP)).toBe(4);
});

test("the first row holds one tile however wide it is, and none of none", () => {
  expect(firstRowCount([10], PHONE)).toBe(1);
  expect(firstRowCount([], PHONE)).toBe(0);
});
