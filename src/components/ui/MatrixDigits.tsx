import { useEffect, useRef, useState } from "react";
import { cn } from "../../lib/utils";
import "./matrix-digits.css";

/** FX8: never flip the same slot faster than this (the spec caps reads at 8 Hz). */
const MIN_FLIP_GAP_MS = 125;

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

/**
 * FX8 dot-matrix readout.
 *
 * The accessible tree gets one atomic `sr-only` node with the whole value, so
 * NVDA/VoiceOver say "53%" instead of character by character. The per-digit
 * spans are decorative and live inside an `aria-hidden` wrapper. All clock
 * reads and state writes happen in an effect, never during render.
 */
export function MatrixDigits({
  text,
  animated = true,
  className,
}: {
  text: string;
  animated?: boolean;
  className?: string;
}) {
  const [flip, setFlip] = useState<FlipState>(IDLE_FLIP);
  const previousText = useRef(text);
  const lastFlipAt = useRef(0);
  const generation = useRef(0);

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

  if (!animated) {
    // Lite, reduced motion and high contrast keep one plain, atomic text node.
    return (
      <span className={cn("vx-matrix-digits", className)} data-matrix-animated="false">
        {text}
      </span>
    );
  }

  const chars = Array.from(text);
  const flipped = new Set(flip.slots);

  return (
    <span className={cn("vx-matrix-digits", className)} data-matrix-animated="true">
      <span className="sr-only">{text}</span>
      <span className="vx-matrix-digits__visual" aria-hidden="true">
        {chars.map((char, index) => {
          const slot = chars.length - 1 - index;
          const isFlipped = flipped.has(slot);
          return (
            <span
              key={isFlipped ? `${slot}-${flip.generation}` : `slot-${slot}`}
              className="vx-matrix-digits__char"
              data-flipped={isFlipped ? "true" : undefined}
            >
              {char}
            </span>
          );
        })}
      </span>
    </span>
  );
}
