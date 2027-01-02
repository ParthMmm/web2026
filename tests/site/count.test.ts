/* The visit count in a real browser. The built site is served as
   www.parthm.dev and a made-up server takes what the browser sends, so
   nothing reaches the real site or events.parthm.me. */

import { afterAll, beforeAll, expect, test } from "bun:test";
import path from "node:path";

import type { Browser, BrowserContext, Page, Route } from "playwright-core";
import { chromium } from "playwright-core";

import { builtSite, FIXTURE_GALLERY_URL } from "./built-site";

const SITE = "https://www.parthm.dev";
const EVENTS = "https://events.parthm.me/";
const GALLERY = path.join(import.meta.dir, "../fixtures/gallery/public");
const SDK_FILE = /\/_astro\/VisitCountStart\.[^/]*\.js$/u;
const TIMEOUT = 60_000;

/** What each page knows and may never send. */
const SECRETS = [
  "Nina",
  "INV-7731",
  "code=",
  "Road trip",
  "mail.example",
  "Winter drive",
  "/projects/mote",
];

/* The last part turns the SDK's debug mode on, which stores a key. */
const QUERY = "code=INV-7731&name=Nina%20Simone&__posthog_debug=true";

/* `bun test` has no DOM types, so what runs in the page is text. */
const PLANT_TITLE = `Object.defineProperty(Document.prototype, "title", { get: () => "Road trip by Nina Simone" })`;

/* Neither the site nor the SDK counts an automated browser. */
const LOOK_LIKE_A_PERSON = `
  Object.defineProperty(navigator, "webdriver", { get: () => false });
  Object.defineProperty(navigator, "userAgentData", { get: () => null });`;

const PRIVACY_CONTROL = `Object.defineProperty(navigator, "globalPrivacyControl", { get: () => true })`;

const BLOCK_STORAGE = `Object.defineProperty(window, "localStorage", {
  get: () => { throw new DOMException("Blocked", "SecurityError"); },
})`;

const STORED = `({
  cookies: document.cookie,
  local: Object.keys(localStorage),
  session: Object.keys(sessionStorage),
})`;

const NOTHING = { cookies: "", local: [], session: [] };
const ONLY_THE_MARK = { ...NOTHING, local: ["do-not-count"] };

const throwErrors = (message: string) => `
  reportError(new TypeError("${message}"));
  void Promise.reject(new RangeError("${message}"));`;

let browser: Browser;

beforeAll(async () => {
  builtSite(FIXTURE_GALLERY_URL);
  builtSite(FIXTURE_GALLERY_URL, true);
  const executablePath = Bun.which("google-chrome");
  /* A request that gets past the routes in `open` finds no address. */
  const args = ["--host-resolver-rules=MAP * ~NOTFOUND"];
  browser = await chromium.launch(
    executablePath === null
      ? { args, channel: "chrome" }
      : { args, executablePath }
  );
}, 240_000);

afterAll(async () => {
  await browser.close();
});

interface Visit {
  counting?: boolean;
  filtered?: boolean;
  robot?: boolean;
  host?: string;
  /** Scripts that run before the page's own. */
  before?: string[];
  answer?: "ok" | "busy" | "blocked" | "hanging";
  /** The SDK file is answered once this is done. */
  sdkAfter?: Promise<unknown>;
}

interface Opened extends AsyncDisposable {
  context: BrowserContext;
  page: Page;
  /** The body of each request to the events server, unzipped. */
  sent: string[];
  /** The path of each script file the page asked for. */
  scripts: string[];
  errors: string[];
}

