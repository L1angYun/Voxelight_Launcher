import { useEffect, type Ref } from "react";
import "./scenic-overlay.css";

/**
 * Full-viewport dismiss layer rendered when Scenic idle mode hides the UI chrome
 * so Escape, Space, Enter, or any pointer click returns immediately.
 */
export function ScenicOverlay({
  active,
  exitLabel,
  exitRef,
  onExit,
}: {
  active: boolean;
  exitLabel: string;
  exitRef?: Ref<HTMLButtonElement>;
  onExit: () => void;
}) {
  useEffect(() => {
    if (!active) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat || event.isComposing) return;
      if (event.target instanceof Element && event.target.closest('dialog, input, textarea, select, [contenteditable]')) return;
      if (event.key === "Escape" || event.key === " " || event.key === "Enter") {
        event.preventDefault();
        onExit();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [active, onExit]);

  if (!active) return null;

  return (
    <div className="vx-scenic-overlay" onClick={onExit}>
      <button
        ref={exitRef}
        type="button"
        className="vx-scenic-overlay__exit"
        onClick={(event) => {
          event.stopPropagation();
          onExit();
        }}
      >
        {exitLabel}
      </button>
    </div>
  );
}
