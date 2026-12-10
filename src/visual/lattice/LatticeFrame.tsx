import { useLayoutEffect, useRef, useState } from "react";
import { cn } from "../../lib/utils";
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
  // A solid ring drawn as the frame's outline: the outline offset grows the
  // host's corner radius with it, so the ring stays concentric. The cursor
  // halo owns the only dotted contour; selection and focus never add a second
  // field of dots beside it.
  const shape = selected ? "selected" : focused ? "focus" : hovered ? "hover" : "none";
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
    />
  );
}
