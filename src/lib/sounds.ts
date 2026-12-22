// SPDX-License-Identifier: GPL-3.0-only
/**
 * The launcher's own sounds, all written for it from calculated tones. They are
 * lossless, because a lossy codec leaves its noise too close under partials this
 * pure. They ship as lazy data URLs, because the content security policy lets
 * the page fetch nothing but the backend. Nothing loads, and no audio device
 * opens, until sounds are on and one is due.
 */
const FILES = {
  "gate-open": () => import("./sounds/gate-open.flac?inline"),
  launch: () => import("./sounds/launch.flac?inline"),
  return: () => import("./sounds/return.flac?inline"),
  failed: () => import("./sounds/failed.flac?inline"),
  installed: () => import("./sounds/installed.flac?inline"),
  welcome: () => import("./sounds/welcome.flac?inline"),
  reply: () => import("./sounds/reply.flac?inline"),
  flip: () => import("./sounds/flip.flac?inline"),
} as const;
export type SoundName = keyof typeof FILES;

/** A cue that cannot start within this time of its beat is dropped, not played late. */
const LATE_MS = 250;
const FADE_S = .12;
const IDLE_MS = 2000;

let enabled = false;
let context: AudioContext | null = null;
let idle: ReturnType<typeof setTimeout> | null = null;
const buffers = new Map<SoundName, Promise<AudioBuffer>>();
const playing = new Set<() => void>();

function decode(name: SoundName, audio: AudioContext): Promise<AudioBuffer> {
  const known = buffers.get(name);
  if (known) return known;
  const buffer = FILES[name]().then(({ default: url }) => {
    const binary = atob(url.slice(url.indexOf(",") + 1));
    return audio.decodeAudioData(Uint8Array.from(binary, char => char.charCodeAt(0)).buffer);
  });
  buffer.catch(() => buffers.delete(name));
  buffers.set(name, buffer);
  return buffer;
}

/** An open context keeps the audio device awake, so it sleeps between sounds. */
function rest() {
  if (idle) clearTimeout(idle);
  idle = playing.size ? null : setTimeout(() => { idle = null; void context?.suspend().catch(() => undefined); }, IDLE_MS);
}

/** Follows the setting. Turning sounds off also ends the ones still playing. */
export function setSoundEnabled(next: boolean) {
  enabled = next;
  if (!next) for (const stop of [...playing]) stop();
}

/**
 * Plays a sound, `delayMs` from now so that it can meet a beat on screen.
 * `preview` is for the setting itself, which is switched on by the same click.
 * Returns a function that fades it out, or cancels it before it starts.
 */
export function playSound(name: SoundName, { delayMs = 0, preview = false }: { delayMs?: number; preview?: boolean } = {}): () => void {
  const nothing = () => {};
  if ((!enabled && !preview) || typeof window === "undefined" || typeof window.AudioContext !== "function") return nothing;
  // Before the first click or key the browser would hold the sound back and
  // release it at an unrelated moment.
  if (navigator.userActivation && !navigator.userActivation.hasBeenActive) return nothing;
  const due = performance.now() + delayMs;
  let source: AudioBufferSourceNode | null = null, gain: GainNode | null = null, startsAt = 0, over = false;
  const end = () => {
    if (over) return;
    over = true;
    playing.delete(stop);
    rest();
  };
  const stop = () => {
    if (over) return;
    if (context && source && gain) {
      const now = context.currentTime;
      // A sound still waiting for its beat must not be heard at all.
      const end = now < startsAt ? now : now + FADE_S;
      gain.gain.setValueAtTime(1, now);
      gain.gain.linearRampToValueAtTime(0, end);
      source.stop(end);
    }
    end();
  };
  playing.add(stop);
  rest();
  void (async () => {
    context ??= new window.AudioContext({ latencyHint: "interactive" });
    const audio = context;
    const [buffer] = await Promise.all([decode(name, audio), audio.state === "running" ? undefined : audio.resume()]);
    const wait = due - performance.now();
    if (over || wait < -LATE_MS) { end(); return; }
    source = audio.createBufferSource();
    gain = audio.createGain();
    source.buffer = buffer;
    source.connect(gain).connect(audio.destination);
    source.addEventListener("ended", end);
    startsAt = audio.currentTime + Math.max(0, wait) / 1000;
    source.start(startsAt);
  })().catch(end);
  return stop;
}
