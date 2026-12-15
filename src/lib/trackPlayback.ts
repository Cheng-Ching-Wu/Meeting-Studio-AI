// Playback of a meeting kept as tracks (docs/MULTI_FILE_IMPORT_PLAN.md §5.2).
// One media element holds one track at a time; callers only ever see the
// meeting's timeline. Seeking into another track swaps the file, the end of
// a track starts the next, and a track that will not play falls back to the
// same stretch of the 16 kHz recognition copy (already on the timeline).
// No Vue here, and the media element is passed in, so tests can fake it.

import { totalMs, trackAt, type PlacedTrack } from "@/lib/tracks";

/** What this needs of an HTMLAudioElement. */
export interface MediaLike {
  src: string;
  currentTime: number;
  playbackRate: number;
  defaultPlaybackRate: number;
  volume: number;
  muted: boolean;
  readonly paused: boolean;
  readonly ended: boolean;
  play(): Promise<void>;
  pause(): void;
  addEventListener(type: string, listener: () => void): void;
  removeEventListener(type: string, listener: () => void): void;
}

export interface PlaybackEvents {
  /** Meeting time, as playback moves or after a seek. */
  time(ms: number): void;
  playing(playing: boolean): void;
  /** The track now loaded (its index in play order). */
  track(index: number): void;
  error(message: string | null): void;
}

const UNPLAYABLE = "無法播放這個音訊檔。可能是格式不受支援或檔案已被移動；逐字稿仍可編輯。";

export class TrackPlayback {
  private tracks: PlacedTrack[] = [];
  private fallbackPath: string | null = null;
  /** Loaded track, -1 before the first load. */
  private index = -1;
  /** Tracks playing from the recognition copy instead of their file. */
  private readonly fallback = new Set<number>();
  /** A load waiting for metadata: where to go, and whether to play. */
  private pending: { ms: number; play: boolean } | null = null;
  /** Meeting time where playRange stops. */
  private stopAt: number | null = null;
  private rate = 1;
  private ms = 0;
  private readonly listeners: [string, () => void][];

  constructor(
    private readonly media: MediaLike,
    /** File path → URL the media element can open (the asset protocol in the app). */
    private readonly url: (path: string) => string,
    private readonly on: PlaybackEvents,
  ) {
    this.listeners = [
      ["loadedmetadata", () => this.onMetadata()],
      ["timeupdate", () => this.tick()],
      ["ended", () => this.onEnded()],
      ["error", () => this.onError()],
      ["play", () => this.on.playing(true)],
      ["pause", () => this.onPause()],
    ];
    for (const [type, fn] of this.listeners) media.addEventListener(type, fn);
  }

  destroy() {
    for (const [type, fn] of this.listeners) this.media.removeEventListener(type, fn);
    this.media.pause();
  }

  /** New or re-placed tracks (e.g. real offsets after recognition). Keeps the position. */
  setTracks(tracks: PlacedTrack[], fallbackPath: string | null) {
    const same =
      tracks.length === this.tracks.length && tracks.every((t, i) => t.path === this.tracks[i]!.path) && fallbackPath === this.fallbackPath;
    const placed = same && tracks.every((t, i) => t.startMs === this.tracks[i]!.startMs && t.endMs === this.tracks[i]!.endMs);
    if (placed && this.index >= 0) return;
    this.tracks = tracks;
    this.fallbackPath = fallbackPath;
    if (!same) {
      this.fallback.clear();
      this.index = -1;
    }
    if (!tracks.length) return;
    const playing = this.isPlaying();
    if (this.index < 0 || same) this.seek(Math.min(this.ms, totalMs(tracks)), playing);
  }

  get currentMs(): number {
    return this.ms;
  }

  get loadedTrack(): number {
    return this.index;
  }

  /** Playing, or about to once the next track has loaded. */
  isPlaying(): boolean {
    return this.pending ? this.pending.play : this.index >= 0 && !this.media.paused;
  }

  /** Jump to a meeting time; keeps playing if it was, or starts with `play`. */
  seek(ms: number, play = false) {
    if (!this.tracks.length) return;
    const target = Math.min(Math.max(0, ms), totalMs(this.tracks));
    const keepPlaying = play || this.isPlaying();
    this.ms = target;
    this.on.time(target);
    const index = trackAt(this.tracks, target);
    if (index !== this.index) {
      this.load(index, target, keepPlaying);
    } else if (this.pending) {
      this.pending = { ms: target, play: keepPlaying };
    } else {
      this.media.currentTime = this.mediaSeconds(index, target);
      if (play && this.media.paused) void this.start();
    }
  }

