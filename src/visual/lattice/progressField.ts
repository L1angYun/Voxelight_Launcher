import { parseColor, rgbToHex } from "../../design/color";
import { clamp } from "../glass/jelly";
import { DOT_FRAME_LIMIT_SECONDS, DotField, seededRandom, type DotSpring } from "./dots";
import { devicePitch, LATTICE, snapCenter } from "./grammar";
import type { LatticeStatus } from "./model";
import type { LatticeMotion } from "./staticMotion";

export interface ProgressPalette {
  gas: string;
  lit: string;
  light?: boolean;
  tints?: readonly string[];
}

export type ProgressContext = Pick<CanvasRenderingContext2D, "fillStyle" | "globalAlpha" | "clearRect" | "fill">;

const GAS_SPRING: DotSpring = { stiffness: 14, damping: 4.5 };
const LOCK_SPRING: DotSpring = { stiffness: 60, damping: 8 };
const GAS_ALPHA = 0.34;
const GAS_SPREAD_COLUMNS = 6;
const GAS_SPREAD_HEIGHT = 0.3;
const EASE_PER_SECOND = 6;
const LOCK_DISTANCE_PX = 0.8;
const GAS_HOME_INTERVAL = 1 / 60;
const GAS_PATH_INTERVAL = 1 / 30;

export function progressGrid(width: number, height: number, dpr: number) {
  const pitch = devicePitch(LATTICE.fine, dpr);
  const pitchDp = Math.round(pitch * dpr);
  const columns = Math.floor(Math.round(width * dpr) / pitchDp);
  // Two rows at most, so every site lies inside the bar, with a tile of vertical
  // breathing room for the gas cloud.
  const rows = clamp(Math.floor(height / pitch) - 1, 0, 2);
  const size = dpr >= 1.5 ? 3 : Math.round(LATTICE.dot * dpr);
  const left = Math.floor((Math.round(width * dpr) - columns * pitchDp) / 2);
  const top = Math.floor((Math.round(height * dpr) - rows * pitchDp) / 2);
  return { columns, rows, pitchDp, size,
    x: snapCenter((left + Math.floor(pitchDp / 2)) / dpr, size, dpr) * dpr,
    y: snapCenter((top + Math.floor(pitchDp / 2)) / dpr, size, dpr) * dpr,
  };
}

/** A column counts as built only when its whole share of the work is done. */
export function filledColumns(fraction: number, columns: number): number {
  if (!Number.isFinite(fraction) || !(columns > 0)) return 0;
  return Math.min(columns, Math.floor(clamp(fraction, 0, 1) * columns + 1e-6));
}

/** A late report cannot pull the fill back. Zero starts a fresh transfer. */
export function progressTarget(previous: number, fraction: number): number {
  return Number.isFinite(fraction) && fraction > 0 ? Math.max(previous, Math.min(1, fraction)) : 0;
}

function roundMark(path: Path2D, x: number, y: number, r: number): void {
  path.moveTo(x + r, y);
  path.arc(x, y, r, 0, Math.PI * 2);
}

/** The loose dots around the progress bar. They drift ahead of it, fly into it as
 *  it reaches them and are gone: the solid bar alone shows the share. */
export class LatticeProgressField {
  private dots = new DotField(0);
  private siteX = new Float32Array(0);
  private siteY = new Float32Array(0);
  private anchorX = new Float32Array(0);
  private anchorY = new Float32Array(0);
  private column = new Uint16Array(0);
  private built = new Uint8Array(0);
  private locked = new Uint8Array(0);
  private gasPath: Path2D | undefined;
  private gasPathTime = -Infinity;
  private gasHomeTime = -Infinity;
  private converging = false;
  private grid = progressGrid(0, 0, 1);
  private width = 0;
  private height = 0;
  private dpr = 1;
  private displayed = 0;
  private target = 0;
  private drifting = false;
  private clock = 0;
  private paused = false;

  constructor(private readonly seed = 1) {}

  get columnCount(): number { return this.grid.columns; }
  get dotCount(): number { return this.dots.count; }
  get targetColumns(): number { return this.drifting ? 0 : filledColumns(this.target, this.columnCount); }
  get solidCount(): number { return this.built.reduce((sum, value) => sum + value, 0); }
  get lockedCount(): number { return this.locked.reduce((sum, value) => sum + value, 0); }

  setTarget(fraction: number): void {
    this.drifting = false;
    this.target = Number.isFinite(fraction) ? clamp(fraction, 0, 1) : 0;
  }

  /** No known total: nothing to condense onto, the dots only drift. */
  setDrifting(): void {
    this.drifting = true;
    this.target = 0;
  }

  setPaused(paused: boolean): void {
    this.paused = paused;
  }

