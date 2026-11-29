export interface SwatchTones {
  highlight: string;
  base: string;
  ground: string;
}

function clampByte(value: number): number {
  return Math.max(0, Math.min(255, Math.round(value)));
}

function parseHex(hex: string): readonly [number, number, number] {
  const clean = /^#[0-9a-f]{6}$/i.test(hex.trim()) ? hex.trim() : "#0078d4";
  return [
    Number.parseInt(clean.slice(1, 3), 16),
    Number.parseInt(clean.slice(3, 5), 16),
    Number.parseInt(clean.slice(5, 7), 16),
  ];
}

function mixToward(rgb: readonly [number, number, number], target: readonly [number, number, number], t: number): string {
  const toHex = (c: number) => clampByte(c).toString(16).padStart(2, "0");
  const r = rgb[0] + (target[0] - rgb[0]) * t;
  const g = rgb[1] + (target[1] - rgb[1]) * t;
  const b = rgb[2] + (target[2] - rgb[2]) * t;
  return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
}

/** Computes 3-tier pigment bands (refraction highlight, base pigment, deep ground) for a traditional swatch. */
export function computeSwatchTones(hex: string, theme: "dark" | "light"): SwatchTones {
  const rgb = parseHex(hex);
  const highlightTarget: readonly [number, number, number] = theme === "light" ? [255, 253, 248] : [245, 244, 240];
  const groundTarget: readonly [number, number, number] = theme === "light" ? [40, 42, 48] : [10, 12, 16];
  return {
    highlight: mixToward(rgb, highlightTarget, theme === "light" ? 0.36 : 0.28),
    base: mixToward(rgb, rgb, 0),
    ground: mixToward(rgb, groundTarget, theme === "light" ? 0.24 : 0.42),
  };
}
