import { useEffect } from "react";
import "./scenic-overlay.css";

/**
 * Full-viewport dismiss layer rendered when Scenic idle mode hides the UI chrome
 * so Escape, Space, Enter, or any pointer click returns immediately.
 */
export function ScenicOverlay({
  active,
  exitLabel,
  onExit,
}: {
  active: boolean;
  exitLabel: string;
  onExit: () => void;
}) {
  useEffect(() => {
    if (!active) return;
    const onKeyDown = (event: KeyboardEvent) => {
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
