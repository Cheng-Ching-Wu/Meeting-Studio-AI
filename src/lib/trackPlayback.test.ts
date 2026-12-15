import { describe, expect, it } from "vitest";
import { PRELOAD_MS, TrackPlayback, type MediaLike } from "./trackPlayback";
import { placeTracks } from "./tracks";

/** Enough of an audio element: loads wait for ready(), the end for end(). */
class FakeMedia implements MediaLike {
  currentTime = 0;
  playbackRate = 1;
  defaultPlaybackRate = 1;
  volume = 1;
  muted = false;
  paused = true;
  ended = false;
  loads: string[] = [];
  private listeners = new Map<string, (() => void)[]>();
  private _src = "";

  get src() {
    return this._src;
  }
  set src(v: string) {
    // As the load algorithm does: a playing element pauses first.
    if (!this.paused) {
      this.paused = true;
      this.emit("pause");
    }
    this._src = v;
    this.loads.push(v);
    this.currentTime = 0;
    this.ended = false;
    // Browsers reset the rate to the default on load.
    this.playbackRate = this.defaultPlaybackRate;
  }
  play() {
    if (this.paused) {
      this.paused = false;
      this.emit("play");
    }
    return Promise.resolve();
  }
  pause() {
    if (!this.paused) {
      this.paused = true;
      this.emit("pause");
    }
  }
  addEventListener(type: string, fn: () => void) {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), fn]);
  }
  removeEventListener(type: string, fn: () => void) {
    this.listeners.set(type, (this.listeners.get(type) ?? []).filter((f) => f !== fn));
  }
  emit(type: string) {
    for (const fn of this.listeners.get(type) ?? []) fn();
  }
  ready() {
    this.emit("loadedmetadata");
  }
  /** Play on to `seconds` in the loaded file. */
  advance(seconds: number) {
    this.currentTime = seconds;
    this.emit("timeupdate");
  }
  end() {
    this.paused = true;
    this.ended = true;
    this.emit("pause");
    this.emit("ended");
  }
}

const tracks = placeTracks([
  { partIndex: 1, path: "part-01.wav", fileName: "A.WAV", offsetMs: 0, durationMs: 10_000 },
  { partIndex: 2, path: "part-02.mp3", fileName: "B.MP3", offsetMs: 10_000, durationMs: 20_000 },
  { partIndex: 3, path: "part-03.m4a", fileName: "C.M4A", offsetMs: 30_000, durationMs: 5_000 },
]);

function setup(fallback: string | null = "asr_input.wav") {
  const media = new FakeMedia();
  const log = { times: [] as number[], playing: [] as boolean[], tracks: [] as number[], errors: [] as (string | null)[] };
  const player = new TrackPlayback(media, (p) => `asset://${p}`, {
    time: (ms) => log.times.push(ms),
    playing: (p) => log.playing.push(p),
    track: (i) => log.tracks.push(i),
    error: (e) => log.errors.push(e),
  });
  player.setTracks(tracks, fallback);
  media.ready();
  const last = () => log.times[log.times.length - 1];
  return { media, player, log, last };
}

