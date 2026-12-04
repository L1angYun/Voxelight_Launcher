import { useState } from "react";
import { cn } from "../../lib/utils";
import "./matrix-digits.css";

const MIN_FLIP_GAP_MS = 125;

/**
 * Throttled 2-step dot-matrix digit transition preserving exact plain textContent.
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
  const [flipState, setFlipState] = useState<{
    text: string;
    lastFlipAt: number;
    flippedSlots: number[];
    gen: number;
  }>({
    text,
    lastFlipAt: 0,
    flippedSlots: [],
    gen: 0,
  });

  if (!animated) {
    return (
      <span className={cn("vx-matrix-digits", className)} data-matrix-animated="false">
        {text}
      </span>
    );
  }

  if (flipState.text !== text) {
    const now = Date.now();
    const canFlip = now - flipState.lastFlipAt >= MIN_FLIP_GAP_MS;
    const prevChars = Array.from(flipState.text);
    const nextChars = Array.from(text);
    const flippedSlots: number[] = [];
    if (canFlip) {
      for (let i = 0; i < nextChars.length; i++) {
        const slot = nextChars.length - 1 - i;
        const ch = nextChars[i];
        const prevIdx = prevChars.length - 1 - slot;
        const prevCh = prevIdx >= 0 ? prevChars[prevIdx] : undefined;
        if (/\d/.test(ch) && ch !== prevCh) flippedSlots.push(slot);
      }
    }
    setFlipState({
      text,
      lastFlipAt: flippedSlots.length > 0 ? now : flipState.lastFlipAt,
      flippedSlots,
      gen: flippedSlots.length > 0 ? flipState.gen + 1 : flipState.gen,
    });
  }

  const chars = Array.from(text);
  const flippedSet = new Set(flipState.flippedSlots);

  return (
    <span className={cn("vx-matrix-digits", className)} data-matrix-animated="true">
      <span className="sr-only">{text}</span>
      {chars.map((char, index) => {
        const slot = chars.length - 1 - index;
        const flipped = flippedSet.has(slot);
        return (
          <span
            key={flipped ? `${slot}-${flipState.gen}` : `s-${slot}`}
            className="vx-matrix-digits__char"
            aria-hidden="true"
            data-char={char}
            data-flipped={flipped ? "true" : undefined}
          />
        );
      })}
    </span>
  );
}
