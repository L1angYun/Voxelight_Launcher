import { useEffect, useState } from "react";

export type QuietMode = "none" | "unfocused" | "running";

/**
 * Derive ambient quiet state from running game status, window focus, and document visibility.
 * Starts focused on mount so headless renders without window focus remain full strength until blurred.
 */
export function useWindowQuiet(gameRunning: boolean): QuietMode {
  const [unfocused, setUnfocused] = useState(false);
  const [hidden, setHidden] = useState(() =>
    typeof document !== "undefined" ? document.hidden : false,
  );

  useEffect(() => {
    const onBlur = () => setUnfocused(true);
    const onFocus = () => setUnfocused(false);
    const onVisibility = () => {
      setHidden(document.hidden);
      if (!document.hidden) setUnfocused(false);
    };

    window.addEventListener("blur", onBlur);
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, []);

  if (gameRunning) return "running";
  if (unfocused || hidden) return "unfocused";
  return "none";
}
