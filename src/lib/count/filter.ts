/* oxlint-disable anti-slop/no-known-value-widening, anti-slop/no-runtime-typeof, anti-slop/no-shape-in-symbol-names, anti-slop/no-unknown-parameters, anti-slop/no-unknown-returns, anti-slop/no-unsafe-dictionary-type, anti-slop/require-safety-comment-for-type-assertion, no-nested-ternary, prefer-named-capture-group, require-unicode-regexp, typescript/no-unsafe-type-assertion, typescript/prefer-nullish-coalescing, typescript/strict-boolean-expressions -- a copy of bloodstat/door/filter.ts in vanta-stack at a1ffe92, kept the same in Versos, Möte and Beacon; change it there first */
// What may be counted, as a list. Everything that is not on it is dropped.
// The apps use `beforeSend` as PostHog's `before_send`, and the door runs `filter` again on what arrives.
// The copies in Versos, Möte, web2026 and Beacon must stay the same as this one.

export type App = "versos" | "mote" | "site" | "beacon";

export type Dropped = "event" | "field" | "value" | "route" | "size";

export type Properties = Record<string, unknown>;

const METHODS = ["apple", "google", "passkey", "password", "other"];

/** Each event with the values its fields may have. */
const EVENTS: Record<App, Record<string, Record<string, readonly string[]>>> = {
  versos: {
    sign_in_done: { method: METHODS },
    apple_music_connected: {},
    import_started: { source: ["text", "link", "screenshot"] },
    import_done: { matched: ["all", "most", "some", "none"] },
    import_failed: {
      reason: [
        "not_connected",
        "rate_limited",
        "no_tracks",
        "bad_link",
        "unavailable",
        "stopped",
        "uncertain",
        "other",
      ],
    },
    playlist_shared: {},
    radar_scan_started: {},
  },
  mote: {
    invite_opened: {},
    sign_in_done: { method: METHODS },
    playgroup_joined: {},
    night_answered: {},
    free_days_marked: {},
    poll_voted: {},
    night_created: {},
    result_reported: {},
  },
  site: {
    project_site_opened: {
      project: ["beacon", "mote", "orbis", "versos", "other"],
    },
    elsewhere_opened: { link: ["email", "github", "linkedin", "x", "other"] },
    photo_opened: {},
    photo_tag_chosen: {},
    gallery_end_reached: {},
  },
  beacon: {
    sign_in_done: { method: METHODS },
    invite_opened: {},
    trip_joined: {},
    trip_created: {},
    stop_added: {},
    place_saved: {},
    reservation_added: {},
    agent_connected: {},
  },
};

/** Each app's pages. Any other page is counted as "/other", so an address never gets through. */
const ROUTES: Record<App, readonly string[]> = {
  versos: [
    "/",
    "/auth",
    "/home",
    "/oauth/consent",
    "/p/:id",
    "/playlist",
    "/playlist/:id",
    "/privacy",
    "/radar",
  ],
  mote: [
    "/",
    "/app",
    "/app/calendar",
    "/app/commander",
    "/app/commander/:id",
    "/app/events",
    "/app/events/:id",
    "/app/events/create",
    "/app/events/poll",
    "/app/formats",
    "/app/formats/:id",
    "/app/formats/create",
    "/app/formats/new",
    "/app/group-settings",
    "/app/hall",
    "/app/hall/past-nights",
    "/app/host",
    "/app/ledger",
    "/app/nights",
    "/app/players",
    "/app/players/:id",
    "/app/players/commander",
    "/app/players/commander/:id",
    "/app/profile",
    "/app/settings",
    "/app/stats",
    "/app/tournament/:id",
    "/app/tv",
    "/app/world",
    "/claim",
    "/groups/choose",
    "/live/:id",
    "/login",
    "/onboarding/group",
    "/poll/:id",
    "/privacy",
    "/reset-password",
    "/schedule",
    "/suggest",
    "/support",
    "/terms",
  ],
  site: [
    "/",
    "/404",
    "/photos",
    "/privacy",
    "/projects",
    "/projects/:page",
    "/work",
    "/work/:page",
  ],
  beacon: [
    "/",
    "/invite/:id",
    "/places",
    "/places/:id",
    "/places/:id/ratings",
    "/privacy",
    "/profile",
    "/settings",
    "/settings/agents",
    "/settings/agents/:id",
    "/settings/agents/approvals/:id",
    "/settings/agents/connect",
    "/settings/agents/history/:id",
    "/sign-in",
    "/today",
    "/trip/:id",
    "/trips",
    "/trips/:id",
  ],
};

const text = (shape: RegExp) => (value: unknown) =>
  typeof value === "string" && shape.test(value) ? value : undefined;

/** One of these names, or "Other". They are the names that the SDK gives. */
const named = (names: string) => (value: unknown) =>
  typeof value === "string"
    ? names.split(", ").includes(value)
      ? value
      : "Other"
    : undefined;

