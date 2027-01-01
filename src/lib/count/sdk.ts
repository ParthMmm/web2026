/* PostHog's SDK, set to send only what `filter.ts` lets through. `count.ts`
   loads this file in a chunk of its own; import it from nowhere else. */
import { ErrorTrackingExtensions } from "posthog-js/dist/extension-bundles";
import { posthog } from "posthog-js/dist/module.slim.no-external";

import { isMarked } from "./count";
import type { Send } from "./count";
import { beforeSend } from "./filter";

/** The page's route, such as "/projects/:page", which the layout writes at
    build time. Never the address. */
const route = () => document.documentElement.dataset.route ?? "/other";

/** Starts the SDK and returns what sends an event. */
export const startSdk = (): Send => {
  const filter = beforeSend("site", route);

  posthog.init("phc_visits", {
    advanced_disable_flags: true,
    api_host: "https://events.parthm.me",
    autocapture: false,
    /* Another tab can set the mark at any time, so each event checks it. */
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
    disable_external_dependency_loading: true,
    disable_session_recording: true,
    disable_surveys: true,
    extensionClasses: ErrorTrackingExtensions,
    person_profiles: "never",
    rageclick: false,
    save_campaign_params: false,
    save_referrer: false,
  });

  return (event, fields) => {
    posthog.capture(event, fields);
  };
};
