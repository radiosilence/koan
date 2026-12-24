// koan's browser player: a play queue over the Web Audio clock. Tracks the
// browser can decode are decoded ahead and each is scheduled to start on the
// exact sample the last one ends, so albums that run into each other play
// without a gap. A track too long to hold decoded (a DJ mix), or one the
// browser cannot decode, streams through an <audio> element instead, where a
// gap at its end is moot. Used by the share page and the web UI.
//
// Decoded audio is scheduled on the AudioContext clock but heard through a
// media element (a MediaStream destination played by <audio>): iOS mutes Web
// Audio with the ring/silent switch and stops it in the background, and does
// neither to a media element. Only WebKit gives a MediaStream element a media
// session, though, and without one media keys and the system's controls never
// reach the page. Elsewhere the graph plays to the context's own destination
// and the same element loops near-silence beside it, to hold the session.
//
// A track is { src, dur (seconds), title, artist, album, cover }; any other
// fields ride along untouched.
//
// Both pages also get the tooltips at the end of this file.
export type Track = {
  src: string;
  dur: number;
  title?: string | undefined;
  artist?: string | undefined;
  album?: string | undefined;
  cover?: string | null | undefined;
};

type Options<T extends Track> = {
  onChange?: (player: Player<T>) => void;
};

const LONG = 900; // seconds

const decodable = (t: Track | undefined) => t && t.dur > 0 && t.dur <= LONG;

// A track whose bytes did not all come, as against one the browser cannot
// decode, which is null and streams.
const LOST = Symbol("lost");
type Decoded = AudioBuffer | null | typeof LOST;

// A server that has gone may leave a question hanging rather than refuse it.
const ask = (address: string) =>
  fetch(address, { method: "HEAD", cache: "no-store", signal: AbortSignal.timeout(8000) }).catch(() => null);

// Whether the server answers for itself. A proxy in front of it answers in its
// place while it restarts, with an error or a page of its own, so it is asked
// for this script, which is the server's alone.
const answers = async () => {
  const r = await ask(import.meta.url);
  return !!r?.ok && !!r.headers.get("Content-Type")?.includes("javascript");
};

// Why a track did not come: the server is away, or it has no such track, or it
// has it and the line or the browser failed.
async function why(src: string) {
  if (!await answers()) return "away";
  const r = await ask(src);
  return r && !r.ok && r.status < 500 ? "missing" : "there";
}

// Settles after `ms`, or as the browser finds a network or the page is looked
// at again.
const pause = (ms: number) => new Promise<void>((done) => {
  const over = new AbortController();
  const end = () => { clearTimeout(timer); over.abort(); done(); };
  const timer = setTimeout(end, ms);
  window.addEventListener("online", end, over);
  document.addEventListener("visibilitychange", () => { if (!document.hidden) end(); }, over);
});

// A track that the server has and that fails is asked for this often again
// before it is passed over.
const TRIES = 2;
// How long a stream may stand waiting for more before the server is asked for.
const DRY = 3000;
// How far before its length, in seconds, a stream that ends was cut.
const SHORT = 5;

// Every iOS browser is WebKit and reports Apple as its vendor.
const webkit = navigator.vendor === "Apple Computer, Inc.";

// Six seconds, since Chrome treats anything under five as a sound effect
// rather than media, and a small constant offset rather than zero: Firefox
// gives an element a media session only once it hears something, and an
// offset is inaudible, survives resampling and loops without a seam.
let hushUrl: string | null = null;
function hush() {
  if (hushUrl) return hushUrl;
  const rate = 8000, n = rate * 6, v = new DataView(new ArrayBuffer(44 + n * 2));
  const ascii = (at: number, s: string) => { for (let i = 0; i < s.length; i++) v.setUint8(at + i, s.charCodeAt(i)); };
  ascii(0, "RIFF"); v.setUint32(4, 36 + n * 2, true); ascii(8, "WAVEfmt ");
  v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true);
  v.setUint32(24, rate, true); v.setUint32(28, rate * 2, true); v.setUint16(32, 2, true); v.setUint16(34, 16, true);
  ascii(36, "data"); v.setUint32(40, n * 2, true);
  for (let i = 0; i < n; i++) v.setInt16(44 + i * 2, 8, true);
  return hushUrl = URL.createObjectURL(new Blob([v.buffer], { type: "audio/wav" }));
}

