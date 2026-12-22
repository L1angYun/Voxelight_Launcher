// SPDX-License-Identifier: GPL-3.0-only
import { memo, useId, useMemo } from "react";
import { motion } from "motion/react";
import { MOTION } from "../design/motion";
import "./night-aurora.css";

// A folded sheet of light. Sample its lower edge on the same grid as the
// sky, varying the length and density of the rays along each fold.
function curtain(offset: number) {
  return Array.from({ length: 144 }, (_, i) => {
    const t = i / 144;
    const phase = 10 * t + offset;
    const fold = Math.sin(phase + 1.45 * Math.sin(phase * .73));
    const bottom = 144 + 32 * fold + 14 * Math.cos(phase * 1.8);
    const height = 94 + 26 * Math.sin(phase * 2) + 10 * Math.cos(i * 2.4);
    return <rect key={i} x={i * 10 - 120} y={Math.round(bottom - height)} width="10.2" height={height}
      opacity={(1 - .37 * Math.cos(i * 1.42)) * .64 * Math.sin(Math.PI * t)} />;
  });
}

// Below the world canvas, so the ridges cut the light off at the skyline.
// Only the two whole sheets drift. No per-frame ray updates or second scene.
export const NightAurora = memo(function NightAurora({ intensity }: { intensity: number }) {
  const id = useId();
  const near = useMemo(() => curtain(.5), []);
  const far = useMemo(() => curtain(4.2), []);
  return (
    <motion.div className="vx-night-aurora" aria-hidden="true"
      initial={{ opacity: 0, y: "18%" }}
      animate={{ opacity: intensity, y: "0%" }}
      transition={{ duration: MOTION.world.settleMs / 1000, ease: MOTION.ease }}
      exit={{ opacity: 0, y: "12%", transition: { duration: MOTION.duration.slow, ease: MOTION.easeExit } }}>
      <svg viewBox="0 0 1200 320" preserveAspectRatio="none" width="100%" height="100%">
        <defs>
          <linearGradient id={id + "-veil"} x1="0" x2="0" y1="0" y2="1">
            <stop stopColor="var(--optical-cold)" stopOpacity="0" />
            <stop offset=".48" stopColor="var(--optical-cold)" stopOpacity=".24" />
            <stop offset=".87" stopColor="var(--accent-ink)" stopOpacity=".68" />
            <stop offset="1" stopColor="var(--accent-ink)" stopOpacity="0" />
          </linearGradient>
          <linearGradient id={id + "-trail"}>
            <stop stopColor="color-mix(in oklab, var(--accent-indicator) 32%, var(--text-primary))" />
            <stop offset="1" stopColor="var(--accent-ink)" stopOpacity="0" />
          </linearGradient>
          <radialGradient id={id + "-glow"}>
            <stop stopColor="var(--accent-ink)" />
            <stop offset="1" stopColor="var(--accent-ink)" stopOpacity="0" />
          </radialGradient>
        </defs>
        <g fill={"url(#" + id + "-veil)"}>
          <g className="vx-night-aurora__far">{far}</g>
          <g className="vx-night-aurora__near">{near}</g>
        </g>
        <path className="vx-night-aurora__star" d="M938 6h4v4h-4z M948 2h3v3h-3z M958 -3h3v3h-3z M968 -8h2v2h-2z" fill={"url(#" + id + "-trail)"} />
        <ellipse className="vx-night-aurora__glow" cx="610" cy="192" rx="300" ry="112" fill={"url(#" + id + "-glow)"} />
      </svg>
    </motion.div>
  );
});
