import { useState } from "react";

/**
 * Keeps a heavy closed dialog unmounted until its first open, then stays mounted
 * across subsequent closes so CSS exit transitions and focus restoration run intact.
 */
export function useEverOpened(open: boolean): boolean {
  const [everOpened, setEverOpened] = useState(open);
  if (open && !everOpened) {
    setEverOpened(true);
  }
  return everOpened;
}