  resize(width: number, height: number, dpr = 1): void {
    const nextWidth = Math.round(width * dpr);
    const nextHeight = Math.round(height * dpr);
    if (nextWidth === this.width && nextHeight === this.height && dpr === this.dpr) return;
    this.width = nextWidth;
    this.height = nextHeight;
    this.dpr = dpr;
    this.grid = progressGrid(width, height, dpr);
    const { columns, rows, x, y, pitchDp, size } = this.grid;
    const count = columns * rows;
    this.dots = new DotField(count, seededRandom(this.seed));
    this.siteX = new Float32Array(count);
    this.siteY = new Float32Array(count);
    this.anchorX = new Float32Array(count);
    this.anchorY = new Float32Array(count);
    this.column = new Uint16Array(count);
    this.built = new Uint8Array(count);
    this.locked = new Uint8Array(count);
    for (let index = 0; index < count; index += 1) {
      const column = index % columns;
      this.column[index] = column;
      this.siteX[index] = (x + column * pitchDp) / dpr;
      this.siteY[index] = (y + Math.floor(index / columns) * pitchDp) / dpr;
      this.anchorX[index] = clamp(this.siteX[index] + (this.dots.seed[index] - 0.5) * pitchDp / dpr * GAS_SPREAD_COLUMNS, size / dpr, width - size / dpr);
      this.anchorY[index] = clamp(this.siteY[index] + Math.sin(index * 12.9898) * GAS_SPREAD_HEIGHT * height, size / dpr, height - size / dpr);
    }
    this.settle();
  }

  settle(): void {
    this.gasPathTime = this.gasHomeTime = -Infinity;
    this.converging = false;
    const dots = this.dots;
    this.displayed = this.drifting ? 0 : this.target;
    const filled = filledColumns(this.displayed, this.columnCount);
    for (let index = 0; index < dots.count; index += 1) {
      const solid = this.column[index] < filled;
      this.built[index] = this.locked[index] = Number(solid);
      dots.setHome(index, solid ? this.siteX[index] : this.anchorX[index],
        solid ? this.siteY[index] : this.anchorY[index], solid ? 1 : GAS_ALPHA);
    }
    dots.snap();
  }

  step(seconds: number): boolean {
    if (this.paused || !this.dotCount) return false;
    const dt = clamp(Number.isFinite(seconds) ? seconds : 0, 0, DOT_FRAME_LIMIT_SECONDS);
    this.clock += dt;
    if (!this.drifting) {
      this.displayed += (this.target - this.displayed) * Math.min(1, dt * EASE_PER_SECOND);
      if (Math.abs(this.target - this.displayed) < 0.0005) this.displayed = this.target;
    }
    const dots = this.dots;
    const filled = filledColumns(this.displayed, this.columnCount);
    let converging = false;
    const refreshGas = this.clock - this.gasHomeTime >= GAS_HOME_INTERVAL;
    if (refreshGas) this.gasHomeTime = this.clock;
    for (let index = 0; index < dots.count; index += 1) {
      const solid = !this.drifting && this.column[index] < filled;
      if (solid) {
        if (this.locked[index]) continue;
        if (!this.built[index]) {
          this.built[index] = 1;
          this.gasPathTime = -Infinity;
          dots.setHome(index, this.siteX[index], this.siteY[index], 1);
          dots.delay[index] = dots.seed[index] * 0.2;
        }
        const dx = dots.x[index] - this.siteX[index], dy = dots.y[index] - this.siteY[index];
        if (dx * dx + dy * dy < LOCK_DISTANCE_PX * LOCK_DISTANCE_PX) {
          this.locked[index] = 1;
          dots.alpha[index] = 1;
          dots.place(index, this.siteX[index], this.siteY[index]);
        }
        else converging = true;
      } else {
        const dissolving = this.built[index] === 1;
        if (dissolving) {
          this.gasPathTime = -Infinity;
          this.built[index] = this.locked[index] = 0;
          dots.delay[index] = 0;
          dots.vx[index] = (dots.seed[index] - 0.5) * 50;
          dots.vy[index] = Math.sin(index * 78.233) * 25;
        }
        if (!refreshGas && !dissolving) continue;
        const phase = dots.seed[index] * Math.PI * 2;
        const swayX = Math.sin(this.clock * (0.6 + dots.seed[index] * 0.7) + phase) * 6;
        const swayY = Math.cos(this.clock * (0.8 + dots.seed[index] * 0.6) + phase * 1.3) * 4;
        dots.setHome(index, this.anchorX[index] + swayX, this.anchorY[index] + swayY, GAS_ALPHA);
      }
    }
    this.converging = converging;
    const spring = converging ? LOCK_SPRING : GAS_SPRING;
    dots.stiffness = spring.stiffness;
    dots.damping = spring.damping;
    dots.step(dt, this.locked);
    return this.drifting || this.displayed < 1 || converging;
  }