const open = async ({
  answer = "ok",
  before = [],
  counting = true,
  filtered = true,
  host = SITE,
  robot = false,
  sdkAfter,
}: Visit = {}): Promise<Opened> => {
  const { dir } = builtSite(FIXTURE_GALLERY_URL, counting);

  const context = await browser.newContext({
    userAgent:
      "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36",
  });

  const sent: string[] = [];
  const scripts: string[] = [];
  const held: Route[] = [];
  const errors: string[] = [];

  const answerEvents = async (route: Route) => {
    const body = new Uint8Array(route.request().postDataBuffer() ?? []);
    const text = body[0] === 0x1f ? Bun.gunzipSync(body) : body;
    sent.push(`${route.request().url()}\n${new TextDecoder().decode(text)}`);

    if (answer === "blocked") {
      await route.abort();
    } else if (answer === "hanging") {
      held.push(route);
    } else {
      await route.fulfill({
        headers: { "access-control-allow-origin": "*" },
        json: {},
        status: answer === "ok" ? 200 : 503,
      });
    }
  };

  const answerSite = async (route: Route, pathname: string) => {
    const file = path.join(
      dir,
      pathname.endsWith("/") ? `${pathname}index.html` : pathname
    );

    if (!(await Bun.file(file).exists())) {
      await route.fulfill({ path: path.join(dir, "404.html"), status: 404 });
    } else if (SDK_FILE.test(pathname)) {
      await sdkAfter;
      const code = await Bun.file(file).text();
      await route.fulfill({
        body: filtered
          ? code
          : code.replace(/before_send:(?=\w+=>)/u, "unfiltered:"),
        contentType: "text/javascript",
      });
    } else {
      await route.fulfill({ path: file });
    }
  };

  await context.route("**/*", async (route) => {
    const url = route.request().url();

    if (url.startsWith(EVENTS)) {
      await answerEvents(route);
    } else if (url.startsWith(host)) {
      await answerSite(route, new URL(url).pathname);
    } else if (url.startsWith(FIXTURE_GALLERY_URL)) {
      await route.fulfill({
        headers: { "access-control-allow-origin": "*" },
        path: path.join(GALLERY, url.slice(FIXTURE_GALLERY_URL.length)),
      });
    } else {
      await route.abort();
    }
  });

  for (const script of robot ? before : [LOOK_LIKE_A_PERSON, ...before]) {
    // oxlint-disable-next-line no-await-in-loop -- the scripts run in this order
    await context.addInitScript(script);
  }

  const page = await context.newPage();
  await page.clock.install();
  page.on("request", (request) => {
    if (request.resourceType() === "script") {
      scripts.push(new URL(request.url()).pathname);
    }
  });
  page.on("pageerror", (error) => errors.push(error.message));

  return {
    [Symbol.asyncDispose]: async () => {
      /* The routes stay until the context is gone: without them a held
         request would go on to the network. */
      await Promise.allSettled(
        held.map(async (route) => {
          await route.abort();
        })
      );
      await context.close();
    },
    context,
    errors,
    page,
    scripts,
    sent,
  };
};

/** Waits until the page has sent every one of `parts`. */
const untilSent = async ({ page, sent }: Opened, ...parts: string[]) => {
  const deadline = Date.now() + 15_000;

  const missing = () =>
    parts.filter((part) => !sent.some((body) => body.includes(part)));

  while (missing().length > 0) {
    if (Date.now() > deadline) {
      throw new Error(
        `Never sent: ${missing().join(", ")}\nSent: ${sent.join("\n")}`
      );
    }

    // oxlint-disable-next-line no-await-in-loop -- each pass moves the page's clock on
    await page.clock.runFor(500);
  }

  return sent.join("\n");
};

const visitPlanted = async (visit: Opened, address: string) => {
  await visit.page.goto(`${SITE}${address}`, {
    referer: "https://mail.example/?to=nina",
  });
  expect(await visit.page.evaluate("document.referrer")).toContain(
    "mail.example"
  );
  await untilSent(visit, "$pageview");
  await visit.page.evaluate(throwErrors("No list named Winter drive"));

  return await untilSent(visit, "TypeError", "RangeError");
};

const times = (bytes: string, event: string) =>
  bytes.split(`"event":"${event}"`).length - 1;

test(
  "a project page sends its route, its links and its errors, and nothing private",
  async () => {
    await using visit = await open({ before: [PLANT_TITLE] });
    await visitPlanted(visit, `/projects/mote/?${QUERY}`);
    await visit.page.getByRole("link", { name: "Visit motehall.com" }).click();
    expect(
      times(await untilSent(visit, '"project":"mote"'), "project_site_opened")
    ).toBe(1);
    await visit.page
      .getByRole("link", { exact: true, name: "motehall.com" })
      .click({ modifiers: ["ControlOrMeta"] });
    await visit.page.getByRole("link", { exact: true, name: "GitHub" }).click();

    const bytes = await untilSent(visit, '"link":"github"');

    expect(bytes).toContain('"$pathname":"/projects/:page"');
    expect(times(bytes, "$pageview")).toBe(1);
    /* One for the button above, and one for the link in the text. */
    expect(times(bytes, "project_site_opened")).toBe(2);
    expect(bytes.split('"project":"mote"')).toHaveLength(3);
    expect(times(bytes, "elsewhere_opened")).toBe(1);
    expect(SECRETS.filter((secret) => bytes.includes(secret))).toEqual([]);
    expect(await visit.page.evaluate(STORED)).toEqual(NOTHING);
    expect(await visit.context.cookies()).toEqual([]);
  },
  TIMEOUT
);