/** About the browser. The user agent, time zone, screen, address, title and referrer are not here on purpose. */
const BROWSER: Record<string, (value: unknown) => unknown> = {
  $browser: named(
    "Chrome, Safari, Mobile Safari, Firefox, Microsoft Edge, Chrome iOS, Firefox iOS, Samsung Internet, Android Mobile, " +
      "Opera, Opera Mini, Brave, DuckDuckGo, Vivaldi, Facebook Mobile, Google Search App, ChatGPT, Claude, Internet Explorer"
  ),
  $browser_version: (value) =>
    typeof value === "number" && value > 0 && value < 10_000
      ? Math.floor(value)
      : undefined,
  $os: named("Mac OS X, iOS, Windows, Android, Linux, Chrome OS"),
  $device_type: text(/^(Desktop|Mobile|Tablet)$/),
  $browser_language: text(/^[a-z]{2,3}(-[A-Z][a-z]{3})?(-([A-Z]{2}|\d{3}))?$/),
};

const list = (value: unknown): unknown[] => (Array.isArray(value) ? value : []);

export const object = (value: unknown): Properties =>
  typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Properties)
    : {};

const ASSET = /\/(?:assets|_astro)\/[\w.$~-]{1,80}\.js(?=$|[?#])/;

const count = (value: unknown) =>
  Number.isSafeInteger(value) && (value as number) >= 0 ? value : 0;

/**
 * The type of the error and where in our code it was. Never its message, and never a page's address.
 * Its causes are left out, and it keeps five places, so that it always fits in the door's 2 kB.
 */
const exceptions = (value: unknown) =>
  list(value)
    .slice(0, 1)
    .map((item) => {
      const { type, stacktrace } = object(item);

      return {
        // For a thrown object the SDK takes its `name`, which can be a person's.
        type:
          text(/^([A-Z][A-Za-z]{0,40})?(Error|Exception)$/)(type) ?? "Error",
        value: "",
        stacktrace: {
          type: "raw",
          frames: list(object(stacktrace).frames)
            .slice(-5)
            .map((entry) => {
              const frame = object(entry);

              return {
                platform: "web:javascript",
                filename:
                  (typeof frame.filename === "string" &&
                    ASSET.exec(frame.filename)?.[0]) ||
                  "elsewhere",
                function: text(/^[\w$.<>]{1,60}$/)(frame.function) ?? "?",
                lineno: count(frame.lineno),
                colno: count(frame.colno),
                in_app: frame.in_app === true,
              };
            }),
        },
      };
    });

/** The SDK itself puts about 30 on an event in an app. */
const MAX_FIELDS = 100;

/** The event's fields that are on the list, or null if the event itself is not. */
export const filter = (
  app: App,
  event: unknown,
  properties: Properties
): { properties: Properties | null; dropped: Dropped[] } => {
  const own =
    typeof event === "string" && Object.hasOwn(EVENTS[app], event)
      ? EVENTS[app][event]
      : undefined;

  if (!own && event !== "$pageview" && event !== "$exception") {
    return { properties: null, dropped: ["event"] };
  }

  if (Object.keys(properties).length > MAX_FIELDS) {
    return { properties: null, dropped: ["size"] };
  }

  const dropped: Dropped[] = [];
  const route = ROUTES[app].find((known) => known === properties.$pathname);

  if (!route) {
    dropped.push("route");
  }

  const kept: Properties = { $pathname: route ?? "/other" };

  if (event === "$exception") {
    kept.$exception_list = exceptions(properties.$exception_list);
  }

  for (const [field, value] of Object.entries(properties)) {
    if (Object.hasOwn(kept, field)) {
      continue;
    }

    const allowed = own && Object.hasOwn(own, field) ? own[field] : undefined;
    const check = Object.hasOwn(BROWSER, field) ? BROWSER[field] : undefined;

    if (!allowed && !check) {
      dropped.push("field");
      continue;
    }

    const clean = allowed
      ? allowed.find((known) => known === value)
      : check?.(value);

    if (clean === undefined) {
      dropped.push("value");
    } else {
      kept[field] = clean;
    }
  }

  return { properties: kept, dropped };
};

interface Sent {
  uuid: string;
  event: string;
  properties: Properties;
  timestamp?: Date;
}

/**
 * PostHog's `before_send` for an app. `route` gives the page's route, such as "/p/:id", never its address.
 * It builds a new event, because the SDK also puts the first address and referrer beside the properties.
 */
export const beforeSend =
  (app: App, route: () => string) =>
  (sent: Sent | null): Sent | null => {
    if (!sent) {
      return null;
    }

    const { properties } = filter(app, sent.event, {
      ...sent.properties,
      $pathname: route(),
    });

    if (!properties) {
      return null;
    }

    // The SDK drops an event without its token.
    const out: Sent = {
      uuid: sent.uuid,
      event: sent.event,
      properties: { ...properties, token: sent.properties.token },
    };

    if (sent.timestamp) {
      out.timestamp = sent.timestamp;
    }

    return out;
  };
