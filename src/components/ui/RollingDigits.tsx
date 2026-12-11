import { useEffect, useRef, useState } from "react";
import { cn } from "../../lib/utils";
import "./rolling-digits.css";

/** Never restart the same digit faster than this; a busy task reports every 200 ms. */
const MIN_ROLL_GAP_MS = 125;

interface RollState {
  /** Slots counted from the right edge, so units stay on the units digit. */
  slots: readonly number[];
  /** Changes only when a roll really starts; it restarts the CSS animation. */
  generation: number;
}

const IDLE_ROLL: RollState = { slots: [], generation: 0 };

function isDigit(char: string) {
  return /\p{Nd}/u.test(char);
}

/** Digits and the marks that sit between them keep the figure size; the rest is the unit. */
function isFigure(char: string) {
  return isDigit(char) || /[.,\u066b\u066c\s\u00a0\u202f]/u.test(char);
}

function changedDigitSlots(previous: string, next: string): number[] {
  const before = Array.from(previous);
  const after = Array.from(next);
  const slots: number[] = [];
  for (let index = 0; index < after.length; index++) {
    if (!isDigit(after[index])) continue;
    const slot = after.length - 1 - index;
    if (after[index] !== before[before.length - 1 - slot]) slots.push(slot);
  }
  return slots;
}

/**
 * A large figure in the UI face with tabular digits. A digit that changes rolls
 * up into place; signs such as % are set smaller as the unit. Assistive tech
 * reads one atomic sr-only string, and the drawn characters are hidden from it.
 */
export function RollingDigits({
  text,
  animated = true,
  className,
}: {
  text: string;
  animated?: boolean;
  className?: string;
}) {
  const [roll, setRoll] = useState<RollState>(IDLE_ROLL);
  const previousText = useRef(text);
  const lastRollAt = useRef(0);
  const generation = useRef(0);

  useEffect(() => {
    if (!animated) {
      previousText.current = text;
      setRoll(current => (current.slots.length || current.generation ? IDLE_ROLL : current));
      return;
    }
    const previous = previousText.current;
    if (previous === text) return;
    previousText.current = text;
    const now = Date.now();
    const slots = now - lastRollAt.current < MIN_ROLL_GAP_MS ? [] : changedDigitSlots(previous, text);
    if (!slots.length) {
      // Too soon or nothing numeric changed: show the value, start no second roll.
      setRoll(current => (current.slots.length ? { slots: [], generation: current.generation } : current));
      return;
    }
    lastRollAt.current = now;
    generation.current += 1;
    setRoll({ slots, generation: generation.current });
  }, [animated, text]);

  const chars = Array.from(text);
  // `animated` can turn false when a task pauses; never keep a stale roll for
  // the one frame before the effect clears it.
  const rolling = new Set(animated ? roll.slots : []);

  return (
    <span className={cn("vx-rolling-digits", className)} data-animated={animated ? "true" : "false"}>
      <span className="sr-only">{text}</span>
      <span className="vx-rolling-digits__visual" aria-hidden="true">
        {chars.map((char, index) => {
          const slot = chars.length - 1 - index;
          const rolled = rolling.has(slot);
          return (
            <span
              key={rolled ? `${slot}-${roll.generation}` : `slot-${slot}`}
              className="vx-rolling-digits__char"
              data-unit={isFigure(char) ? undefined : "true"}
              data-rolled={rolled ? "true" : undefined}
            >
              {char}
            </span>
          );
        })}
      </span>
    </span>
  );
}
