/* oxlint-disable anti-slop/no-unknown-parameters, require-unicode-regexp, typescript/no-unsafe-argument, unicorn/consistent-function-scoping -- a copy of bloodstat/door/filter.test.ts in vanta-stack at a1ffe92 */
import { expect, test } from "bun:test";

import { beforeSend, filter } from "../../src/lib/count/filter";

const SECRETS = [
  "Nina Simone",
  "INV-7731",
  "code=abc",
  "nina@example.com",
  "Road trip mix",
  "phc_person",
];

const properties = {
  token: "phc_app",
  distinct_id: "phc_person",
  $current_url: "https://versos.studio/p/INV-7731?code=abc",
  $pathname: "/p/INV-7731",
  $referrer: "https://mail.example/?to=nina@example.com",
  title: "Road trip mix by Nina Simone",
  name: "Nina Simone",
  source: "Road trip mix",
  $browser: "Chrome",
  $browser_version: 141.3,
  $os: "Mac OS X",
  $device_type: "Desktop",
  $browser_language: "en-US",
  $exception_list: [
    {
      type: "TypeError",
      value: "No playlist named Road trip mix",
      stacktrace: {
        frames: [
          {
            filename: "https://versos.studio/p/INV-7731?code=abc",
            function: "Nina Simone",
            lineno: 1,
            colno: 2,
          },
          {
            filename: "https://versos.studio/assets/p._id-B2x.js?code=abc",
            function: "load",
            lineno: 1,
            colno: 90,
            in_app: true,
          },
        ],
      },
    },
    { type: "Error", value: "Nina Simone" },
  ],
};

const sent = (event: string) => ({
  uuid: "01b2",
  event,
  properties,
  $set: { email: "nina@example.com" },
  $set_once: {
    $initial_current_url: "https://versos.studio/p/INV-7731?code=abc",
  },
});

test("nothing private gets out of an app", () => {
  for (const event of ["$pageview", "$exception", "import_started"]) {
    const out = JSON.stringify(
      beforeSend("versos", () => "/p/:id")(sent(event))
    );

    expect(out).toContain('"/p/:id"');

    for (const secret of SECRETS) {
      expect(out).not.toContain(secret);
    }
  }
});

test("the SDK gets its token back, or it would send nothing", () => {
  expect(
    beforeSend("versos", () => "/p/:id")(sent("$pageview"))?.properties.token
  ).toBe("phc_app");
});

test("a route that is not known becomes /other", () => {
  expect(
    beforeSend("versos", () => "/p/INV-7731")(sent("$pageview"))?.properties
      .$pathname
  ).toBe("/other");
});

test("an event that is not listed is not sent", () => {
  for (const event of [
    "$autocapture",
    "$identify",
    "playlist_named",
    "toString",
    "invite_opened",
  ]) {
    expect(beforeSend("versos", () => "/")(sent(event))).toBeNull();
  }
});

test("an error keeps its type and its place in our code", () => {
  expect(
    filter("versos", "$exception", properties).properties?.$exception_list
  ).toEqual([
    {
      type: "TypeError",
      value: "",
      stacktrace: {
        type: "raw",
        frames: [
          {
            platform: "web:javascript",
            filename: "elsewhere",
            function: "?",
            lineno: 1,
            colno: 2,
            in_app: false,
          },
          {
            platform: "web:javascript",
            filename: "/assets/p._id-B2x.js",
            function: "load",
            lineno: 1,
            colno: 90,
            in_app: true,
          },
        ],
      },
    },
  ]);
});

test("private text does not fit in a field that is allowed", () => {
  const error = (type: unknown, frame = {}) => ({
    $exception_list: [{ type, value: "Nina", stacktrace: { frames: [frame] } }],
  });

  // This is what the SDK makes of `throw { name: "Nina" }`.
  for (const type of ["Nina", "INV7731abc", "Nina Simone", "ninaError", 7]) {
    expect(
      JSON.stringify(filter("versos", "$exception", error(type)))
    ).not.toMatch(/nina|INV/i);
  }

  for (const type of ["Error", "TypeError", "DOMException", "ConvexError"]) {
    expect(
      JSON.stringify(filter("versos", "$exception", error(type)))
    ).toContain(`"type":"${type}"`);
  }

  expect(
    JSON.stringify(
      filter(
        "versos",
        "$exception",
        error("Error", { function: "Nina Simone", filename: "/p/Nina" })
      )
    )
  ).not.toContain("Nina");

  for (const field of [
    "$browser",
    "$os",
    "$device_type",
    "$browser_language",
    "$browser_version",
  ]) {
    expect(
      JSON.stringify(
        filter("versos", "$pageview", { $pathname: "/", [field]: "Nina" })
      )
    ).not.toContain("Nina");
  }
});

test("languages", () => {
  const language = (value: string) =>
    filter("versos", "$pageview", { $browser_language: value }).properties
      ?.$browser_language;

  for (const value of ["en", "en-US", "es-419", "zh-Hans-CN", "zh-Hant-TW"]) {
    expect(language(value)).toBe(value);
  }

  for (const value of ["nina simone", "en-nina", "en-US-Nina"]) {
    expect(language(value)).toBeUndefined();
  }
});

test("what is dropped is counted by its kind only", () => {
  expect(
    filter("versos", "import_started", {
      $pathname: "/home",
      source: "Road trip mix",
      name: "Nina",
      $os: 7,
    })
  ).toEqual({
    properties: { $pathname: "/home" },
    dropped: ["value", "field", "value"],
  });
  expect(filter("versos", "nope", {})).toEqual({
    properties: null,
    dropped: ["event"],
  });
  expect(
    filter(
      "versos",
      "$pageview",
      JSON.parse('{"$pathname":"/","__proto__":{"a":1},"toString":1}')
    ).dropped
  ).toEqual(["field", "field"]);
});