test(
  "the photos page sends an opened photo and a chosen tag once, without saying which",
  async () => {
    await using visit = await open({ before: [PLANT_TITLE] });
    await visitPlanted(visit, `/photos/?${QUERY}`);
    await visit.page.locator(".photo-tile").first().click();
    const photo = new URL(visit.page.url()).hash.slice(1);
    await visit.page.getByRole("button", { name: "Next photo" }).click();
    await visit.page.getByRole("button", { name: "Close" }).click();
    const tag = visit.page.getByRole("radio").nth(1);
    const label = (await tag.textContent()) ?? "";
    await tag.click();
    await visit.page.getByRole("radio", { name: "All" }).click();
    const bytes = await untilSent(visit, "photo_opened", "photo_tag_chosen");
    expect(await visit.page.evaluate(STORED)).toEqual(NOTHING);

    expect(bytes).toContain('"$pathname":"/photos"');
    expect(times(bytes, "photo_opened")).toBe(1);
    expect(times(bytes, "photo_tag_chosen")).toBe(1);
    expect(photo).not.toBe("");
    expect(label).not.toBe("");
    expect(
      [...SECRETS, photo, label].filter((secret) => bytes.includes(secret))
    ).toEqual([]);
  },
  TIMEOUT
);

/* Proves that the two tests above can fail. */
test(
  "with the filter taken out, the same page sends private text",
  async () => {
    await using visit = await open({ before: [PLANT_TITLE], filtered: false });
    const bytes = await visitPlanted(visit, `/projects/mote/?${QUERY}`);

    /* The SDK's own settings already keep the referrer back. */
    expect(SECRETS.filter((secret) => !bytes.includes(secret))).toEqual([
      "mail.example",
    ]);
  },
  TIMEOUT
);

/* /work/ has no script file of its own, so any is the visit count's. That
   is asked for at the load event, which each `goto` waits for. */
test.each<[string, Visit]>([
  ["switched off", { counting: false }],
  ["with Global Privacy Control", { before: [PRIVACY_CONTROL] }],
  ["in an automated browser", { robot: true }],
  ["at another address", { host: "https://preview.example" }],
  ["at another port", { host: `${SITE}:8443` }],
])(
  "%s, a visit loads and sends nothing, and only the do-not-count link stores anything",
  async (_name, options) => {
    await using visit = await open(options);
    const { page } = visit;
    const address = `${options.host ?? SITE}/work/`;
    await page.goto(address);
    expect(await page.evaluate(STORED)).toEqual(NOTHING);

    await page.goto(`${address}?count=no`);
    await page.getByText("Done. This browser is not counted.").waitFor();
    expect(await page.evaluate(STORED)).toEqual(ONLY_THE_MARK);

    await page.goto(`${address}?count=yes`);
    await page.getByText("Done. This browser may be counted again.").waitFor();
    expect(await page.evaluate(STORED)).toEqual(NOTHING);
    expect(await visit.context.cookies()).toEqual([]);
    expect([...visit.scripts, ...visit.sent]).toEqual([]);
  },
  TIMEOUT
);

test(
  "the do-not-count link stops counting, and its opposite brings it back",
  async () => {
    await using visit = await open();
    const { page } = visit;
    await page.goto(`${SITE}/work/?count=no`);
    await page.getByText("Done. This browser is not counted.").waitFor();
    await page.goto(`${SITE}/work/`);
    expect([...visit.scripts, ...visit.sent]).toEqual([]);
    expect(await page.evaluate(STORED)).toEqual(ONLY_THE_MARK);

    await page.goto(`${SITE}/work/?count=yes`);
    await page.getByText("Done. This browser may be counted again.").waitFor();
    await untilSent(visit, "$pageview");
    expect(visit.scripts.some((file) => SDK_FILE.test(file))).toBe(true);
    expect(await page.evaluate(STORED)).toEqual(NOTHING);
  },
  TIMEOUT
);