  draw(context: ProgressContext, palette: ProgressPalette): void {
    context.clearRect(0, 0, this.width, this.height);
    const dots = this.dots;
    let condensing: Path2D | undefined;
    const dpr = this.dpr;
    const gasSize = Math.round(LATTICE.dot * dpr);
    const half = this.grid.size / 2;
    // Gas moves by less than one device pixel between refreshes. Reuse its
    // path while the faster condensing dots get a fresh path on every draw.
    const refreshGas = this.clock - this.gasPathTime >= GAS_PATH_INTERVAL;
    if (refreshGas) {
      this.gasPathTime = this.clock;
      this.gasPath = undefined;
    }
    if (refreshGas || this.converging) {
      for (let index = 0; index < dots.count; index += 1) {
        if (this.locked[index]) continue;
        const x = dots.x[index] * dpr, y = dots.y[index] * dpr;
        if (this.built[index]) {
          condensing ??= new Path2D();
          roundMark(condensing, x, y, half);
        } else if (refreshGas) {
          const gas = this.gasPath ??= new Path2D();
          if (dots.alpha[index] > GAS_ALPHA + 0.05) roundMark(gas, x, y, gasSize / 2);
          else gas.rect(Math.round(x - gasSize / 2), Math.round(y - gasSize / 2), gasSize, gasSize);
        }
      }
    }
    if (this.gasPath) {
      context.globalAlpha = GAS_ALPHA;
      context.fillStyle = palette.gas;
      context.fill(this.gasPath);
      context.globalAlpha = 1;
    }
    if (condensing) {
      context.fillStyle = palette.lit;
      context.fill(condensing);
    }
  }
}

const MAX_MOTES = 22;
const LITE_MOTES = Math.floor(MAX_MOTES / 3);
const REACH = 150;
const MAX_RADIUS = 1.25;
const HALF_FLOW_BYTES = 4 * 1024 * 1024;
const MIN_FLOW = 0.03;
const HEAD_RATE = 4;

/** Built once per palette change, shared by all visible bars. */
export function mergeTints(gas: string, lit: string): string[] {
  const a = parseColor(gas), b = parseColor(lit);
  return Array.from({ length: 33 }, (_, i) => {
    const t = i / 32;
    return rgbToHex(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t);
  });
}

function smooth(t: number): number {
  t = clamp(t, 0, 1);
  return t * t * (3 - 2 * t);
}

interface Mote {
  age: number;
  life: number;
  distance: number;
  offset: number;
  phase: number;
  radius: number;
}

function lateral(mote: Mote, age: number): number {
  const bend = smooth((age - 0.35) / 0.65);
  return mote.offset * (1 - 0.86 * bend) + Math.sin(4 * age + mote.phase) * 1.3 * (1 - age);
}

type MergeContext = Pick<CanvasRenderingContext2D,
  "clearRect" | "globalAlpha" | "fillStyle" | "beginPath" | "arc" | "lineTo" | "fill">;

/** Motes travel in the moving head's coordinates. Only the live prefix of
 *  the pool is visited, and a landing recycles its slot without a splice. */
export class MergeProgressField {
  private readonly motes: Mote[] = Array.from({ length: MAX_MOTES }, () =>
    ({ age: 0, life: 0, distance: 0, offset: 0, phase: 0, radius: 0 }));
  private width = 0;
  private height = 0;
  private dpr = 1;
  private target = 0;
  private running = false;
  private done = false;
  private lite = false;
  private measured: number | undefined;
  private flow = 0;
  private due = 0;
  dotCount = 0;
  head = 0;
  flash = 0;

  constructor(private readonly random = seededRandom(2)) {}

  resize(width: number, height: number, dpr = 1): void {
    this.width = width;
    this.height = height;
    this.dpr = dpr;
  }

  setTarget(fraction: number | null, status: LatticeStatus, motion: LatticeMotion, bytesPerSecond?: number): void {
    const known = fraction !== null && status !== "unknown";
    const running = known && motion !== "none" && (status === "active" || status === "done");
    const restart = !this.running || !running || (fraction === 0 && this.target > 0) || (this.done && status === "active");
    this.target = progressTarget(restart ? 0 : this.target, known ? fraction : 0);
    this.running = running;
    this.done = status === "done";
    this.lite = motion === "lite";
    // Keep even a trickle above the idle threshold. An explicit zero is idle.
    if (bytesPerSecond === undefined || !Number.isFinite(bytesPerSecond)) this.measured = undefined;
    else this.measured = bytesPerSecond <= 0 ? 0 : Math.max(0.06, bytesPerSecond / (bytesPerSecond + HALF_FLOW_BYTES));
    if (restart) {
      this.head = this.target;
      this.flow = this.due = this.dotCount = this.flash = 0;
    }
    if (this.lite) this.dotCount = Math.min(this.dotCount, LITE_MOTES);
  }

