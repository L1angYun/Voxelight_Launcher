import { MOTION } from "../../design/motion";

/** A cubic-bezier easing as its two inner control points, like CSS writes it. */
export type Curve = readonly [number, number, number, number];

const clamp01 = (value: number) => value < 0 ? 0 : value > 1 ? 1 : value;
const along = (p1: number, p2: number, u: number) => {
  const v = 1 - u;
  return 3 * v * v * u * p1 + 3 * v * u * u * p2 + u * u * u;
};
const slopeAlong = (p1: number, p2: number, u: number) => {
  const v = 1 - u;
  return 3 * v * v * p1 + 6 * v * u * (p2 - p1) + 3 * u * u * (1 - p2);
};

/** The curve's own parameter where its time axis reaches x. */
function parameterAt(curve: Curve, x: number): number {
  let u = x;
  for (let step = 0; step < 8; step++) {
    const error = along(curve[0], curve[2], u) - x;
    if (Math.abs(error) < 1e-6) return u;
    const slope = slopeAlong(curve[0], curve[2], u);
    if (Math.abs(slope) < 1e-6) break;
    u = clamp01(u - error / slope);
  }
  let low = 0, high = 1;
  u = x;
  for (let step = 0; step < 32; step++) {
    const value = along(curve[0], curve[2], u);
    if (Math.abs(value - x) < 1e-6) break;
    if (value < x) low = u; else high = u;
    u = (low + high) / 2;
  }
  return u;
}

/** Progress (0 to 1) at time x (0 to 1). */
export function easeAt(curve: Curve, x: number): number {
  if (x <= 0) return 0;
  if (x >= 1) return 1;
  return along(curve[1], curve[3], parameterAt(curve, x));
}

/** How fast progress moves at time x, in progress per unit of time. */
export function easeSlope(curve: Curve, x: number): number {
  const u = parameterAt(curve, clamp01(x));
  const dx = slopeAlong(curve[0], curve[2], u);
  const dy = slopeAlong(curve[1], curve[3], u);
  if (dx > 1e-6) return dy / dx;
  // Where time stands still (u at 0 with a zero first control point) the curve leaves
  // along the line to its first control point.
  return curve[0] > 1e-6 ? curve[1] / curve[0] : 0;
}

/** How long a box takes to glide over this many pixels, in seconds. */
export function glideSeconds(distance: number): number {
  const scaled = MOTION.duration.enter * Math.sqrt(Math.abs(distance) / MOTION.glide.referencePx);
  return Math.min(MOTION.glide.maxSeconds, Math.max(MOTION.duration.content, scaled));
}

/**
 * The ease for a glide that sets off at `slope` (its starting speed as a share of
 * the whole distance per whole duration). A box that is already moving faster
 * than the ease starts keeps its speed instead of braking; anything slower
 * starts like a new glide.
 */
export function curveFrom(slope: number): Curve {
  const [x1, y1, x2, y2] = MOTION.ease;
  if (!(slope > y1 / x1)) return MOTION.ease;
  return [Math.max(.02, y1 / slope), y1, x2, y2];
}

export type GlideSource = "content" | "resize";

export interface GlideClock {
  now(): number;
  frame(callback: (time: number) => void): number;
  cancel(handle: number): void;
}

const browserClock: GlideClock = {
  now: () => performance.now(),
  frame: callback => requestAnimationFrame(callback),
  cancel: handle => cancelAnimationFrame(handle),
};

interface Run { from: number; to: number; start: number; ms: number; curve: Curve }

/**
 * Drives one length (a box's height or width) one frame at a time, without
 * React. `pin` holds the length where it is on screen before the layout takes
 * new content; `to` then glides it from there, or hands it back at once when
 * the new length is the same, and a new target mid-way starts from the length
 * on screen and keeps its speed. A resize report can only schedule the
 * handoff. `write(null)` lets layout set the length again.
 */
export class Glide {
  private run: Run | null = null;
  private handle: number | null = null;
  private releasing: number | null = null;
  private shown: number | null = null;
  private shownAt = 0;

  constructor(
    private readonly write: (value: number | null) => void,
    private readonly clock: GlideClock = browserClock,
  ) {}

  get gliding(): boolean { return this.run !== null; }

  /** Pinned or moving: the layout does not set this length now. */
  get held(): boolean { return this.shown !== null; }

  /** The length on screen while held. */
  get length(): number | null { return this.shown; }

  /** Cancels a release a resize observer asked for that a new change has overtaken. */
  private cancelReleaseSoon(): void {
    if (this.releasing === null) return;
    this.clock.cancel(this.releasing);
    this.releasing = null;
  }

  /** Stops a held length where it is on screen and keeps it there until `to` or `release`. */
  hold(): void {
    this.cancelReleaseSoon();
    if (this.shown === null) return;
    if (this.handle !== null) this.clock.cancel(this.handle);
    this.handle = null;
    this.run = null;
  }

  /** Pins the length where it is on screen; `to` then glides it on or lets it go. A held length stays where it is. */
  pin(value: number): void {
    if (this.shown !== null) return;
    this.shown = value;
    this.shownAt = this.clock.now();
    this.write(value);
  }

  /** Glides a held length to `target`; a length nothing holds is already where the layout puts it. */
  to(target: number, source: GlideSource): void {
    const from = this.shown;
    if (from === null) return;
    this.cancelReleaseSoon();
    let speed = 0, start = this.shownAt;
    if (this.run) {
      const run = this.run;
      if (Math.abs(run.to - target) < .5) return;
      speed = (run.to - run.from) * easeSlope(run.curve, clamp01((this.shownAt - run.start) / run.ms)) / run.ms;
    } else start = this.clock.now();
    const distance = target - from;
    // The target is rounded. Releasing even a fraction of a pixel can resize
    // an ancestor that the browser already measured in this delivery.
    if (Math.abs(distance) < .5) {
      if (source === "resize") {
        this.hold();
        this.releaseSoon();
      } else this.release();
      return;
    }
    const ms = glideSeconds(distance) * 1000;
    this.run = { from, to: target, start, ms, curve: curveFrom(speed * ms / distance) };
    this.schedule();
  }

  /** Hands the length back to the layout at once. */
  release(): void {
    for (const handle of [this.handle, this.releasing]) if (handle !== null) this.clock.cancel(handle);
    this.handle = this.releasing = null;
    this.run = null;
    if (this.shown === null) return;
    this.shown = null;
    this.write(null);
  }

  /** Hands the length back next frame, for a caller that must not resize anything now; a later hold or to cancels it. */
  releaseSoon(): void {
    if (this.releasing !== null || this.shown === null) return;
    this.releasing = this.clock.frame(() => {
      this.releasing = null;
      this.release();
    });
  }

  private schedule() {
    if (this.handle !== null) return;
    this.handle = this.clock.frame(time => {
      this.handle = null;
      const run = this.run;
      if (!run) return;
      const x = (time - run.start) / run.ms;
      if (x >= 1) {
        this.release();
        return;
      }
      this.shown = run.from + (run.to - run.from) * easeAt(run.curve, Math.max(0, x));
      this.shownAt = time;
      this.write(this.shown);
      this.schedule();
    });
  }
}
