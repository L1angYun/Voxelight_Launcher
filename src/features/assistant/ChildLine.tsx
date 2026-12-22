// SPDX-License-Identifier: GPL-3.0-only
import { useEffect, useState } from "react";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";

/** What a sub-agent does right now. One line dissolves into the next, and the last one fades out. */
export function ChildLine({ text }: { text: string | null }) {
  const { tier } = useMotionTier();
  const [lines, setLines] = useState<{ now: string | null; old: string | null; key: number }>({ now: text, old: null, key: 0 });
  if (lines.now !== text) setLines({ now: text, old: tier === "none" ? null : lines.now, key: lines.key + 1 });
  useEffect(() => {
    if (lines.old === null) return;
    const timer = window.setTimeout(() => setLines((shown) => ({ ...shown, old: null })), MOTION.glide.outMs);
    return () => window.clearTimeout(timer);
  }, [lines.key, lines.old]);
  if (lines.now === null && lines.old === null) return null;
  return (
    <span className="vx-assistant-thinking__lines">
      {lines.old === null ? null
        : <span key={lines.key - 1} className="vx-assistant-thinking__child" data-leaving="" aria-hidden="true">{lines.old}</span>}
      {lines.now === null ? null
        : <span key={lines.key} className="vx-assistant-thinking__child">{lines.now}</span>}
    </span>
  );
}
