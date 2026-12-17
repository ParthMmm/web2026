/* Writes a seeded public gallery for the /photos/ smoke check: drawn WebP
   images at the three published sizes, the pages that list them, and the
   v2/index.json that names the pages. Pages hold 3 photos, so the seven
   photos fill three pages and the page loads more than one. Each tag a seed
   carries gets its own list, as the API writes one per tag, and each album
   one in its own order, with its first photo as cover. No real photos.
   Run from the repo root:

     bun tests/fixtures/gallery/generate.ts

   then serve it with `bun tests/fixtures/gallery/serve.ts`. */

import { createHash } from "node:crypto";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";

import sharp from "sharp";

const OUT = path.join(import.meta.dir, "public");
const WIDTHS = { w1200: 1200, w2400: 2400, w480: 480 } as const;
const PAGE_SIZE = 3;
const GENERATED_AT = "2026-11-10T18:05:00.000Z";

interface Seed {
  /** Size of the drawn "original". */
  width: number;
  height: number;
  /** Two hues for the sky and the ground. librsvg, which sharp draws SVG
      with, reads hsl() but not oklch(). */
  hues: [number, number];
  publishedAt: string;
  capturedAt?: string;
  /** The owner's words: a title above the larger view and a caption below. */
  title?: string;
  caption?: string;
  alt?: string;
  film?: string;
  /** Tags, by ID; TAGS names each. */
  tags?: number[];
  /** The shooting details the desktop app reads from EXIF. */
  shooting?: {
    iso?: number;
    exposure?: { numerator: number; denominator: number };
    fNumber?: number;
    focalLengthMm?: number;
    camera?: string;
    lens?: string;
  };
}

/** The fixture's tags: Fields on four photos, so it fills two pages, and
    Film on one. */
const TAGS = { 2: "Fields", 5: "Film" } as const;

/** The fixture's albums, each an ordered list of seed indexes. Green doors
    lists an older photo first, so its order is not the gallery's; Square has
    one photo. */
const ALBUMS = {
  4: { members: [5, 0, 3, 1], title: "Green doors" },
  9: { members: [2], title: "Square" },
} as const;

const SEEDS: Seed[] = [
  {
    alt: "A low orange sun over a green field",
    caption:
      "The field behind the old mill, ten minutes after sunrise.\n\nThe <b>frost</b> was gone by eight.",
    capturedAt: "2026:10:03 07:41:12",
    film: "Portra 400",
    height: 2000,
    hues: [55, 148],
    publishedAt: "2026-11-10T18:04:00.000Z",
    // Every shooting detail.
    shooting: {
      camera: "FUJIFILM X-T5",
      exposure: { denominator: 250, numerator: 1 },
      fNumber: 2.8,
      focalLengthMm: 35.6,
      iso: 400,
      lens: "XF16-55mmF2.8 R LM WR",
    },
    tags: [2, 5],
    title: "First light",
    width: 3000,
  },
  {
    capturedAt: "2026:09:21 18:02:45",
    film: "HP5 Plus",
    height: 3000,
    hues: [85, 85],
    publishedAt: "2026-11-09T09:30:00.000Z",
    // Some shooting details, and a long exposure that reads in seconds.
    shooting: { exposure: { denominator: 2, numerator: 5 }, fNumber: 8 },
    tags: [2],
    width: 2000,
  },
  {
    alt: "A square of pale sky above a dark hill",
    height: 2400,
    hues: [230, 148],
    publishedAt: "2026-11-08T12:00:00.000Z",
    title: "Hill, square",
    width: 2400,
  },
  {
    capturedAt: "2026:08:14 12:10:00",
    height: 1688,
    hues: [30, 55],
    publishedAt: "2026-11-07T15:45:00.000Z",
    tags: [2],
    width: 3000,
  },
  {
    film: "Ektar 100",
    height: 3000,
    hues: [300, 230],
    publishedAt: "2026-11-06T08:20:00.000Z",
    width: 2400,
  },
  {
    // A small original: never upscaled, so w1200 and w2400 are both 900 wide.
    alt: "A small frame of a green door",
    height: 600,
    hues: [148, 55],
    publishedAt: "2026-11-05T19:05:00.000Z",
    tags: [2],
    width: 900,
  },
  {
    // No description, date or film: the alt falls back to the publish date.
    height: 2000,
    hues: [200, 30],
    publishedAt: "2026-11-04T10:10:00.000Z",
    width: 3000,
  },
];

