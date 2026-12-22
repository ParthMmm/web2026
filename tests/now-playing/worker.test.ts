// FACTORY_SEND_BACK_PROBE
import {
  afterEach,
  expect,
  jest,
  mock,
  setSystemTime,
  spyOn,
  test,
} from "bun:test";

import type { Upstream } from "./harness";
import {
  appleMusicEnv,
  appleMusicTop,
  failing,
  lastfmEnv,
  lastfmPlaying,
  nowPlaying,
  orbisEnv,
  orbisPresence,
} from "./harness";

const NOON = Date.UTC(2026, 10, 12, 12);

afterEach(() => {
  jest.useRealTimers();
  setSystemTime();
  mock.restore();
});

test("a malformed Apple Music key does not hide what Last.fm reports", async () => {
  const object = nowPlaying(
    {
      ...lastfmEnv,
      APPLE_MUSIC_KEY_ID: "KEYID",
      APPLE_MUSIC_PRIVATE_KEY: "-----BEGIN PRIVATE KEY-----\\nnot base64",
      APPLE_MUSIC_TEAM_ID: "TEAMID",
      APPLE_MUSIC_USER_TOKEN: "user-token",
    },
    { lastfm: lastfmPlaying("Odyssey", "camoufly") }
  );

  const message = await object.pollAt(NOON);

  expect(message.playing?.title).toBe("Odyssey");
});

test("an upstream that refuses the request is named in the logs, with the reason", async () => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});
  const object = nowPlaying(lastfmEnv, { lastfm: failing(401) });

  const message = await object.pollAt(NOON);

  expect(message.playing).toBeNull();
  expect(warn).toHaveBeenCalledWith(
    expect.objectContaining({ reason: "HTTP 401", source: "lastfm" })
  );
});

test("Orbis is reported ahead of Last.fm when both have a track", async () => {
  const object = nowPlaying(
    { ...lastfmEnv, ...orbisEnv },
    {
      lastfm: lastfmPlaying("Odyssey", "camoufly"),
      orbis: orbisPresence({
        set: { creator: "Skin On Skin", title: "Intercell x Glitch 2026" },
        username: "parth",
      }),
    }
  );

  const message = await object.pollAt(NOON);

  expect(message.playing).toEqual({
    artist: "Skin On Skin",
    source: "orbis",
    title: "Intercell x Glitch 2026",
    url: null,
  });
});

test("an active Orbis track is reported when Last.fm and Apple Music never answer", async () => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});
  const env = { ...lastfmEnv, ...orbisEnv, ...(await appleMusicEnv()) };
  const lastfmAsked = Promise.withResolvers<null>();
  const appleMusicAsked = Promise.withResolvers<null>();

  const object = nowPlaying(env, {
    appleMusic: () => {
      appleMusicAsked.resolve(null);

      return "silent";
    },
    lastfm: () => {
      lastfmAsked.resolve(null);

      return "silent";
    },
    orbis: orbisPresence({
      set: { creator: "Skin On Skin", title: "Intercell x Glitch 2026" },
      username: "parth",
    }),
  });

  jest.useFakeTimers();
  const polled = object.pollAt(NOON);
  await Promise.all([lastfmAsked.promise, appleMusicAsked.promise]);
  jest.advanceTimersByTime(5000);

  const message = await polled;

  expect(message.playing?.title).toBe("Intercell x Glitch 2026");

  for (const source of ["lastfm", "apple-music"]) {
    expect(warn).toHaveBeenCalledWith(
      expect.objectContaining({ reason: "no answer within 5000 ms", source })
    );
  }
});

/**
 * Starts a refresh whose upstream answers late, then an alarm whose upstream
 * answers at once, and lets the refresh finish last if the object allows it.
 */
const overlap = async (
  object: ReturnType<typeof nowPlaying>,
  upstream: {
    asked: () => number;
    firstAsked: Promise<null>;
    release: () => void;
  }
) => {
  const older = object.refresh();
  await upstream.firstAsked;
  const askedBefore = upstream.asked();
  const newer = object.alarm();

  // A poll that does not wait asks its upstreams within one event loop turn, so
  // a second request by then means the alarm's poll overlaps the refresh. Let it
  // finish first.
  await Bun.sleep(0);

  if (upstream.asked() > askedBefore) {
    await newer;
  }

  upstream.release();
  await Promise.all([older, newer]);
};

/** An upstream that holds its first answer until `release`, then gives `newer`. */
const lateThenNow = (older: () => Response, newer: () => Response) => {
  const firstAsked = Promise.withResolvers<null>();
  const held = Promise.withResolvers<Response>();
  let asked = 0;

  return {
    answer: () => {
      asked += 1;
      firstAsked.resolve(null);

      return asked === 1 ? { late: held.promise } : newer();
    },
    asked: () => asked,
    firstAsked: firstAsked.promise,
    release: () => {
      held.resolve(older());
    },
  };
};

test("a slow refresh does not put back an older track over a newer alarm's", async () => {
  setSystemTime(new Date(NOON));

  const upstream = lateThenNow(
    lastfmPlaying("Older", "camoufly"),
    lastfmPlaying("Newer", "camoufly")
  );

  const object = nowPlaying(lastfmEnv, { lastfm: upstream.answer });

  await overlap(object, upstream);

  expect(object.broadcasts).toEqual(["Older", "Newer"]);
  expect(await object.storage.get("message")).toMatchObject({
    playing: { title: "Newer" },
  });
  expect(object.alarms).toEqual([NOON + 15_000]);
});

test("a slow refresh does not put back an older Apple Music song over a newer alarm's", async () => {
  const upstream = lateThenNow(
    appleMusicTop("older", 60_000),
    appleMusicTop("newer", 60_000)
  );

  let answer: () => Upstream = appleMusicTop("first", 60_000);

  const object = nowPlaying(await appleMusicEnv(), {
    appleMusic: () => answer(),
  });

  await object.pollAt(NOON);
  ({ answer } = upstream);

  await overlap(object, upstream);

  expect(await object.storage.get("appleMusicLatest")).toEqual({
    id: "newer",
    since: NOON,
  });

  // Still dated from when it was first seen, so it is over by now.
  const message = await object.pollAt(NOON + 180_000);
  expect(message.playing).toBeNull();
});

test("a poll that fails does not stop the poll waiting behind it", async () => {
  const object = nowPlaying(lastfmEnv, {
    lastfm: lastfmPlaying("Odyssey", "camoufly"),
  });

  spyOn(object.storage, "put").mockRejectedValueOnce(new Error("storage"));

  const [failed, next] = await Promise.allSettled([
    object.refresh(),
    object.alarm(),
  ]);

  expect(failed.status).toBe("rejected");
  expect(next.status).toBe("fulfilled");
  expect(object.broadcasts).toEqual(["Odyssey"]);
  expect(object.alarms).toHaveLength(1);
});
