/** What the masthead shows. Last.fm and MusicKit both report Apple Music listens. */
export interface Track {
  artist: string | null;
  source: "apple-music" | "orbis";
  title: string;
  url: string | null;
}

/** The one message the socket sends: on connect, then whenever it changes. */
export interface NowPlayingMessage {
  playing: Track | null;
}

const isTrack = <T>(value: T): value is T & Track =>
  typeof value === "object" &&
  value !== null &&
  "source" in value &&
  (value.source === "apple-music" || value.source === "orbis") &&
  "title" in value &&
  typeof value.title === "string" &&
  value.title !== "" &&
  "artist" in value &&
  (value.artist === null || typeof value.artist === "string") &&
  "url" in value &&
  (value.url === null || typeof value.url === "string");

const isNowPlayingMessage = <T>(value: T): value is T & NowPlayingMessage =>
  typeof value === "object" &&
  value !== null &&
  "playing" in value &&
  (value.playing === null || isTrack(value.playing));

/** The Worker only sends this shape; a bad frame leaves the masthead on the idle line. */
export const parseNowPlayingMessage = (
  raw: string
): NowPlayingMessage | null => {
  try {
    const parsed: unknown = JSON.parse(raw);

    return isNowPlayingMessage(parsed) ? { playing: parsed.playing } : null;
  } catch {
    return null;
  }
};
