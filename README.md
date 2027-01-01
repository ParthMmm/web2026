# parthmangrola.com

Personal portfolio site.

## Stack

- [Astro](https://astro.build), fully static
- Tailwind CSS v4
- Cloudflare Workers static assets, deployed with [Alchemy](https://alchemy.run)
- A separate Worker at `now.parthm.dev` that reports what is playing now
- A photo API Worker in [`apps/api`](apps/api/README.md), with its own Alchemy stack
- A macOS photo library app in Rust, in [`apps/desktop`](apps/desktop/README.md)
- Bun

## Development

```sh
bun install
bun run dev
```

## Checks

```sh
bun run check      # oxlint, oxfmt, and the repo paths that Markdown files name
bun run typecheck  # the site, its .astro files, the tests and the now-playing Worker
bun run test       # builds the site and checks what it ships; runs the now-playing Worker tests
```

[`check.yml`](.github/workflows/check.yml) runs all three on every pull request and push. Two more workflows run when their paths change: [`api-contract.yml`](.github/workflows/api-contract.yml) checks `apps/api`, and [`desktop.yml`](.github/workflows/desktop.yml) runs `apps/desktop/scripts/check`.

`tools/astro-check` holds the `.astro` checker and its own TypeScript 5, because `@astrojs/check` cannot use TypeScript 7 yet.

## Build

```sh
bun run build
bun run preview
```

## Deploy

Alchemy's `default` profile authenticates the deployment. Run `bun alchemy login` if needed.

```sh
bun run plan      # shows the changes to both stacks, deploys nothing
bun run deploy    # asks before it changes each stack
bun run drift     # compares production with the state, repairs nothing
```

Each covers the site, then the photo API. `plan:site`, `deploy:site` and `drift:site` cover the site alone.

Production state lives in the remote Alchemy state store, encrypted. `alchemy dev` keeps its own in `.alchemy/` (ignored) and needs no login. The commands above refuse a missing or outdated remote store, and never create or upgrade it. Alchemy's `--backend cloudflare` skips that check.

Alchemy plans a production stack without state as all new, so that is refused too. Look for the old state first and copy it in with `tools/copy-state.ts`. If it is under another stage, such as `live_<user>`, stop: the tool keeps the stage's name. If the copy stops halfway, plans stay refused until you run it again. Before `--back`, move the old local stage folder away. Only for a stack that was never deployed, set `NEW_PRODUCTION_STACK` to its name for that one command.

In production, the photo buckets, the photo database and the now-playing Worker with its Durable Object are protected: a plan that would replace or delete one fails. To do it on purpose, deploy without `RemovalPolicy.protect` first. Protection starts with the first successful deploy that declares it, so that deploy must remove nothing.

## Photos

`/photos/` shows the photos published from Rune. The page is static; it fetches `<PUBLIC_GALLERY_URL>/v2/index.json` and the first page it names in the browser, so a publish or unpublish shows without a rebuild. It fetches the next page when the grid nears its end, and when a shared link names a photo on a later page. The tag buttons above the grid come from the index's tag lists: choosing one (click, or the arrow keys, Home and End) shows only that tag's photos and puts `?tag=<id>` in the URL, so a link to a tag works without a page per tag. A tag that no longer has photos says so. Above the tags, each album that holds a published photo shows as a link with its cover, title and count. Opening one shows only its published photos, in the order the owner set, with a link back to every photo; the URL carries `?album=<id>`, so an album is a link without a page per album, and Back returns to the gallery. An album that no longer has photos says so. The larger view shows a photo's title above it and its caption below it, as plain text with the caption's line breaks. While `PUBLIC_GALLERY_URL` is unset, the page says the gallery is not connected, carries `noindex`, stays out of the sitemap, and the masthead does not link to it.

To try it against seeded data:

```sh
bun tests/fixtures/gallery/serve.ts    # http://127.0.0.1:8787/gallery
PUBLIC_GALLERY_URL=http://127.0.0.1:8787/gallery bun run build
bun run preview
```

`bun tests/fixtures/gallery/generate.ts` redraws the fixture.

## Now playing

The Worker serves what is playing now as JSON. Sources, in order: Orbis Presence, Last.fm (NepTunes on the laptop), then MusicKit recently played. Copy `.env.example` to `.env` and fill in the ones you want. MusicKit needs a one-time Apple sign-in:

```sh
bun workers/now-playing/authorize.ts
```

That prints `APPLE_MUSIC_USER_TOKEN`. Apple expires it after about six months; run the script again then. Orbis Presence never includes your own listens, so `ORBIS_API_KEY` must belong to a different Person who can see you.
