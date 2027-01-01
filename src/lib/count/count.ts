/* Counts how the site is used, without cookies or names (see /privacy/).
   Everything that leaves the browser goes through `filter.ts`.

   `VisitCount.astro` decides in the page whether this visit is counted, and
   only then loads this file and sets `window.visits`. Other scripts count
   with `window.visits?.push([event])` and do not import this file, so that
   a visit that is not counted loads nothing. */
import { elsewhere, projects } from "../../data/site";

/** The switch. While it is off nothing is loaded or sent, and nothing is
    stored but the mark. */
export const COUNTING = false;

export const HOST = "www.parthm.dev";

/** The only thing counting stores: this browser asked not to be counted. */
export const MARK = "do-not-count";

/** The projects the filter knows by name. Any other is "other". */
const PROJECTS = new Set(["beacon", "mote", "orbis", "versos"]);

type Visit = [
  event:
    | "$pageview"
    | "elsewhere_opened"
    | "photo_opened"
    | "photo_tag_chosen"
    | "project_site_opened",
  fields?: { link: string } | { project: string },
];

export type Send = (...visit: Visit) => void;

declare global {
  interface Window {
    /** What to count, with `push`. Unset when this visit is not counted. */
    visits?: Visit[] | undefined;
  }
}

/** True when this browser asked not to be counted, in this tab or another. */
export const isMarked = (): boolean => {
  try {
    return localStorage.getItem(MARK) !== null;
  } catch {
    return true;
  }
};

/** What to count for a link: a project's own site, or one under "Elsewhere". */
const visitTo = (href: string): Visit | null => {
  const project = projects.find(({ site }) => site === href);

  if (project !== undefined) {
    const name = project.url?.split("/")[2] ?? "";

    return [
      "project_site_opened",
      { project: PROJECTS.has(name) ? name : "other" },
    ];
  }

  const link = elsewhere.find(({ url }) => url === href);

  return link === undefined
    ? null
    : ["elsewhere_opened", { link: link.counted }];
};

const countLink = (event: MouseEvent) => {
  /* A middle click opens a link too; a right click does not. */
  if (event.button > 1 || !(event.target instanceof Element)) {
    return;
  }

  const visit = visitTo(
    event.target.closest<HTMLAnchorElement>("a[href]")?.href ?? ""
  );

  if (visit !== null) {
    window.visits?.push(visit);
  }
};

/** Loads the SDK and sends the calls that waited for it. */
const loadSdk = async () => {
  try {
    // oxlint-disable-next-line effect/noDynamicImports -- the SDK is 70 kB, so it waits until the page has loaded
    const { startSdk } = await import("./sdk");
    const send = startSdk();
    const waiting = window.visits ?? [];

    for (const visit of waiting) {
      send(...visit);
    }

    /* From here on a call is sent at once. */
    waiting.push = (...visits) => {
      for (const visit of visits) {
        send(...visit);
      }

      return visits.length;
    };
  } catch {
    /* A blocked or broken SDK must not reach the page. */
    window.visits = undefined;
  }
};

/** Counts the links, and the page again when Back shows it. */
export const startCounting = (): void => {
  document.addEventListener("click", countLink);
  document.addEventListener("auxclick", countLink);
  window.addEventListener("pageshow", (event) => {
    /* Back and Forward can show a kept page without running it again. */
    if (event.persisted) {
      window.visits?.push(["$pageview"]);
    }
  });
  window.addEventListener(
    "load",
    () => {
      void loadSdk();
    },
    { once: true }
  );
};
