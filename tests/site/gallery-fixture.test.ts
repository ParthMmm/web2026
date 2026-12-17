import { expect, test } from "bun:test";
import { createHash } from "node:crypto";
import path from "node:path";

import sharp from "sharp";

import { SIZE_KEYS } from "../../src/lib/gallery";
import {
  parseIndex,
  parsePage,
  parseTags,
} from "../../src/lib/gallery-manifest";

const FIXTURE = path.join(import.meta.dir, "../fixtures/gallery/public");
const FILE_HASH = /-(?<sha>[0-9a-f]{64})\.webp$/u;

const fileHash = async (file: string) =>
  createHash("sha256")
    .update(
      new Uint8Array(await Bun.file(path.join(FIXTURE, file)).arrayBuffer())
    )
    .digest("hex");

test("the smoke check's seeded gallery follows the index and page contract, file for file", async () => {
  const index = parseIndex(
    await Bun.file(path.join(FIXTURE, "v2/index.json")).json()
  );

  if (index === null) {
    throw new Error(
      "tests/fixtures/gallery/public/v2/index.json does not follow the contract."
    );
  }

  const pages = await Promise.all(
    index.pages.map(async (page) => ({
      hash: await fileHash(page),
      page,
      photos: parsePage(await Bun.file(path.join(FIXTURE, page)).json()),
    }))
  );

  const photos = pages.flatMap((page) => page.photos ?? []);
  expect(index.pages.length).toBeGreaterThan(1);
  expect(pages.filter((page) => page.photos === null)).toEqual([]);
  expect(
    pages.filter((page) => !page.page.includes(`-${page.hash}.json`))
  ).toEqual([]);
  expect(photos).toHaveLength(index.photoCount);

  const sizes = photos.flatMap((photo) =>
    SIZE_KEYS.map((key) => photo.sizes[key])
  );

  const wrong = await Promise.all(
    sizes.map(async (size) => {
      const data = new Uint8Array(
        await Bun.file(path.join(FIXTURE, size.path)).arrayBuffer()
      );

      const { format, width, height } = await sharp(data).metadata();
      const sha = createHash("sha256").update(data).digest("hex");

      return [
        format !== "webp" || width !== size.width || height !== size.height
          ? `${size.path} is ${format} ${width}x${height}`
          : null,
        sha === FILE_HASH.exec(size.path)?.groups?.sha
          ? null
          : `${size.path} has hash ${sha}`,
      ];
    })
  );

  expect(photos.length).toBeGreaterThan(0);
  expect(wrong.flat().filter((problem) => problem !== null)).toEqual([]);
});

test("each tag list in the seeded gallery holds its photos from the all list, in the same order, on pages named by their hash", async () => {
  const raw: unknown = await Bun.file(
    path.join(FIXTURE, "v2/index.json")
  ).json();

  const readList = async (list: Parameters<typeof parseIndex>[1]) => {
    const index = parseIndex(raw, list);

    if (index === null) {
      throw new Error(`${list} does not follow the contract.`);
    }

    const pages = await Promise.all(
      index.pages.map(async (page) => ({
        hash: await fileHash(page),
        page,
        photos: parsePage(await Bun.file(path.join(FIXTURE, page)).json()),
      }))
    );

    expect(pages.filter((page) => page.photos === null)).toEqual([]);
    expect(
      pages.filter((page) => !page.page.includes(`-${page.hash}.json`))
    ).toEqual([]);
    const ids = pages.flatMap((page) => page.photos ?? []).map((p) => p.id);
    expect(ids).toHaveLength(index.photoCount);

    return ids;
  };

  const all = await readList("all");
  const tags = parseTags(raw);

  expect(tags.map((tag) => tag.label)).toEqual(["Fields", "Film"]);
  const fields = await readList("tags/2");
  expect(fields.length).toBeGreaterThan(3);

  for (const tag of tags) {
    // oxlint-disable-next-line no-await-in-loop -- one list at a time keeps a failure readable
    const ids = await readList(tag.list);
    expect(ids).toEqual(all.filter((id) => ids.includes(id)));
  }
});