test(
  "the do-not-count link also stops a tab that is already open",
  async () => {
    await using visit = await open();
    await visit.page.goto(`${SITE}/`);
    await untilSent(visit, "$pageview");

    const other = await visit.context.newPage();
    await other.goto(`${SITE}/?count=no`);
    await other.getByText("Done. This browser is not counted.").waitFor();
    await visit.page.evaluate(throwErrors("After the mark"));
    await visit.page.getByRole("link", { exact: true, name: "GitHub" }).click();

    /* A later click that is counted shows that the earlier ones were not. */
    await other.goto(`${SITE}/?count=yes`);
    await other.getByText("Done. This browser may be counted again.").waitFor();
    await visit.page.getByRole("link", { name: "LinkedIn" }).click();
    const bytes = await untilSent(visit, '"link":"linkedin"');

    expect(times(bytes, "elsewhere_opened")).toBe(1);
    expect(times(bytes, "$exception")).toBe(0);
  },
  TIMEOUT
);

/** Opens a page with its clock stopped, so that what the SDK has waiting leaves
    only when the test moves the clock on. */
const openStopped = async (visit: Opened, address: string) => {
  await visit.page.goto(`${SITE}${address}`);
  await visit.page.clock.pauseAt(Date.now() + 1000);
};

/** Opens a do-not-count link in a tab of its own. */
const choose = async ({ context }: Opened, choice: "no" | "yes") => {
  const tab = await context.newPage();
  await tab.goto(`${SITE}/work/?count=${choice}`);
  await tab.getByText(/^Done\./u).waitFor();
};

/** Counts a click on LinkedIn and returns all that was sent up to it, which
    shows that what is missing was dropped and is not just late. */
const sendLater = async (visit: Opened) => {
  await choose(visit, "yes");
  await visit.page.getByRole("link", { name: "LinkedIn" }).click();

  return await untilSent(visit, '"link":"linkedin"');
};

test(
  "an event that waits in the SDK is not sent after the do-not-count link",
  async () => {
    await using visit = await open();
    await openStopped(visit, "/projects/mote/");
    await untilSent(visit, "$pageview");
    await visit.page.getByRole("link", { exact: true, name: "GitHub" }).click();
    await choose(visit, "no");
    await visit.page.clock.runFor(10_000);

    expect(await sendLater(visit)).not.toContain('"link":"github"');
  },
  TIMEOUT
);

test(
  "a failed request is not tried again after the do-not-count link",
  async () => {
    await using visit = await open({ answer: "busy" });
    const { page, sent } = visit;

    const tries = () =>
      sent.filter((body) => body.includes("/projects/:page")).length;

    await openStopped(visit, "/projects/mote/");

    const refused = page.waitForResponse((response) =>
      response.url().startsWith(EVENTS)
    );

    await untilSent(visit, "$pageview");
    const answer = await refused;
    await answer.finished();
    expect(tries()).toBe(1);
    await choose(visit, "no");
    await page.clock.runFor(60_000);
    await sendLater(visit);

    /* The page view, and the later click. */
    expect(tries()).toBe(2);
  },
  TIMEOUT
);

test(
  "a page that closes sends what waits, but not after the do-not-count link",
  async () => {
    await using visit = await open();
    const { page } = visit;
    /* Playwright cannot see what a page sends while it goes away, so the page
       only hears that it closes. Its clock stays stopped. */
    const hide = `void window.dispatchEvent(new PageTransitionEvent("pagehide"))`;
    await openStopped(visit, "/projects/mote/");
    await untilSent(visit, "$pageview");
    await page.getByRole("link", { name: "Visit motehall.com" }).click();

    const answered = page.waitForEvent("requestfinished", (request) =>
      request.url().startsWith(EVENTS)
    );

    await page.evaluate(hide);
    await answered;
    expect(visit.sent.join("\n")).toContain('"project":"mote"');

    await page.getByRole("link", { exact: true, name: "GitHub" }).click();
    await choose(visit, "no");
    await page.evaluate(hide);

    expect(await sendLater(visit)).not.toContain('"link":"github"');
  },
  TIMEOUT
);