export class Player<T extends Track> {
  #changed: (player: Player<T>) => void;

  #queue: T[] = [];
  #cur = -1;                // playing (or paused) track
  #resumeAt = 0;            // restored position or latest seek while loading
  #playing = false;
  #gen = 0;                 // bumped on every jump, so stale callbacks do nothing
  // Decoded audio on the context's clock, a stream, or null when stopped.
  #mode: "buffer" | "stream" | null = null;
  #ctx: AudioContext | null = null; // made on the first press; always there in buffer mode
  #source: AudioBufferSourceNode | null = null; // buffer mode
  #startedAt = 0;
  #queued: { source: AudioBufferSourceNode; at: number } | null = null; // the next track, scheduled gaplessly
  #buffers = new Map<string, { audio: Promise<Decoded>; fraction: number }>(); // by src
  #el = new Audio();        // stream mode
  #dest: MediaStreamAudioDestinationNode | null = null; // MediaStream the graph plays into
  #out = new Audio();       // what is heard in buffer mode, or what holds its media session
  #elUnlocked = false;
  #trouble: "away" | "unplayable" | null = null;
  #faults = { src: "", count: 0 }; // of a track that the server has, without getting on
  #passed: T | null = null; // the first of a run of tracks passed over

  constructor({ onChange }: Options<T> = {}) {
    this.#changed = onChange ?? (() => {});
    this.#el.preload = "auto";
    this.#out.setAttribute("playsinline", "");
    // Paused or played from outside (lock screen, headphones, another app's
    // audio): follow it, so the clock and what is heard agree.
    this.#out.addEventListener("pause", () => {
      if (this.#playing && this.#mode === "buffer") { this.#playing = false; this.#ctx?.suspend(); this.#notify(); }
      // Nor does it start by itself once the server is back.
      if (this.#playing && this.#trouble === "away") this.#rest();
    });
    this.#out.addEventListener("play", () => {
      if (!this.#playing && this.#mode === "buffer") { this.#playing = true; this.#ctx?.resume(); this.#notify(); this.#queueNext(this.#gen); }
    });

