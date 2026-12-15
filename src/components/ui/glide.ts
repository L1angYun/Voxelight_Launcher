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
 * Drives one length (a box's height or width) from where it is to a new size,
 * one frame at a time, without React. A new target mid-way starts from the
 * length on screen and keeps its speed. `write(null)` hands the length back to
 * the layout.
 */
export class Glide {
  private run: Run | null = null;
  private handle: number | null = null;

  constructor(
    private readonly write: (value: number | null) => void,
    private readonly clock: GlideClock = browserClock,
  ) {}

  get gliding(): boolean { return this.run !== null; }

  get target(): number | null { return this.run?.to ?? null; }

  /** Glides to `target`; `from` is the size on screen when nothing is moving yet. */
  to(target: number, from: number): void {
    const now = this.clock.now();
    let start = from, speed = 0;
    if (this.run) {
      const run = this.run;
      const x = clamp01((now - run.start) / run.ms);
      start = run.from + (run.to - run.from) * easeAt(run.curve, x);
      speed = (run.to - run.from) * easeSlope(run.curve, x) / run.ms;
      if (Math.abs(run.to - target) < .5) return;
    }
    const distance = target - start;
    if (Math.abs(distance) < .5) {
      this.settle();
      return;
    }
    const ms = glideSeconds(distance) * 1000;
    this.run = { from: start, to: target, start: now, ms, curve: curveFrom(speed * ms / distance) };
    this.write(start);
    this.schedule();
  }

  /** Stops where the layout wants the box, without moving. */
  settle(): void {
    if (this.handle !== null) this.clock.cancel(this.handle);
    this.handle = null;
    const was = this.run !== null;
    this.run = null;
    if (was) this.write(null);
  }

  private schedule() {
    if (this.handle !== null) return;
    this.handle = this.clock.frame(time => {
      this.handle = null;
      const run = this.run;
      if (!run) return;
      const x = (time - run.start) / run.ms;
      if (x >= 1) {
        this.settle();
        return;
      }
      this.write(run.from + (run.to - run.from) * easeAt(run.curve, Math.max(0, x)));
      this.schedule();
    });
  }
}
