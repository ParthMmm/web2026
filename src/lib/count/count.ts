/* Counts how the site is used, without cookies or names (see /privacy/).
   Everything that leaves the browser goes through `filter.ts`.

   The code that decides whether a visit is counted, and that takes the
   events, is in the page itself (`VisitCount.astro`), so a visit that is not
   counted loads nothing. Count with `window.visits?.count(event, fields)`,
   and import only types from here in the browser. */
import { elsewhere, projects } from "../../data/site";

/** The switch. While it is off nothing is loaded or sent, and nothing is
    stored but the mark. */
export const COUNTING = false;

/** The only address that is counted, with no other port or scheme. */
export const ORIGIN = "https://www.parthm.dev";

/** The only thing counting stores: this browser asked not to be counted. */
export const MARK = "do-not-count";

/** Events that may wait for the SDK; the rest are dropped. */
export const MAX_WAITING = 50;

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

export interface Visits {
  /** Counts one event, unless this browser has the mark by now. */
  count: Send;
  /** True when this browser asked not to be counted, in this tab or another,
      or when that cannot be read. */
  isMarked: () => boolean;
  /** Sends what waited with `send`, and every later event at once. */
  sendWith: (send: Send) => void;
}

declare global {
  interface Window {
    /** Unset when this visit is not counted. */
    visits?: Visits;
  }
}

/** What to count for a click on a link, by the link's full address: a
    project's own site, or a place under "Elsewhere". */
export const countedLinks: Record<string, Visit> = Object.fromEntries([
  ...projects.flatMap(({ site, url = "" }): [string, Visit][] => {
    const name = url.split("/")[2] ?? "";

    return site === undefined
      ? []
      : [
          [
            new URL(site).href,
            [
              "project_site_opened",
              { project: PROJECTS.has(name) ? name : "other" },
            ],
          ],
        ];
  }),
  ...elsewhere.map(({ counted, url }): [string, Visit] => [
    new URL(url).href,
    ["elsewhere_opened", { link: counted }],
  ]),
]);
