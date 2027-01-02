/* PostHog's SDK, set to send only what `filter.ts` lets through. Only
   `VisitCountStart.astro` loads it, in a file of its own, once the page has
   loaded. */
import { ErrorTrackingExtensions } from "posthog-js/dist/extension-bundles";
import { posthog } from "posthog-js/dist/module.slim.no-external";

import type { Visits } from "./count";
import { beforeSend } from "./filter";

/** The page's route, such as "/projects/:page", which the layout writes at
    build time. Never the address. */
const route = () => document.documentElement.dataset.route ?? "/other";

/** Starts the SDK and gives it the events. */
export const startSdk = ({ isMarked, sendWith }: Visits): void => {
  const filter = beforeSend("site", route);

  posthog.init("phc_visits", {
    advanced_disable_flags: true,
    api_host: "https://events.parthm.me",
    autocapture: false,
    /* Also for the errors, which the SDK takes by itself. */
    before_send: (event) => (isMarked() ? null : filter(event)),
    capture_dead_clicks: false,
    capture_exceptions: {
      capture_console_errors: false,
      capture_unhandled_errors: true,
      capture_unhandled_rejections: true,
    },
    capture_heatmaps: false,
    capture_pageleave: false,
    capture_pageview: false,
    capture_performance: false,
    cookieless_mode: "always",
    /* Or `?__posthog_debug=true` turns it on, and the SDK stores that. */
    debug: false,
    disable_external_dependency_loading: true,
    disable_session_recording: true,
    disable_surveys: true,
    extensionClasses: ErrorTrackingExtensions,
    person_profiles: "never",
    rageclick: false,
    save_campaign_params: false,
    save_referrer: false,
  });

  /* `before_send` runs when an event is taken, but the event leaves up to
     three seconds later, or when a failed request is tried again. The SDK
     asks this before every request, also when the page closes, and drops a
     refused one. It is in the SDK's types but is not a documented option, so
     tests/site/count.test.ts checks all three after an SDK update. */
  const { rateLimiter } = posthog;
  const isLimited = rateLimiter.isServerRateLimited.bind(rateLimiter);
  rateLimiter.isServerRateLimited = (batchKey) =>
    isMarked() || isLimited(batchKey);

  sendWith((event, fields) => {
    posthog.capture(event, fields);
  });
};