describe("TrackPlayback", () => {
  it("loads the first track without playing", () => {
    const { media, player } = setup();
    expect(media.loads).toEqual(["asset://part-01.wav"]);
    expect(media.paused).toBe(true);
    expect(player.currentMs).toBe(0);
  });

  it("seeks inside the loaded track without reloading", () => {
    const { media, player, last } = setup();
    player.seek(4_000);
    expect(media.loads).toHaveLength(1);
    expect(media.currentTime).toBe(4);
    expect(last()).toBe(4_000);
  });

  it("swaps the file to seek into another track, in that track's own time", () => {
    const { media, player, log } = setup();
    player.seek(17_500);
    expect(media.loads[1]).toBe("asset://part-02.mp3");
    expect(log.tracks).toEqual([0, 1]);
    media.ready();
    expect(media.currentTime).toBe(7.5);
    expect(media.paused).toBe(true);
  });

  it("keeps playing across a seek into another track", () => {
    const { media, player, log } = setup();
    player.play();
    player.seek(31_000);
    // The swap pauses the element, but the listener is not told.
    expect(log.playing).toEqual([true]);
    expect(player.isPlaying()).toBe(true);
    media.ready();
    expect(media.paused).toBe(false);
    expect(media.currentTime).toBe(1);
  });

  it("reports meeting time while a later track plays", () => {
    const { media, player, last } = setup();
    player.seek(10_000, true);
    media.ready();
    media.advance(3.25);
    expect(last()).toBe(13_250);
  });

  it("moves on to the next track at the end of one, and stops after the last", () => {
    const { media, player, log, last } = setup();
    player.play();
    media.advance(9.9);
    media.end();
    expect(media.loads[1]).toBe("asset://part-02.mp3");
    expect(last()).toBe(10_000);
    media.ready();
    expect(media.currentTime).toBe(0);
    expect(media.paused).toBe(false);
    expect(log.playing).toEqual([true, true]);

    player.seek(34_000);
    media.ready();
    media.end();
    expect(last()).toBe(35_000);
    expect(log.playing[log.playing.length - 1]).toBe(false);
    expect(player.isPlaying()).toBe(false);
  });

  it("plays a stretch across a boundary and stops at its end", () => {
    const { media, player, last } = setup();
    player.playRange(8_000, 12_000);
    expect(media.currentTime).toBe(8);
    expect(media.paused).toBe(false);
    media.end();
    media.ready();
    media.advance(1.5);
    expect(media.paused).toBe(false);
    media.advance(2.1);
    expect(media.paused).toBe(true);
    expect(last()).toBe(12_000);
  });

  it("forgets the stop when paused by hand", () => {
    const { media, player } = setup();
    player.playRange(1_000, 2_000);
    player.pause();
    player.play();
    media.advance(3);
    expect(media.paused).toBe(false);
  });

  it("keeps the playback rate across a swap", () => {
    const { media, player } = setup();
    player.setRate(1.5);
    player.seek(20_000, true);
    media.ready();
    expect(media.playbackRate).toBe(1.5);
    media.end();
    media.ready();
    expect(media.playbackRate).toBe(1.5);
  });

  it("skips across tracks in meeting time", () => {
    const { media, player, last } = setup();
    player.seek(8_000);
    player.skip(5);
    expect(last()).toBe(13_000);
    expect(media.loads[1]).toBe("asset://part-02.mp3");
    player.skip(-60);
    expect(last()).toBe(0);
    player.skip(600);
    expect(last()).toBe(35_000);
  });

  it("starts over when played at the very end", () => {
    const { media, player, last } = setup();
    player.seek(35_000);
    media.ready();
    player.play();
    expect(last()).toBe(0);
    expect(media.loads[media.loads.length - 1]).toBe("asset://part-01.wav");
  });

  it("plays a track that will not open from the recognition copy, in meeting time", () => {
    const { media, player, last, log } = setup();
    player.seek(12_000, true);
    media.emit("error");
    expect(media.loads[media.loads.length - 1]).toBe("asset://asr_input.wav");
    media.ready();
    expect(media.currentTime).toBe(12);
    expect(media.paused).toBe(false);
    media.advance(20);
    expect(last()).toBe(20_000);
    // The copy runs on past the track: the next track's own file takes over.
    media.advance(30.1);
    expect(media.loads[media.loads.length - 1]).toBe("asset://part-03.m4a");
    expect(log.errors.every((e) => e === null)).toBe(true);
  });

  it("reports a track that will not play at all", () => {
    const { media, player, log } = setup(null);
    player.seek(12_000, true);
    media.emit("error");
    expect(log.errors[log.errors.length - 1]).toMatch(/無法播放/);
    expect(log.playing[log.playing.length - 1]).toBe(false);
  });

  it("keeps the position when the tracks are re-placed after recognition", () => {
    const { media, player } = setup();
    player.seek(4_000);
    const real = tracks.map((t, i) => ({ ...t, startMs: t.startMs + i * 100, endMs: t.endMs + (i + 1) * 100 }));
    player.setTracks(real, "asr_input.wav");
    expect(player.currentMs).toBe(4_000);
    expect(media.loads).toHaveLength(1);
    expect(media.currentTime).toBe(4);
  });

  it("does nothing when given the same tracks again", () => {
    const { media, player } = setup();
    player.seek(4_000, true);
    player.setTracks([...tracks], "asr_input.wav");
    expect(media.loads).toHaveLength(1);
    expect(media.paused).toBe(false);
  });
});

describe("TrackPlayback with a spare element", () => {
  function setupSpare() {
    const a = new FakeMedia();
    const b = new FakeMedia();
    const log = { playing: [] as boolean[], times: [] as number[] };
    const player = new TrackPlayback(
      a,
      (p) => `asset://${p}`,
      { time: (ms) => log.times.push(ms), playing: (p) => log.playing.push(p), track: () => {}, error: () => {} },
      b,
    );
    player.setTracks(tracks, "asr_input.wav");
    a.ready();
    return { a, b, player, log, last: () => log.times[log.times.length - 1] };
  }

  it("preloads the next track near the end of one, once", () => {
    const { a, b, player } = setupSpare();
    player.play();
    a.advance(4);
    expect(b.loads).toEqual([]);
    a.advance(10 - PRELOAD_MS / 1000 + 0.1);
    a.advance(9.5);
    expect(b.loads).toEqual(["asset://part-02.mp3"]);
  });

  it("does not preload while paused", () => {
    const { a, b, player } = setupSpare();
    player.seek(9_000);
    a.advance(9);
    expect(b.loads).toEqual([]);
  });

  it("swaps to the preloaded element at the boundary without reloading", () => {
    const { a, b, player, log, last } = setupSpare();
    player.setRate(1.25);
    player.play();
    a.advance(9);
    b.ready();
    a.end();
    expect(b.loads).toHaveLength(1);
    expect(a.loads).toHaveLength(1);
    expect(b.paused).toBe(false);
    expect(b.currentTime).toBe(0);
    expect(b.playbackRate).toBe(1.25);
    expect(last()).toBe(10_000);
    // The new element drives playback now; the old one is ignored.
    b.advance(2);
    expect(last()).toBe(12_000);
    a.advance(9.9);
    expect(last()).toBe(12_000);
    expect(log.playing.includes(false)).toBe(false);
  });

  it("waits for a preload that has not finished", () => {
    const { a, b, player } = setupSpare();
    player.play();
    a.advance(9);
    a.end();
    expect(b.paused).toBe(true);
    b.ready();
    expect(b.paused).toBe(false);
    expect(player.isPlaying()).toBe(true);
  });

  it("swaps when seeking into the preloaded track too", () => {
    const { a, b, player } = setupSpare();
    player.play();
    a.advance(9);
    b.ready();
    player.seek(15_000);
    expect(b.loads).toHaveLength(1);
    expect(b.currentTime).toBe(5);
  });

  it("does not retry a failed preload and loads the track at the boundary", () => {
    const { a, b, player } = setupSpare();
    player.play();
    a.advance(9);
    b.emit("error");
    a.advance(9.2);
    a.advance(9.4);
    expect(b.loads).toHaveLength(1);
    a.end();
    expect(a.loads[a.loads.length - 1]).toBe("asset://part-02.mp3");
  });
});