  step(seconds: number): boolean {
    if (!this.running || !this.width || !this.height) return false;
    const dt = clamp(Number.isFinite(seconds) ? seconds : 0, 0, DOT_FRAME_LIMIT_SECONDS);
    const finishing = this.done || this.target === 1;
    const gap = this.target - this.head;
    this.head += gap * (1 - Math.exp(-dt * (finishing ? 7 : HEAD_RATE)));
    if (this.target - this.head < 0.0004) this.head = this.target;

    // Updates report percentages only. At 4/s the gap estimates a quarter
    // second of work. A 30 second transfer reaches full flow.
    const wanted = finishing ? 0 : this.measured ?? Math.min(1, gap * HEAD_RATE * 30);
    this.flow += (wanted - this.flow) * (1 - Math.exp(-dt * 3));
    this.flash *= Math.exp(-dt * 5);
    if (this.flash < 0.001) this.flash = 0;

    // Thin out arrivals as the remaining groove gets too short for a flight.
    const remaining = this.width * (1 - this.head);
    const room = clamp((remaining - 8) / 60, 0, 1);
    if (!finishing && this.flow > MIN_FLOW && room > 0) {
      const limit = this.lite ? LITE_MOTES : MAX_MOTES;
      this.due += dt * (3 + this.flow * 17) * room / (this.lite ? 3 : 1);
      if (this.due >= 1) {
        this.due -= 1;
        if (this.dotCount < limit) {
          const m = this.motes[this.dotCount++];
          m.age = 0;
          m.life = 1.15 + this.random() * 0.55;
          m.distance = 60 + this.random() * (REACH - 60);
          m.offset = (this.random() < 0.5 ? -1 : 1) * (4 + this.random() * 9);
          m.phase = this.random() * 6 - 3;
          m.radius = 0.8 + this.random() * (MAX_RADIUS - 0.8);
        }
      }
    } else this.due = 0;

    for (let i = this.dotCount - 1; i >= 0; i--) {
      const m = this.motes[i];
      m.age += dt * ((0.28 + this.flow * 1.25) / m.life + (finishing ? 2.2 : 0));
      if (m.age < 1 && remaining > MAX_RADIUS) continue;
      this.motes[i] = this.motes[--this.dotCount];
      this.motes[this.dotCount] = m;
      this.flash = Math.min(1, this.flash + 0.3);
    }
    return this.head < this.target || this.dotCount > 0 || this.flash > 0 ||
      (!finishing && room > 0 && (wanted > MIN_FLOW || this.flow > MIN_FLOW));
  }

  draw(context: MergeContext, palette: ProgressPalette): void {
    const d = this.dpr, x0 = this.head * this.width, y0 = this.height / 2;
    context.clearRect(0, 0, this.width * d, this.height * d);
    // Keep both ends of every thread inside the measured slot, including the
    // shorter Downloads row and the last few pixels before completion.
    const room = Math.max(0, this.width - x0 - MAX_RADIUS);
    const spread = Math.max(0, Math.min(1, (y0 - MAX_RADIUS) / 14.3, room / 24));
    const reach = Math.min(1, room / REACH);
    for (let i = 0; i < this.dotCount; i++) {
      const m = this.motes[i], u = m.age;
      const distance = m.distance * reach;
      const x = (x0 + distance * (1 - u ** 2.7)) * d;
      const y = (y0 + lateral(m, u) * spread) * d;
      const r = m.radius * d;
      const tint = smooth((u - 0.1) / 0.45);
      context.fillStyle = palette.tints?.[Math.round(tint * 32)] ?? (tint < 0.5 ? palette.gas : palette.lit);
      context.globalAlpha = smooth(u / 0.3) * (palette.light ? 0.5 + 0.26 * u : 0.35 + 0.65 * u);
      context.beginPath();
      // Let the tail catch the nose at the very end, so a long thread
      // contracts into the flash instead of disappearing in one frame.
      const tail = Math.max(0, u - (0.055 + 0.05 * u) * smooth((1 - u) / 0.08));
      const end = this.lite ? x : (x0 + distance * (1 - tail ** 2.7)) * d;
      if (end - x < r) {
        context.arc(x, y, r, 0, Math.PI * 2);
      } else {
        // A rounded nose and a tapered tail form one mark. Its length grows
        // with the distance travelled over the preceding slice of the curve.
        context.arc(x, y, r, Math.PI / 2, 1.5 * Math.PI);
        context.lineTo(end, (y0 + lateral(m, tail) * spread) * d);
      }
      context.fill();
    }
    context.globalAlpha = 1;
  }
}
