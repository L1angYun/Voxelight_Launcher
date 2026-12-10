export const LATTICE = { macro: 22, card: 8, fine: 6, dot: 2 } as const;
export const LATTICE_POINT_BUDGET = 64;
export const LATTICE_CONTOUR_OUTSET_PX = 3;

/**
 * Doto cell geometry in CSS px for the two matrix readouts. `pitch` is the
 * block grid; `dot` is its 1x reference size, while the renderer keeps exactly
 * one device pixel of gap at every DPR (dotDp = pitchDp - 1). The regular pair
 * mirrors --matrix-pitch / --matrix-dot in tokens.css; the large pair is
 * declared with the component in matrix-digits.css (tokens.css is frozen this
 * round) as one pixel more in pitch and dot. focusAndSeedTokens.test.ts keeps
 * every value below and both CSS pairs in step.
 */
export const MATRIX_READOUT = {
  md: { pitch: 3, dot: 2 },
  lg: { pitch: 4, dot: 3 },
} as const;

export type MatrixReadoutSize = keyof typeof MATRIX_READOUT;

export function devicePitch(css: number, dpr: number): number {
  return Math.round(css * dpr) / dpr;
}

/** Size is in device pixels, while coordinates are in CSS pixels. */
export function snapCenter(value: number, sizeDp: number, dpr: number): number {
  const offset = (sizeDp % 2) / 2;
  return (Math.round(value * dpr - offset) + offset) / dpr;
}

type SquareContext = Pick<CanvasRenderingContext2D, "fillStyle" | "fill">;

/** Give each color one fill. The canvas uses unscaled device-pixel coordinates. */
export function paintSquares(
  ctx: SquareContext,
  xs: ArrayLike<number>,
  ys: ArrayLike<number>,
  count: number,
  sizeDp: number,
  colour: string,
): void {
  if (!count) return;
  const bucket = new Path2D();
  const half = sizeDp / 2;
  for (let i = 0; i < count; i += 1) {
    bucket.rect(xs[i] - half, ys[i] - half, sizeDp, sizeDp);
  }
  ctx.fillStyle = colour;
  ctx.fill(bucket);
}

function contourPhase(signature: string): number {
  let hash = 2166136261;
  for (let i = 0; i < signature.length; i += 1) {
    hash = Math.imul(hash ^ signature.charCodeAt(i), 16777619);
  }
  return (hash >>> 0) / 4294967296;
}

/** Equal arc-length samples. Long outlines spread the bounded budget over the whole perimeter. */
export function contourPoints(width: number, height: number, radius: number, pitch: number, signature = "") {
  if (!(width > 0 && height > 0 && pitch > 0) || !Number.isFinite(width + height + pitch)) return [];
  const r = Math.max(0, Math.min(radius, width / 2, height / 2));
  const horizontal = width - 2 * r;
  const vertical = height - 2 * r;
  const quarter = Math.PI * r / 2;
  const lengths = [horizontal, quarter, vertical, quarter, horizontal, quarter, vertical, quarter];
  const perimeter = 2 * (horizontal + vertical) + 4 * quarter;
  const count = Math.max(12, Math.min(LATTICE_POINT_BUDGET, Math.round(perimeter / pitch)));
  const step = perimeter / count;
  const phase = signature ? contourPhase(signature) : 0.5;
  let segment = 0;
  let start = 0;
  return Array.from({ length: count }, (_, index) => {
    const distance = (index + phase) * step;
    while (distance >= start + lengths[segment] && segment < lengths.length - 1) {
      start += lengths[segment];
      segment += 1;
    }
    const offset = distance - start;
    if (segment === 0) return { x: r + offset, y: 0 };
    if (segment === 2) return { x: width, y: r + offset };
    if (segment === 4) return { x: width - r - offset, y: height };
    if (segment === 6) return { x: 0, y: height - r - offset };
    const corner = (segment - 1) / 2;
    const angle = (corner - 1) * Math.PI / 2 + offset / r;
    const cx = corner < 2 ? width - r : r;
    const cy = corner === 0 || corner === 3 ? r : height - r;
    return { x: cx + Math.cos(angle) * r, y: cy + Math.sin(angle) * r };
  });
}

/**
 * Four corner brackets on the same rounded outline, like a camera's focus
 * marks. Each bracket is centred on its corner and reaches a short way along
 * both sides, so a control is framed at its corners and never by one dotted
 * line all the way round (owner: a single dashed line is not the lattice).
 */
export function bracketPoints(width: number, height: number, radius: number, pitch: number) {
  if (!(width > 0 && height > 0 && pitch > 0) || !Number.isFinite(width + height + pitch)) return [];
  const r = Math.max(0, Math.min(radius, width / 2, height / 2));
  const horizontal = width - 2 * r;
  const vertical = height - 2 * r;
  const quarter = Math.PI * r / 2;
  const lengths = [horizontal, quarter, vertical, quarter, horizontal, quarter, vertical, quarter];
  const perimeter = 2 * (horizontal + vertical) + 4 * quarter;
  const reach = Math.min(Math.max(2 * pitch, Math.min(width, height) * 0.18), 4 * pitch, perimeter / 4 * 0.3);
  const perBracket = Math.max(3, Math.round(2 * reach / pitch) + 1);
  const at = (distance: number) => {
    let d = ((distance % perimeter) + perimeter) % perimeter;
    let segment = 0;
    while (segment < lengths.length - 1 && d >= lengths[segment]) { d -= lengths[segment]; segment += 1; }
    if (segment === 0) return { x: r + d, y: 0 };
    if (segment === 2) return { x: width, y: r + d };
    if (segment === 4) return { x: width - r - d, y: height };
    if (segment === 6) return { x: 0, y: height - r - d };
    const corner = (segment - 1) / 2;
    if (r === 0) return { x: corner < 2 ? width : 0, y: corner === 0 || corner === 3 ? 0 : height };
    const angle = (corner - 1) * Math.PI / 2 + d / r;
    const cx = corner < 2 ? width - r : r;
    const cy = corner === 0 || corner === 3 ? r : height - r;
    return { x: cx + Math.cos(angle) * r, y: cy + Math.sin(angle) * r };
  };
  // Corner k's centre: the middle of its arc (or the sharp corner itself).
  const centres = [0, 1, 2, 3].map(k => {
    let start = 0;
    for (let i = 0; i < 2 * k + 1; i += 1) start += lengths[i];
    return start + quarter / 2;
  });
  // The first bracket starts at the top-left corner, as the outline itself does.
  const order = [3, 0, 1, 2];
  return order.flatMap(k => Array.from({ length: perBracket }, (_, i) =>
    at(centres[k] - reach + (2 * reach * i) / (perBracket - 1))));
}