    if ("mediaSession" in navigator) {
      const ms = navigator.mediaSession;
      const on = (action: MediaSessionAction, fn: MediaSessionActionHandler) => { try { ms.setActionHandler(action, fn); } catch {} };
      on("play", () => { if (!this.#playing) this.toggle(); });
      on("pause", () => { if (this.#playing) this.toggle(); });
      on("previoustrack", () => this.prev());
      on("nexttrack", () => this.next());
      on("seekto", (d) => { if (d.seekTime != null) this.seek(d.seekTime); });
    }
  }

  get queue() { return this.#queue; }
  get cur() { return this.#cur; }
  get playing() { return this.#playing; }
  get track() { return this.#queue[this.#cur] || null; }

  // What keeps the current track from playing, in words that fit the transport
  // bar of a narrow phone.
  get trouble() {
    if (this.#trouble === "away") return "Cannot reach the server.";
    return this.#trouble === "unplayable" ? "Cannot play this track." : "";
  }

  get position() {
    if (this.#cur < 0) return 0;
    if (this.#mode === "buffer" && this.#ctx) return Math.max(this.#resumeAt, this.#ctx.currentTime - this.#startedAt);
    // An element that has read nothing yet says 0, wherever it is to start.
    if (this.#mode === "stream" && this.#el.readyState > 0) return this.#el.currentTime;
    return this.#resumeAt;
  }

  // How far into the track has arrived: nothing before it is asked for, all of
  // one decoded to play, and what the streaming element holds past the playhead.
  get buffered() {
    if (this.#mode === null) {
      const track = this.track;
      return track ? track.dur * (this.#buffers.get(track.src)?.fraction ?? 0) : 0;
    }
    if (this.#mode === "buffer") return this.track?.dur ?? 0;
    const at = this.#el.currentTime, held = this.#el.buffered;
    for (let i = 0; i < held.length; i++) {
      if (held.start(i) <= at && at <= held.end(i)) return held.end(i);
    }
    return at;
  }

  // Runs synchronously at the top of every gesture handler, before any await:
  // iOS only lets a context start from inside the gesture itself.
  #wake(t: T | null | undefined) {
    // Without this iOS treats Web Audio as a sound effect, silenced by the mute switch.
    if (navigator.audioSession) { try { navigator.audioSession.type = "playback"; } catch {} }
    if (!this.#ctx && window.AudioContext) this.#ctx = new AudioContext();
    const ctx = this.#ctx;
    if (ctx && webkit && !this.#dest && ctx.createMediaStreamDestination) {
      try { this.#dest = ctx.createMediaStreamDestination(); this.#out.srcObject = this.#dest.stream; } catch { this.#dest = null; }
    }
    if (!this.#dest && !this.#out.src) { this.#out.src = hush(); this.#out.loop = true; }
    if (ctx && ctx.state !== "running") ctx.resume().catch(() => {});
    // Started inside the tap, like the context, so iOS lets it run from here on.
    if (t) this.#hear();
    // The streaming element needs the same blessing: once started in a gesture
    // it may start again later, after a fetch or at a track change.
    if (!this.#elUnlocked && t) {
      this.#elUnlocked = true;
      this.#el.src = t.src;
      // Silenced again unless this tap is what starts it streaming.
      this.#el.play().then(() => { if (this.#mode !== "stream") this.#el.pause(); }).catch(() => {});
    }
  }

  #hear() { this.#out.play().catch(() => {}); }

  // A track's audio, decoded.
  async #decode(src: string, ctx: AudioContext, arrived: (fraction: number) => void): Promise<Decoded> {
    let whole: ArrayBuffer;
    try {
      const r = await fetch(src, { credentials: "same-origin" });
      if (!r.ok || r.headers.get("Content-Type")?.startsWith("text/")) return LOST;
      const total = Number(r.headers.get("Content-Length"));
      if (!r.body || !(total > 0) || r.headers.has("Content-Encoding")) {
        whole = await r.arrayBuffer();
      } else {
        let bytes = 0;
        const counted = r.body.pipeThrough(new TransformStream<Uint8Array, Uint8Array>({
          transform(chunk, controller) {
            bytes += chunk.byteLength;
            arrived(Math.min(1, bytes / total));
            controller.enqueue(chunk);
          },
        }));
        whole = await new Response(counted).arrayBuffer();
        if (whole.byteLength < total) return LOST;
      }
    } catch {
      return LOST;
    }
    return ctx.decodeAudioData(whole).catch(() => null);
  }

  #buffer(i: number): Promise<Decoded> {
    const t = this.#queue[i], ctx = this.#ctx;
    if (!ctx || !t || !decodable(t)) return Promise.resolve(null);
    let entry = this.#buffers.get(t.src);
    if (!entry) {
      const fresh = { audio: Promise.resolve<Decoded>(null), fraction: 0 };
      fresh.audio = this.#decode(t.src, ctx, (fraction) => { fresh.fraction = fraction; }).then((got) => {
        // Asked for anew the next time it is wanted.
        if (got === LOST && this.#buffers.get(t.src) === fresh) this.#buffers.delete(t.src);
        return got;
      });
      this.#buffers.set(t.src, entry = fresh);
    }
    // Hold the playing track and the next only: decoded audio is large, about
    // 345 MB for fifteen minutes.
    const cur = this.#cur;
    const keep = new Set([cur, cur + 1, i].map((k) => this.#queue[k]?.src));
    for (const k of this.#buffers.keys()) if (!keep.has(k)) this.#buffers.delete(k);
    return entry.audio;
  }

  #unqueue() {
    if (!this.#queued) return;
    this.#queued.source.onended = null;
    try { this.#queued.source.stop(); } catch {}
    this.#queued = null;
  }

  #stop() {
    this.#gen++;
    if (this.#source) { this.#source.onended = null; try { this.#source.stop(); } catch {} }
    this.#source = null;
    this.#unqueue();
    this.#el.onended = this.#el.onerror = this.#el.onwaiting = this.#el.onplaying = null;
    this.#el.pause(); this.#el.removeAttribute("src"); this.#el.load();
    this.#mode = null;
    this.#trouble = null;
  }

  // Paused while a track loads or waits for the server; its place is kept.
  #rest() {
    this.#stop();
    this.#playing = false;
    this.#out.pause();
    this.#notify();
  }

  // Whether the server answers again before play `g` is over or paused. Nothing
  // tells a page that a server is back, so it is asked, less often the longer
  // it has been away, and only while there is music to go on with.
  async #back(g: number) {
    const since = Date.now();
    const wanted = () => g === this.#gen && this.#playing;
    while (wanted()) {
      await pause(Math.min(Math.max((Date.now() - since) / 4, 1000), 30_000));
      if (wanted() && await answers()) return wanted();
    }
    return false;
  }

  // The current track did not come, or stopped coming. It keeps its place while
  // the server is away and goes on from there once it is back; one that the
  // server has not got, or that will not play, is passed over.
  async #lost() {
    const t = this.track, at = this.position;
    if (!t) return;
    if (this.#faults.src !== t.src || at > this.#resumeAt + 1) this.#faults = { src: t.src, count: 0 };
    this.#stop();
    this.#resumeAt = at;
    // Paused, it is asked for again as it is played.
    if (!this.#playing) { this.#notify(); return; }
    const g = this.#gen;
    const fault = await why(t.src);
    if (g !== this.#gen) return;
    if (fault === "away") {
      this.#trouble = "away";
      // Silence, which keeps a phone from putting a locked page to sleep.
      this.#hear();
      this.#notify();
      if (!await this.#back(g)) return;
    } else if (fault === "missing" || this.#faults.count++ >= TRIES) {
      this.#go(this.#cur + 1, 0, this.#passed ?? t);
      return;
    }
    this.#go(this.#cur, this.#resumeAt, this.#passed);
  }

  #session() {
    if (!("mediaSession" in navigator)) return;
    const ms = navigator.mediaSession;
    const t = this.#queue[this.#cur];
    ms.metadata = t ? new MediaMetadata({
      title: t.title || "", artist: t.artist || "", album: t.album || "",
      artwork: t.cover ? [{ src: new URL(t.cover, document.baseURI).href }] : [],
    }) : null;
    ms.playbackState = t ? (this.#playing ? "playing" : "paused") : "none";
    if (t && t.dur > 0 && ms.setPositionState) {
      try { ms.setPositionState({ duration: t.dur, position: Math.min(this.position, t.dur), playbackRate: 1 }); } catch {}
    }
  }

  #notify() { this.#session(); this.#changed(this); }

  #setPlaying(p: boolean) { this.#playing = p; this.#notify(); }

  #startBuffer(ctx: AudioContext, buf: AudioBuffer, from: number, at: number) {
    const s = ctx.createBufferSource();
    s.buffer = buf;
    s.connect(this.#dest || ctx.destination);
    s.start(at, from);
    return s;
  }

  #ended(g: number) {
    if (g !== this.#gen) return;
    if (this.#queued) {
      // The next track already started on the last sample of this one.
      this.#cur++;
      this.#resumeAt = 0;
      const { source, at } = this.#queued;
      this.#source = source; this.#startedAt = at; this.#queued = null;
      source.onended = () => this.#ended(g);
      this.#notify();
      this.#queueNext(g);
    } else {
      this.#go(this.#cur + 1, 0);
    }
  }

  async #queueNext(g: number) {
    const i = this.#cur + 1;
    const ctx = this.#ctx;
    if (this.#mode !== "buffer" || !ctx || !this.#source || this.#queued || !decodable(this.#queue[i])) return;
    const buf = await this.#buffer(i);
    if (g !== this.#gen || !buf || !this.#source?.buffer || this.#queued || this.#cur + 1 !== i) return;
    if (buf === LOST) {
      // One that the server has not got is found out as its turn comes.
      const next = this.#queue[i];
      if (next && await why(next.src) === "away" && await this.#back(g) && this.#queue[this.#cur + 1] === next) this.#queueNext(g);
      return;
    }
    const at = this.#startedAt + this.#source.buffer.duration;
    if (at < ctx.currentTime + 0.05) return; // too late to be seamless; onended will follow on
    this.#queued = { source: this.#startBuffer(ctx, buf, 0, at), at };
  }

  // The track after this one changed: drop what was scheduled for the old one.
  #requeue() {
    if (this.#queued && this.#ctx && this.#queued.at <= this.#ctx.currentTime) return; // already sounding
    this.#unqueue();
    this.#queueNext(this.#gen);
  }

  async #go(i: number, from: number, passed: T | null = null) {
    this.#stop();
    this.#passed = passed;
    if (i < 0 || i >= this.#queue.length) {
      // A queue that ends with tracks passed over stays at the first of them.
      this.#cur = passed ? this.#queue.indexOf(passed) : -1;
      this.#trouble = this.#cur < 0 ? null : "unplayable";
      this.#resumeAt = 0;
      this.#setPlaying(false);
      this.#out.pause();
      return;
    }
    const g = this.#gen;
    this.#cur = i;
    this.#resumeAt = from;
    this.#setPlaying(true);
    // A track that will stream starts without an await, so play() is still
    // inside the gesture; a decode that fails falls back to it afterwards.
    const ctx = this.#ctx, t = this.#queue[i];
    const buf = ctx && decodable(t) ? await this.#buffer(i) : null;
    if (g !== this.#gen) return;
    if (buf === LOST) { this.#lost(); return; }
    if (ctx && buf) {
      this.#hear();
      if (ctx.state !== "running") await ctx.resume();
      if (g !== this.#gen) return;
      this.#mode = "buffer";
      const at = ctx.currentTime + 0.03;
      const source = this.#startBuffer(ctx, buf, this.#resumeAt, at);
      this.#source = source;
      this.#startedAt = at - this.#resumeAt;
      source.onended = () => this.#ended(g);
      this.#queueNext(g);
    } else {
      this.#mode = "stream";
      this.#out.pause();
      const el = this.#el;
      el.src = t.src;
      el.currentTime = this.#resumeAt;
      el.onended = async () => {
        // WebKit takes a stream that was cut for one at its end. A track may be
        // shorter than its tags say, though: it ends there again as it is
        // taken up from that point, with the server there.
        const at = el.currentTime;
        const cut = t.dur - at > SHORT && (at > this.#resumeAt + 1 || !await answers());
        if (g !== this.#gen) return;
        if (cut) this.#lost(); else this.#go(this.#cur + 1, 0);
      };
      el.onerror = () => { if (g === this.#gen) this.#lost(); };
      el.onplaying = () => { this.#passed = null; };
      // A browser asks again by itself for a stream that was cut, for as long
      // as a minute, and says nothing of it meanwhile.
      el.onwaiting = async () => {
        while (true) {
          await pause(DRY);
          if (g !== this.#gen || !this.#playing || el.readyState > HTMLMediaElement.HAVE_CURRENT_DATA) return;
          if (!await answers()) break;
        }
        if (g === this.#gen) this.#lost();
      };
      // Any other failure is an error of the element's.
      el.play().catch((e) => {
        if (g === this.#gen && e instanceof DOMException && e.name === "NotAllowedError") this.#setPlaying(false);
      });
    }
    // Its place may be another by now (`surround`, `remove`).
    this.#buffer(this.#cur + 1);
    this.#session();
  }

  async toggle() {
    this.#wake(this.#playing ? null : this.#queue[Math.max(this.#cur, 0)]);
    if (!this.#queue.length) return;
    if (this.#mode === null) {
      if (!this.#playing) return this.#go(Math.max(this.#cur, 0), this.#resumeAt);
      this.#rest();
      return;
    }
    // `playing` flips first, so the output element's own events see it and
    // leave it alone.
    if (this.#playing) {
      this.#playing = false;
      if (this.#mode === "buffer") { this.#out.pause(); await this.#ctx?.suspend(); } else this.#el.pause();
    } else {
      this.#playing = true;
      if (this.#mode === "buffer") { this.#hear(); this.#queueNext(this.#gen); await this.#ctx?.resume(); } else { this.#out.pause(); await this.#el.play().catch(() => {}); }
    }
    this.#notify();
  }

  // Load a queue without playing it: a restored session, or the share page.
  set(tracks: T[], i = -1, from = 0) {
    this.#stop();
    this.#out.pause();
    this.#buffers.clear();
    this.#queue = tracks.slice();
    this.#cur = i < this.#queue.length ? i : -1;
    this.#resumeAt = this.#cur >= 0 ? from : 0;
    this.#setPlaying(false);
  }

  // Replace the queue and play from track i. Buffers the new queue does not
  // start with go before the first is decoded.
  play(tracks: T[], i = 0) {
    this.#wake(tracks[i]);
    const keep = new Set([tracks[i]?.src, tracks[i + 1]?.src]);
    for (const k of this.#buffers.keys()) if (!keep.has(k)) this.#buffers.delete(k);
    this.#queue = tracks.slice();
    this.#go(i, 0);
  }

  // Play these next, starting now, and keep the rest of the queue after them.
  playNow(tracks: T[]) { this.#wake(tracks[0]); this.#queue.splice(this.#cur + 1, 0, ...tracks); this.#go(this.#cur + 1, 0); }

  // Queue these after the playing track, without interrupting it.
  playNext(tracks: T[]) {
    this.#queue.splice(this.#cur + 1, 0, ...tracks);
    if (this.#mode === "buffer") this.#requeue();
    this.#notify();
  }

  // Put these in place of what is queued after the playing track.
  follow(tracks: T[]) {
    this.#queue.splice(this.#cur + 1, Infinity, ...tracks);
    if (this.#mode === "buffer") this.#requeue();
    this.#notify();
  }

  append(tracks: T[]) {
    const wasLast = this.#cur === this.#queue.length - 1;
    this.#queue.push(...tracks);
    if (wasLast && this.#mode === "buffer") this.#requeue();
    this.#notify();
  }

  // Put these before and after what is queued, around the playing track.
  surround(before: T[], after: T[]) {
    this.#queue.unshift(...before);
    if (this.#cur >= 0) this.#cur += before.length;
    this.#queue.push(...after);
    if (!this.#queued) this.#queueNext(this.#gen);
    this.#notify();
  }

  playAt(i: number, from = 0) { this.#wake(this.#queue[i]); this.#go(i, from); }

  remove(i: number) {
    if (i < 0 || i >= this.#queue.length) return;
    this.#queue.splice(i, 1);
    if (i === this.#cur) {
      if (this.#playing) this.#go(i, 0);
      else { this.#stop(); this.#cur = i < this.#queue.length ? i : -1; this.#resumeAt = 0; this.#notify(); }
      return;
    }
    if (i < this.#cur) this.#cur--;
    else if (i === this.#cur + 1 && this.#mode === "buffer") this.#requeue();
    this.#notify();
  }

  clear() { this.#stop(); this.#out.pause(); this.#buffers.clear(); this.#queue = []; this.#cur = -1; this.#resumeAt = 0; this.#setPlaying(false); }

  next() { this.#wake(this.#queue[this.#cur + 1]); if (this.#cur + 1 < this.#queue.length) this.#go(this.#cur + 1, 0); }

  prev() {
    this.#wake(this.#queue[Math.max(this.#cur - 1, 0)]);
    this.#go(this.position > 3 || this.#cur <= 0 ? Math.max(this.#cur, 0) : this.#cur - 1, 0);
  }

  seek(s: number) {
    if (this.#cur < 0) return;
    if (this.#mode === "stream") {
      this.#el.currentTime = this.#resumeAt = s;
      this.#notify();
      return;
    }
    if (!this.#playing && this.#mode === "buffer") this.#stop();
    if (this.#mode === null) { this.#resumeAt = s; this.#notify(); return; }
    this.#wake(this.#queue[this.#cur]);
    this.#go(this.#cur, s);
  }
}

// m:ss, as both pages print a position and a length.
export const fmt = (s: number) => {
  s = Math.max(0, Math.floor(s || 0));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

// How far the kit's Slider is drawn done, and how far what it moves through has
// arrived where `reach` says.
export const fill = (el: HTMLInputElement, reach?: number) => {
  const share = (at: number) => `${Number(el.max) > 0 ? Math.min(1, at / Number(el.max)) * 100 : 0}%`;
  el.style.setProperty("--fill", share(Number(el.value)));
  // With nothing loaded there is nothing to wait for, so the track is whole.
  if (reach !== undefined) el.style.setProperty("--reach", Number(el.max) > 0 ? share(reach) : "100%");
};

// The seek range (one matching `selector`) being dragged, which the clock must
// not move under the finger. Focus is no guide: a clicked range keeps it long
// after the drag ends.
export function dragged(selector: string) {
  let held: HTMLInputElement | null = null;
  for (const type of ["pointerdown", "touchstart"]) {
    document.addEventListener(type, (e) => {
      if (e.target instanceof HTMLInputElement && e.target.matches(selector)) held = e.target;
    }, { passive: true });
  }
  for (const type of ["pointerup", "pointercancel", "touchend", "touchcancel", "change", "focusout"]) {
    document.addEventListener(type, (e) => {
      if ((type === "focusout" || type === "change") && e.target !== held) return;
      held = null;
    }, { passive: true });
  }
  return () => held;
}

// Calls `draw` four times a second while the music plays and the page is in
// view, and not at all otherwise: a paused or hidden page schedules nothing.
// The returned function is told whether the player is playing, from its
// onChange.
export function clock(draw: () => void) {
  let playing = false;
  let timer: ReturnType<typeof setInterval> | undefined;
  const update = () => {
    const run = playing && !document.hidden;
    if (run && timer === undefined) timer = setInterval(draw, 250);
    if (!run && timer !== undefined) { clearInterval(timer); timer = undefined; }
  };
  document.addEventListener("visibilitychange", () => { if (!document.hidden) draw(); update(); });
  return (now: boolean) => { playing = now; update(); };
}

// Text cut short by an ellipsis has the whole of it as its tooltip, on every
// page, with nothing in the markup asking for it. Decided as the pointer
// arrives, so it follows the width the text has now, and never put over a
// title the page gave the element itself: a title is ours only while it is the
// text we put there.
document.addEventListener("pointerover", (e) => {
  for (let el = e.target; el instanceof Element && el !== document.body; el = el.parentElement) {
    if (!(el instanceof HTMLElement) || getComputedStyle(el).textOverflow !== "ellipsis") continue;
    const ours = el.hasAttribute("data-cut") && el.title === el.dataset.cut;
    if (el.title && !ours) continue;
    if (el.scrollWidth > el.clientWidth) {
      el.title = el.dataset.cut = el.innerText.trim();
      return;
    }
    if (ours) el.removeAttribute("title");
  }
}, { passive: true });
