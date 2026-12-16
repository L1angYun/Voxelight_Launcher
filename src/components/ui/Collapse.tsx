import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { SizeGlide } from "./SizeGlide";

/**
 * A part of a panel that only some choices or states have: an error, a status
 * line, a row a setting brings. In the Full tier it glides open and shut, so
 * what stands below moves instead of jumping, and its content fades in and out
 * inside the glide; Lite only fades it in. It keeps its last content while it
 * closes, so a host may drop the content together with `open`.
 *
 * In a column flex parent the gap before it opens and closes with it: closed,
 * it takes no room at all. A grid parent keeps the gap it gives every child.
 */
export function Collapse({ open, children, className }: { open: boolean; children: ReactNode; className?: string }) {
  const outer = useRef<HTMLDivElement>(null);
  const [gap, setGap] = useState(0);
  useLayoutEffect(() => {
    const parent = outer.current?.parentElement;
    if (!parent) return;
    const style = getComputedStyle(parent);
    const column = style.display.includes("flex") && style.flexDirection.startsWith("column");
    const value = column ? Number.parseFloat(style.rowGap) : 0;
    setGap(Number.isFinite(value) && value > 0 ? value : 0);
  }, []);
  return (
    <SizeGlide ref={outer} className={className ? `vx-collapse ${className}` : "vx-collapse"} swapKey={open ? "open" : "closed"}
      style={gap ? { marginBlockStart: -gap } : undefined}>
      {open ? <div className="vx-collapse__body" style={gap ? { paddingBlockStart: gap } : undefined}>{children}</div> : null}
    </SizeGlide>
  );
}
