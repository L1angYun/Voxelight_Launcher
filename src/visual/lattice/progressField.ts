import { clamp } from "../glass/jelly";
import { DOT_FRAME_LIMIT_SECONDS, DotField, seededRandom, type DotSpring } from "./dots";
import { devicePitch, LATTICE, snapCenter } from "./grammar";

export interface ProgressPalette {
  gas: string;
  solid: string;
  flash: string;
}

export type ProgressContext = Pick<CanvasRenderingContext2D, "fillStyle" | "globalAlpha" | "clearRect" | "fill">;

const GAS_SPRING: DotSpring = { stiffness: 14, damping: 4.5 };
const LOCK_SPRING: DotSpring = { stiffness: 60, damping: 8 };
const GAS_ALPHA = 0.34;
const GAS_SPREAD_COLUMNS = 6;
const GAS_SPREAD_HEIGHT = 0.3;
const EASE_PER_SECOND = 6;
const FLASH_DECAY_PER_SECOND = 2.2;
const FLASH_VISIBLE = 0.35;
const LOCK_DISTANCE_PX = 0.8;
const GAS_HOME_INTERVAL = 1 / 60;
const GAS_PATH_INTERVAL = 1 / 30;

export function progressGrid(width: number, height: number, dpr: number, compact = false) {
  const pitch = devicePitch(LATTICE.fine, dpr);
  const pitchDp = Math.round(pitch * dpr);
  const columns = Math.floor(Math.round(width * dpr) / pitchDp);
  // Leave a tile of vertical breathing room for the gas cloud.
  const rows = compact ? Math.min(1, Math.floor(height / pitch)) : clamp(Math.floor(height / pitch) - 1, 0, 3);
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

export function scanContains(column: number, columns: number, seconds: number): boolean {
  if (columns < 2) return false;
  const sweep = ((seconds * 0.45) % 1.4) - 0.2;
  return Math.abs(column / (columns - 1) - sweep) < 0.12;
}

function roundMark(path: Path2D, x: number, y: number, r: number): void {
  path.moveTo(x + r, y);
  path.arc(x, y, r, 0, Math.PI * 2);
}

/** Progress condenses out of a drifting field, locks onto square sites, then dissolves on regression. */
export class LatticeProgressField {
  private dots = new DotField(0);
  private siteX = new Float32Array(0);
  private siteY = new Float32Array(0);
  private anchorX = new Float32Array(0);
  private anchorY = new Float32Array(0);
  private column = new Uint16Array(0);
  private built = new Uint8Array(0);
  private locked = new Uint8Array(0);
  private flash = new Float32Array(0);
  private gasPath: Path2D | undefined;
  private gasPathTime = -Infinity;
  private gasHomeTime = -Infinity;
  private converging = false;
  private squares: { solid: Path2D | undefined; flash: Path2D | undefined } | undefined;
  private grid = progressGrid(0, 0, 1);
  private width = 0;
  private height = 0;
  private dpr = 1;
  private displayed = 0;
  private target = 0;
  private scanning = false;
  private clock = 0;
  private complete = false;
  private paused = false;

  constructor(private readonly seed = 1) {}

  get columnCount(): number { return this.grid.columns; }
  get dotCount(): number { return this.dots.count; }
  get targetColumns(): number { return this.scanning ? 0 : filledColumns(this.target, this.columnCount); }
  get solidCount(): number { return this.built.reduce((sum, value) => sum + value, 0); }
  get lockedCount(): number { return this.locked.reduce((sum, value) => sum + value, 0); }

  setTarget(fraction: number): void {
    this.scanning = false;
    this.target = Number.isFinite(fraction) ? clamp(fraction, 0, 1) : 0;
  }

  setScanning(): void {
    this.scanning = true;
    this.target = 0;
  }

  setPaused(paused: boolean): void {
    this.paused = paused;
    if (paused) this.settle();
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
    this.flash = new Float32Array(count);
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
    this.squares = undefined;
    this.gasPathTime = this.gasHomeTime = -Infinity;
    this.converging = false;
    const dots = this.dots;
    this.displayed = this.scanning ? 0 : this.target;
    const filled = filledColumns(this.displayed, this.columnCount);
    for (let index = 0; index < dots.count; index += 1) {
      const solid = this.column[index] < filled;
      this.built[index] = this.locked[index] = Number(solid);
      this.flash[index] = 0;
      dots.setHome(index, solid ? this.siteX[index] : this.anchorX[index],
        solid ? this.siteY[index] : this.anchorY[index], solid ? 1 : GAS_ALPHA);
    }
    dots.snap();
    this.complete = !this.scanning && this.displayed >= 1;
  }

  step(seconds: number): boolean {
    if (this.paused || !this.dotCount) return false;
    const dt = clamp(Number.isFinite(seconds) ? seconds : 0, 0, DOT_FRAME_LIMIT_SECONDS);
    this.clock += dt;
    if (!this.scanning) {
      this.displayed += (this.target - this.displayed) * Math.min(1, dt * EASE_PER_SECOND);
      if (Math.abs(this.target - this.displayed) < 0.0005) this.displayed = this.target;
    }
    const dots = this.dots;
    const filled = filledColumns(this.displayed, this.columnCount);
    let converging = false;
    const refreshGas = this.clock - this.gasHomeTime >= GAS_HOME_INTERVAL;
    if (refreshGas) this.gasHomeTime = this.clock;
    for (let index = 0; index < dots.count; index += 1) {
      const solid = this.scanning ? scanContains(this.column[index], this.columnCount, this.clock) : this.column[index] < filled;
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
          this.squares = undefined;
          this.locked[index] = 1;
          this.flash[index] = 1;
          dots.alpha[index] = 1;
          dots.place(index, this.siteX[index], this.siteY[index]);
        }
        else converging = true;
      } else {
        const dissolving = this.built[index] === 1;
        if (dissolving) {
          this.squares = undefined;
          this.gasPathTime = -Infinity;
          this.built[index] = this.locked[index] = 0;
          this.flash[index] = 0;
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
    const complete = !this.scanning && this.displayed >= 1;
    if (complete && !this.complete) {
      this.squares = undefined;
      for (let index = 0; index < dots.count; index += 1) this.flash[index] = Math.max(this.flash[index], 0.6);
    }
    this.complete = complete;
    this.converging = converging;
    const spring = converging ? LOCK_SPRING : GAS_SPRING;
    dots.stiffness = spring.stiffness;
    dots.damping = spring.damping;
    dots.step(dt, this.locked);
    let glowing = false;
    for (let index = 0; index < dots.count; index += 1) {
      const previous = this.flash[index];
      if (!previous) continue;
      const next = Math.max(0, previous - dt * FLASH_DECAY_PER_SECOND);
      this.flash[index] = next;
      if (previous > FLASH_VISIBLE && next <= FLASH_VISIBLE) this.squares = undefined;
      glowing ||= next > 0;
    }
    return !complete || converging || glowing;
  }

  private squarePaths() {
    if (this.squares) return this.squares;
    const { size } = this.grid;
    let solid: Path2D | undefined, flash: Path2D | undefined;
    for (let index = 0; index < this.dotCount; index += 1) {
      if (!this.locked[index]) continue;
      const path = this.flash[index] > FLASH_VISIBLE ? (flash ??= new Path2D()) : (solid ??= new Path2D());
      path.rect(Math.round(this.siteX[index] * this.dpr - size / 2),
        Math.round(this.siteY[index] * this.dpr - size / 2), size, size);
    }
    return this.squares = { solid, flash };
  }

  draw(context: ProgressContext, palette: ProgressPalette): void {
    context.clearRect(0, 0, this.width, this.height);
    const dots = this.dots;
    const { solid, flash } = this.squarePaths();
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
          condensing ??= new Path2D(solid);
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
    const formed = condensing ?? solid;
    if (formed) {
      context.fillStyle = palette.solid;
      context.fill(formed);
    }
    if (flash) {
      context.fillStyle = palette.flash;
      context.fill(flash);
    }
  }
}
