import { useEffect, useRef, useState } from "react";
import { cn } from "../../lib/utils";
import {
  DOTO_ADVANCE_CELLS,
  DOTO_GLYPHS,
  DOTO_GRID_HEIGHT,
  type DotoCell,
} from "../../visual/lattice/dotoCells";
import {
  devicePitch,
  MATRIX_READOUT,
  snapCenter,
  type MatrixReadoutSize,
} from "../../visual/lattice/grammar";
import "./matrix-digits.css";

/** FX8: never flip the same slot faster than this (the spec caps reads at 8 Hz). */
const MIN_FLIP_GAP_MS = 125;

type GlyphTable = Readonly<Record<string, DotoGlyph>>;
type DotoGlyph = readonly DotoCell[];

const GLYPHS = DOTO_GLYPHS as GlyphTable;

function glyphCells(char: string): DotoGlyph | undefined {
  return Object.hasOwn(GLYPHS, char) ? GLYPHS[char] : undefined;
}

function readDevicePixelRatio(): number {
  return typeof window === "undefined" ? 1 : window.devicePixelRatio || 1;
}

function useDevicePixelRatio(): number {
  const [dpr, setDpr] = useState(readDevicePixelRatio);
  useEffect(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return;
    let media: MediaQueryList | undefined;
    const update = () => {
      media?.removeEventListener?.("change", update);
      media?.removeListener?.(update);
      const next = readDevicePixelRatio();
      setDpr(current => (current === next ? current : next));
      media = window.matchMedia(`(resolution: ${next}dppx)`);
      media.addEventListener?.("change", update);
      media.addListener?.(update);
    };
    update();
    return () => {
      media?.removeEventListener?.("change", update);
      media?.removeListener?.(update);
    };
  }, []);
  return dpr;
}

interface FlipState {
  /** Slots counted from the right edge, so units stay on the units digit. */
  slots: readonly number[];
  /** Changes only when a flip really starts; it restarts the CSS animation. */
  generation: number;
}

const IDLE_FLIP: FlipState = { slots: [], generation: 0 };

function changedNumericSlots(previous: string, next: string): number[] {
  const before = Array.from(previous);
  const after = Array.from(next);
  const slots: number[] = [];
  for (let index = 0; index < after.length; index++) {
    if (!/\d/.test(after[index])) continue;
    const slot = after.length - 1 - index;
    if (after[index] !== before[before.length - 1 - slot]) slots.push(slot);
  }
  return slots;
}

function matrixGeometry(dpr: number, size: MatrixReadoutSize) {
  const pitch = devicePitch(MATRIX_READOUT[size].pitch, dpr);
  const pitchDp = Math.max(1, Math.round(pitch * dpr));
  // One device pixel of gap per cell at every DPR, as reviewed: 1 -> 2/1,
  // 1.25 -> 3/1, 1.5 -> 4/1, 2 -> 5/1 (dot/gap in dp) for the regular grid.
  const dotDp = Math.max(1, pitchDp - 1);
  return { pitch, dotDp, dot: dotDp / dpr };
}

/** One Doto glyph on its own inline SVG, with cells snapped to device pixels. */
function MatrixGlyph({ cells, dpr, size }: { cells: DotoGlyph; dpr: number; size: MatrixReadoutSize }) {
  const { pitch, dotDp, dot } = matrixGeometry(dpr, size);
  const width = DOTO_ADVANCE_CELLS * pitch;
  const height = DOTO_GRID_HEIGHT * pitch;
  return (
    <svg
      className="vx-matrix-digits__glyph"
      width={width}
      height={height}
      viewBox={`0 0 ${width} ${height}`}
      shapeRendering="crispEdges"
      focusable="false"
      aria-hidden="true"
      data-cells={cells.length}
    >
      {cells.map(([column, row]) => {
        // snapCenter hands back the centre of a device-pixel square; a 2 dp dot
        // lands on pixel boundaries, a 3 dp dot on half pixels, both crisp.
        const x = snapCenter((column + 0.5) * pitch, dotDp, dpr) - dot / 2;
        const y = snapCenter((row + 0.5) * pitch, dotDp, dpr) - dot / 2;
        return (
          <rect
            key={`${column}-${row}`}
            x={x}
            y={y}
            width={dot}
            height={dot}
            fill="currentColor"
          />
        );
      })}
    </svg>
  );
}

/**
 * FX8 dot-matrix readout drawn from Doto's own cell grid (DL-09 #1-2).
 *
 * The accessible tree gets one atomic `sr-only` node with the whole value, so
 * NVDA/VoiceOver say "53%" instead of character by character. The per-glyph
 * SVGs are decorative and live inside an `aria-hidden` wrapper. The real text
 * stays in the DOM, and the flip animation still runs per changed digit only.
 */
export function MatrixDigits({
  text,
  animated = true,
  size = "md",
  className,
}: {
  text: string;
  animated?: boolean;
  /** `lg` is the 32px downloads readout; `md` is the regular 24px figure. */
  size?: MatrixReadoutSize;
  className?: string;
}) {
  const [flip, setFlip] = useState<FlipState>(IDLE_FLIP);
  const previousText = useRef(text);
  const lastFlipAt = useRef(0);
  const generation = useRef(0);
  const dpr = useDevicePixelRatio();

  useEffect(() => {
    if (!animated) {
      previousText.current = text;
      setFlip(current => (current.slots.length || current.generation ? IDLE_FLIP : current));
      return;
    }
    const previous = previousText.current;
    if (previous === text) return;
    previousText.current = text;
    const now = Date.now();
    if (now - lastFlipAt.current < MIN_FLIP_GAP_MS) {
      // Too soon: keep the new value on screen but do not start a second flip.
      setFlip(current => (current.slots.length ? { slots: [], generation: current.generation } : current));
      return;
    }
    const slots = changedNumericSlots(previous, text);
    if (!slots.length) {
      setFlip(current => (current.slots.length ? { slots: [], generation: current.generation } : current));
      return;
    }
    lastFlipAt.current = now;
    generation.current += 1;
    setFlip({ slots, generation: generation.current });
  }, [animated, text]);

  const chars = Array.from(text);
  const supported = chars.every(char => glyphCells(char) !== undefined);
  // `animated` can turn false when a task pauses; never keep a stale flip for
  // the one frame before the effect clears it.
  const flipped = new Set(animated ? flip.slots : []);

  return (
    <span
      className={cn("vx-matrix-digits", className)}
      data-size={size}
      data-matrix={supported ? "true" : "false"}
      data-matrix-animated={animated && supported ? "true" : "false"}
    >
      <span className="sr-only">{text}</span>
      <span className="vx-matrix-digits__visual" aria-hidden="true">
        {supported ? chars.map((char, index) => {
          const slot = chars.length - 1 - index;
          const isFlipped = flipped.has(slot);
          return (
            <span
              key={isFlipped ? `${slot}-${flip.generation}` : `slot-${slot}`}
              className="vx-matrix-digits__char"
              data-glyph={char}
              data-flipped={isFlipped ? "true" : undefined}
            >
              <MatrixGlyph cells={glyphCells(char) ?? []} dpr={dpr} size={size} />
            </span>
          );
        }) : <span className="vx-matrix-digits__fallback">{text}</span>}
      </span>
    </span>
  );
}
