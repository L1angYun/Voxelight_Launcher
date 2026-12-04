import { useLayoutEffect, useRef, useState } from "react";
import { cn } from "../../lib/utils";
import { contourPoints, devicePitch, LATTICE, LATTICE_CONTOUR_OUTSET_PX, snapCenter } from "./grammar";
import { observeLatticeSize } from "./staticMotion";
import "./lattice.css";

export function LatticeFrame({
  hovered = false,
  focused = false,
  selected = false,
  signature = "lattice",
  className,
}: {
  hovered?: boolean;
  focused?: boolean;
  selected?: boolean;
  signature?: string;
  className?: string;
}) {
  const ref = useRef<HTMLSpanElement>(null);
  const [nativeState, setNativeState] = useState({ hovered: false, focused: false });
  const [geometry, setGeometry] = useState<{ width: number; height: number; radius: number; dpr: number }>();
  useLayoutEffect(() => {
    const host = ref.current?.parentElement;
    if (!host?.matches(".vx-install-target__row")) return;
    const sync = () => setNativeState({ hovered: host.matches(":hover"), focused: host.matches(":focus-visible") });
    const enter = () => setNativeState(previous => ({ ...previous, hovered: true }));
    const leave = () => setNativeState(previous => ({ ...previous, hovered: false }));
    host.addEventListener("pointerenter", enter);
    host.addEventListener("pointerleave", leave);
    host.addEventListener("focus", sync);
    host.addEventListener("blur", sync);
    return () => {
      host.removeEventListener("pointerenter", enter);
      host.removeEventListener("pointerleave", leave);
      host.removeEventListener("focus", sync);
      host.removeEventListener("blur", sync);
    };
  }, []);

  hovered ||= nativeState.hovered;
  focused ||= nativeState.focused;
  const visible = selected || focused || hovered;
  useLayoutEffect(() => {
    const host = ref.current?.parentElement;
    if (!visible || !host) return;
    return observeLatticeSize(host, ({ width, height }, dpr) => {
      // Measure from the outer border, matching the canvas even when the card has a 1px border.
      const radius = (parseFloat(getComputedStyle(host).borderTopLeftRadius) || 0) + LATTICE_CONTOUR_OUTSET_PX;
      setGeometry(previous => previous?.width === width && previous.height === height &&
        previous.dpr === dpr && previous.radius === radius ? previous : { width, height, radius, dpr });
    });
  }, [visible]);

  const shape = selected ? "selected" : focused ? "focus" : hovered ? "hover" : "none";
  const outset = LATTICE_CONTOUR_OUTSET_PX * 2;
  const width = (geometry?.width ?? 0) + outset;
  const height = (geometry?.height ?? 0) + outset;
  const dpr = geometry?.dpr ?? 1;
  const size = devicePitch(LATTICE.dot, dpr);
  const points = visible && geometry && geometry.width > 0 && geometry.height > 0
    ? contourPoints(width, height, geometry.radius, LATTICE.fine, signature) : [];
  return (
    <span ref={ref}
      className={cn("vx-lattice-frame", `vx-lattice-frame--${shape}`, className)}
      data-state={shape}
      data-hovered={hovered}
      data-focused={focused}
      data-selected={selected}
      data-signature={signature}
      data-static="true"
      data-priority={shape}
      data-visual-owner="lattice"
      aria-hidden="true"
    >
      {points.length > 0 && (
        <svg className="vx-lattice-frame__contour" viewBox={`0 0 ${width} ${height}`} shapeRendering="crispEdges">
          {points.map(({ x, y }, i) => <rect key={i}
            x={snapCenter(x, Math.round(size * dpr), dpr) - size / 2}
            y={snapCenter(y, Math.round(size * dpr), dpr) - size / 2}
            width={size} height={size} />)}
        </svg>
      )}
    </span>
  );
}
