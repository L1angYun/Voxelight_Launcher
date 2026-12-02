export const RIM_COUPLING_INTERVAL_MS = 2000;

function parseHexRgbLocal(hex: string): readonly [number, number, number] | null {
  const match = hex.trim().match(/^#([0-9a-f]{3}|[0-9a-f]{6})$/i);
  if (!match) return null;
  const raw = match[1].length === 3
    ? Array.from(match[1], (ch) => ch + ch).join("")
    : match[1];
  return [
    Number.parseInt(raw.slice(0, 2), 16),
    Number.parseInt(raw.slice(2, 4), 16),
    Number.parseInt(raw.slice(4, 6), 16),
  ];
}

/**
 * Blend the sampled local ambient field color gently toward white for the lens rim glint.
 */
export function computeRimTint(ambientHex: string | null, theme: "dark" | "light"): string | null {
  if (!ambientHex) return null;
  const rgb = parseHexRgbLocal(ambientHex);
  if (!rgb) return null;
  const weight = theme === "light" ? 0.22 : 0.28;
  const whiteWeight = 1 - weight;
  const hex = rgb
    .map((channel) =>
      Math.round(Math.min(255, Math.max(0, channel * weight + 255 * whiteWeight)))
        .toString(16)
        .padStart(2, "0"),
    )
    .join("");
  return `#${hex}`;
}

/**
 * Write --vx-lens-rim-tint exclusively to the nested svg.vx-lens-reflection element,
 * leaving the .vx-glass-surface wrapper style untouched so poseObserver never triggers.
 */
export function syncSurfaceRimTint(surfaceElement: HTMLElement, tint: string | null): void {
  const reflection = surfaceElement.querySelector<SVGSVGElement>("svg.vx-lens-reflection");
  if (!reflection) return;
  if (tint === null) {
    if (reflection.style.getPropertyValue("--vx-lens-rim-tint")) {
      reflection.style.removeProperty("--vx-lens-rim-tint");
    }
    return;
  }
  if (reflection.style.getPropertyValue("--vx-lens-rim-tint") !== tint) {
    reflection.style.setProperty("--vx-lens-rim-tint", tint);
  }
}