  play() {
    if (!this.tracks.length) return;
    // At the very end: start over, as a single file does.
    if (this.ms >= totalMs(this.tracks) - 50) return this.seek(0, true);
    if (this.pending) this.pending.play = true;
    else if (this.index < 0) this.load(trackAt(this.tracks, this.ms), this.ms, true);
    else void this.start();
  }

  pause() {
    this.stopAt = null;
    if (this.pending) this.pending.play = false;
    this.media.pause();
    if (this.pending) this.on.playing(false);
  }

  toggle() {
    if (this.isPlaying()) this.pause();
    else this.play();
  }

  skip(seconds: number) {
    this.seek(this.ms + seconds * 1000);
  }

  /** Play one stretch, across tracks if need be, and stop at its end. */
  playRange(startMs: number, endMs: number) {
    this.seek(startMs, true);
    this.stopAt = endMs;
  }

  setRate(rate: number) {
    this.rate = rate;
    this.media.defaultPlaybackRate = rate;
    this.media.playbackRate = rate;
  }

  setVolume(volume: number, muted: boolean) {
    this.media.volume = volume;
    this.media.muted = muted;
  }

  /** Read the media's position; called on timeupdate and every frame while playing. */
  tick() {
    if (this.index < 0 || this.pending) return;
    const t = this.tracks[this.index]!;
    const ms = this.fallback.has(this.index) ? this.media.currentTime * 1000 : t.startMs + this.media.currentTime * 1000;
    if (this.stopAt != null && ms >= this.stopAt) {
      const stop = this.stopAt;
      this.stopAt = null;
      this.media.pause();
      this.ms = Math.min(stop, totalMs(this.tracks));
      this.on.time(this.ms);
      return;
    }
    // The recognition copy runs on past the track: move on at its end.
    if (this.fallback.has(this.index) && ms >= t.endMs && !this.media.paused) return this.next();
    this.ms = Math.min(Math.max(ms, t.startMs), t.endMs);
    this.on.time(this.ms);
  }

  private mediaSeconds(index: number, ms: number): number {
    const t = this.tracks[index]!;
    return (this.fallback.has(index) ? ms : ms - t.startMs) / 1000;
  }

  private load(index: number, ms: number, play: boolean) {
    const t = this.tracks[index]!;
    const fallback = this.fallback.has(index);
    this.index = index;
    this.pending = { ms, play };
    this.on.error(null);
    this.on.track(index);
    this.media.src = this.url(fallback ? this.fallbackPath! : t.path);
  }

  private async start() {
    try {
      await this.media.play();
    } catch {
      /* interrupted by a newer load or pause; that call reports the state */
    }
  }

  private onMetadata() {
    const p = this.pending;
    if (!p || this.index < 0) return;
    this.pending = null;
    this.media.playbackRate = this.rate;
    this.media.currentTime = this.mediaSeconds(this.index, p.ms);
    if (p.play) void this.start();
  }

  private next() {
    if (this.index < this.tracks.length - 1) {
      const next = this.tracks[this.index + 1]!;
      this.ms = next.startMs;
      this.on.time(this.ms);
      this.load(next.index, next.startMs, true);
    } else {
      this.media.pause();
      this.ms = totalMs(this.tracks);
      this.on.time(this.ms);
      this.on.playing(false);
    }
  }

  private onEnded() {
    if (this.index < 0 || this.pending) return;
    this.next();
  }

  private onPause() {
    // Swapping files and reaching a track's end pause the element on the
    // way to the next track: not a pause for the listener.
    if (this.pending?.play) return;
    if (this.media.ended && this.index < this.tracks.length - 1) return;
    this.on.playing(false);
  }

  private onError() {
    if (this.index < 0) return;
    const play = this.pending?.play ?? !this.media.paused;
    if (!this.fallback.has(this.index) && this.fallbackPath) {
      this.fallback.add(this.index);
      this.load(this.index, this.pending?.ms ?? this.ms, play);
      return;
    }
    this.pending = null;
    this.on.playing(false);
    this.on.error(UNPLAYABLE);
  }
}