const sha256 = (data: string | Uint8Array): string =>
  createHash("sha256").update(data).digest("hex");

const drawing = (seed: Seed): Uint8Array => {
  const { width, height, hues } = seed;
  const [sky, ground] = hues;

  return new TextEncoder().encode(
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}">
  <defs>
    <linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="hsl(${sky} 55% 78%)"/>
      <stop offset="1" stop-color="hsl(${sky} 50% 55%)"/>
    </linearGradient>
  </defs>
  <rect width="100%" height="100%" fill="url(#sky)"/>
  <circle cx="${width * 0.68}" cy="${height * 0.42}" r="${Math.min(width, height) * 0.12}" fill="hsl(45 80% 90%)"/>
  <rect y="${height * 0.62}" width="100%" height="${height * 0.38}" fill="hsl(${ground} 35% 28%)"/>
</svg>`
  );
};

rmSync(OUT, { force: true, recursive: true });

const photos = await Promise.all(
  SEEDS.map(async (seed, index) => {
    const id = sha256(`gallery-fixture-${index}`);
    const dir = path.join(OUT, "photos", id);
    mkdirSync(dir, { recursive: true });
    const original = drawing(seed);

    const sizes = Object.fromEntries(
      await Promise.all(
        Object.entries(WIDTHS).map(async ([key, longEdge]) => {
          const { data, info } = await sharp(original)
            .resize(longEdge, longEdge, {
              fit: "inside",
              withoutEnlargement: true,
            })
            .webp({ quality: 60 })
            .toBuffer({ resolveWithObject: true });

          const file = `${key}-${sha256(data)}.webp`;
          writeFileSync(path.join(dir, file), data);

          return [
            key,
            {
              height: info.height,
              path: `photos/${id}/${file}`,
              width: info.width,
            },
          ] as const;
        })
      )
    );

    const { alt, caption, capturedAt, film, publishedAt, shooting, title } =
      seed;

    return {
      photo: {
        alt,
        caption,
        capturedAt,
        film,
        ...shooting,
        id,
        publishedAt,
        sizes,
        title,
      },
      tags: seed.tags ?? [],
    };
  })
);

/** Writes `list`'s pages and returns its entry for the index. */
const writeList = (list: string, members: typeof photos) => {
  mkdirSync(path.join(OUT, "v2", list), { recursive: true });

  const pages = Array.from(
    { length: Math.ceil(members.length / PAGE_SIZE) },
    (_, index) => {
      const body = `${JSON.stringify(
        {
          photos: members
            .slice(index * PAGE_SIZE, (index + 1) * PAGE_SIZE)
            .map((member) => member.photo),
        },
        null,
        2
      )}\n`;

      const page = `v2/${list}/page-${index + 1}-${sha256(body)}.json`;
      writeFileSync(path.join(OUT, page), body);

      return page;
    }
  );

  return {
    pageCount: pages.length,
    pageSize: PAGE_SIZE,
    pages,
    photoCount: members.length,
  };
};

const albumLists = Object.entries(ALBUMS).map(([id, { members, title }]) => {
  const chosen = members.map((index) => {
    const member = photos[index];

    if (member === undefined) {
      throw new Error(`Album ${id} names seed ${index}, which does not exist.`);
    }

    return member;
  });

  return [
    `albums/${id}`,
    {
      ...writeList(`albums/${id}`, chosen),
      cover: chosen[0]?.photo.sizes.w480,
      title,
    },
  ] as const;
});

const lists = {
  all: writeList("all", photos),
  ...Object.fromEntries(albumLists),
  ...Object.fromEntries(
    Object.entries(TAGS).map(([id, label]) => [
      `tags/${id}`,
      {
        ...writeList(
          `tags/${id}`,
          photos.filter((member) => member.tags.includes(Number(id)))
        ),
        label,
      },
    ])
  ),
};

writeFileSync(
  path.join(OUT, "v2", "index.json"),
  `${JSON.stringify({ generatedAt: GENERATED_AT, lists, version: 2 }, null, 2)}\n`
);