test(
  "what is clicked before the SDK is there is sent once, unless the browser had the mark",
  async () => {
    const sdk = Promise.withResolvers<null>();
    await using visit = await open({ sdkAfter: sdk.promise });
    const { page } = visit;
    await page.goto(`${SITE}/projects/mote/`);
    await page.getByRole("link", { name: "Visit motehall.com" }).click();

    const other = await visit.context.newPage();
    await other.goto(`${SITE}/work/?count=no`);
    await other.getByText("Done. This browser is not counted.").waitFor();
    await page.getByRole("link", { exact: true, name: "GitHub" }).click();
    await other.goto(`${SITE}/work/?count=yes`);
    await other.getByText("Done. This browser may be counted again.").waitFor();
    expect(visit.sent).toEqual([]);
    sdk.resolve(null);
    await page.getByRole("link", { name: "LinkedIn" }).click();
    const bytes = await untilSent(visit, '"link":"linkedin"');

    expect(times(bytes, "project_site_opened")).toBe(1);
    expect(times(bytes, "elsewhere_opened")).toBe(1);
  },
  TIMEOUT
);

test(
  "a mark that is set while the page loads keeps the SDK from loading",
  async () => {
    await using visit = await open({
      before: [
        `addEventListener("DOMContentLoaded", () => { localStorage.setItem("do-not-count", "1"); })`,
      ],
    });

    await visit.page.goto(`${SITE}/work/`);
    expect(await visit.page.evaluate("window.visits !== undefined")).toBe(true);
    expect(await visit.page.evaluate(STORED)).toEqual(ONLY_THE_MARK);
    expect([...visit.scripts, ...visit.sent]).toEqual([]);
  },
  TIMEOUT
);

test(
  "no more than 50 events wait for the SDK",
  async () => {
    const sdk = Promise.withResolvers<null>();
    await using visit = await open({ sdkAfter: sdk.promise });
    await visit.page.goto(`${SITE}/work/`);
    await visit.page.evaluate(
      `for (let i = 0; i < 60; i += 1) { window.visits.count("photo_opened"); }`
    );
    sdk.resolve(null);
    await untilSent(visit, "photo_opened");
    await visit.page.getByRole("link", { name: "LinkedIn" }).click();
    const bytes = await untilSent(visit, '"link":"linkedin"');

    /* The page view was the first of the 50. */
    expect(times(bytes, "$pageview")).toBe(1);
    expect(times(bytes, "photo_opened")).toBe(49);
  },
  TIMEOUT
);

test(
  "with storage blocked, the link says so, the page works and nothing is counted",
  async () => {
    await using visit = await open({ before: [BLOCK_STORAGE] });
    await visit.page.goto(`${SITE}/work/?count=no`);
    await visit.page.getByText(/^That did not work\./u).waitFor();
    await visit.page.getByRole("link", { name: "Photos" }).click();
    await visit.page.locator(".photo-tile").first().click();
    await visit.page.getByText(/^1 of \d+$/u).waitFor();

    /* The gallery loads its own scripts, and none of the visit count's. */
    expect(visit.scripts.length).toBeGreaterThan(0);
    expect(visit.scripts.filter((file) => SDK_FILE.test(file))).toEqual([]);
    expect([...visit.sent, ...visit.errors]).toEqual([]);
  },
  TIMEOUT
);

test.each(["busy", "blocked", "hanging"] as const)(
  "with the events server %s, the site works the same",
  async (answer) => {
    await using visit = await open({ answer });
    const { page } = visit;
    await page.goto(`${SITE}/photos/`);
    await untilSent(visit, "$pageview");
    await page.locator(".photo-tile").first().click();
    await page.getByText(/^1 of \d+$/u).waitFor();
    await page.getByRole("button", { name: "Close" }).click();
    await page.getByRole("link", { name: "Privacy" }).click();
    await page.getByRole("heading", { name: "Privacy" }).waitFor();

    expect(visit.errors).toEqual([]);
    expect(await page.evaluate(STORED)).toEqual(NOTHING);
  },
  TIMEOUT
);

test(
  "a page shown again by Back is counted again",
  async () => {
    await using visit = await open();
    await visit.page.goto(`${SITE}/`);
    await untilSent(visit, "$pageview");
    /* Playwright turns the browser's own page cache off. */
    await visit.page.evaluate(
      `void window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true }))`
    );
    await visit.page.getByRole("link", { exact: true, name: "GitHub" }).click();

    expect(times(await untilSent(visit, "github"), "$pageview")).toBe(2);
  },
  TIMEOUT
);
