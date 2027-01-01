/* Counts how the site is used, without cookies or names (see /privacy/).
   Everything that leaves the browser goes through `filter.ts`. */

/** The switch. While it is off nothing is loaded or sent, and nothing is
    stored but the mark. */
const COUNTING = false;

const HOST = "www.parthm.dev";

/** The only thing counting stores: this browser asked not to be counted. */
const MARK = "do-not-count";

/** Calls that may wait for the SDK; the rest are dropped. */
const MAX_WAITING = 50;

/** The projects the filter knows by name. Any other is "other". */
const PROJECTS = new Set(["beacon", "mote", "orbis", "versos"]);

type CountedEvent =
  | "$pageview"
  | "elsewhere_opened"
  | "photo_opened"
  | "photo_tag_chosen"
  | "project_site_opened";

export type Send = (
  event: CountedEvent,
  fields?: { link?: string; project?: string }
) => void;

let send: Send | null = null;

/** Counts one step. It does nothing unless this browser is counted. */
export const count: Send = (event, fields) => {
  send?.(event, fields);
};

/** True when this browser asked not to be counted, in this tab or another. */
export const isMarked = (): boolean => {
  try {
    return localStorage.getItem(MARK) !== null;
  } catch {
    /* The mark cannot be read, so it may be there. */
    return true;
  }
};

const isCounted = () =>
  location.hostname === HOST &&
  !navigator.webdriver &&
  !(
    "globalPrivacyControl" in navigator &&
    navigator.globalPrivacyControl === true
  ) &&
  !isMarked();

/** `/?count=no` sets the mark and `/?count=yes` takes it away. */
const answerCountLink = () => {
  const choice = new URLSearchParams(location.search).get("count");
  const line = document.querySelector("#count-answer");

  if (line === null || (choice !== "no" && choice !== "yes")) {
    return;
  }

  try {
    if (choice === "no") {
      localStorage.setItem(MARK, "1");
      line.textContent = "Done. This browser is not counted.";
    } else {
      localStorage.removeItem(MARK);
      line.textContent = "Done. This browser may be counted again.";
    }
  } catch {
    line.textContent =
      "That did not work. This browser blocks storage, so your choice cannot be kept.";
  }
};

/** Counts a link to a project's own site, or one under "Elsewhere". */
const countLink = (event: MouseEvent) => {
  /* A middle click opens a link too; a right click does not. */
  if (event.button > 1 || !(event.target instanceof Element)) {
    return;
  }

  const { project, elsewhere } =
    event.target.closest<HTMLAnchorElement>("a[href]")?.dataset ?? {};

  if (project !== undefined) {
    count("project_site_opened", {
      project: PROJECTS.has(project) ? project : "other",
    });
  } else if (elsewhere !== undefined) {
    count("elsewhere_opened", { link: elsewhere });
  }
};

/** Loads the SDK and sends the calls that waited for it. */
const loadSdk = async (waiting: readonly (() => void)[]) => {
  try {
    // oxlint-disable-next-line effect/noDynamicImports -- the SDK is 70 kB, so it stays out of the page's own scripts
    const { startSdk } = await import("./sdk");
    send = startSdk();

    for (const call of waiting) {
      call();
    }
  } catch {
    /* A blocked or broken SDK must not reach the page. */
    send = null;
  }
};

/** Answers the do-not-count links, and counts this browser if it may be
    counted. */
export const startCounting = (): void => {
  answerCountLink();

  if (!COUNTING || !isCounted()) {
    return;
  }

  const waiting: (() => void)[] = [];

  send = (event, fields) => {
    if (waiting.length < MAX_WAITING) {
      waiting.push(() => {
        count(event, fields);
      });
    }
  };

  count("$pageview");
  document.addEventListener("click", countLink);
  document.addEventListener("auxclick", countLink);
  window.addEventListener("pageshow", (event) => {
    /* Back and Forward can show a kept page without running it again. */
    if (event.persisted) {
      count("$pageview");
    }
  });
  window.addEventListener(
    "load",
    () => {
      void loadSdk(waiting);
    },
    { once: true }
  );
};
