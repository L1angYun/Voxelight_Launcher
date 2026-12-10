// SPDX-License-Identifier: GPL-3.0-only
import type { CSSProperties, InputHTMLAttributes } from "react";
import { cn } from "../../lib/utils";
import "./range.css";

type RangeProps = Omit<InputHTMLAttributes<HTMLInputElement>, "type" | "value" | "min" | "max"> & {
  value: number;
  min: number;
  max: number;
};

/**
 * A glass range: a recessed groove whose accent fill rises toward the value
 * and glows under a glass bead thumb. The native input stays on top for
 * pointer, keyboard and assistive tech; the ratio only positions the fill.
 */
export function Range({ value, min, max, className, ...props }: RangeProps) {
  const ratio = max > min ? Math.min(1, Math.max(0, (value - min) / (max - min))) : 0;
  return (
    <span
      className={cn("vx-range", className)}
      data-disabled={props.disabled ? "true" : undefined}
      style={{ "--vx-range-ratio": ratio.toFixed(4) } as CSSProperties}
    >
      <span className="vx-range__track" aria-hidden="true" />
      <input type="range" value={value} min={min} max={max} {...props} />
    </span>
  );
}
