import { DEFAULT_ACCENT } from "./accent";
import { ACCENT_PRESETS } from "./accentPresets";
import { AMBIENT_PRESETS, type AmbientPalette } from "./ambientPresets";
import { clampUnit, hexToOklch, normalizeHex, oklchToGamutHex } from "./oklch";

const CHROMATIC_HUE_OFFSETS = [-26, 30, 158, 70] as const;
const NEUTRAL_HUE_OFFSETS = [0, 36, 195, -32] as const;

const THEME_CURVES = {
  dark: {
    l: [0.64, 0.56, 0.50, 0.54],
    cMult: [1.05, 0.92, 0.65, 0.75],
    cMin: [0.05, 0.045, 0.04, 0.04],
    cMax: [0.15, 0.13, 0.10, 0.11],
  },
  light: {
    l: [0.80, 0.75, 0.72, 0.77],
    cMult: [0.75, 0.65, 0.50, 0.55],
    cMin: [0.04, 0.035, 0.03, 0.03],
    cMax: [0.10, 0.09, 0.07, 0.08],
  },
} as const;

/**
 * Derive a 4-stop ambient light-field palette from an accent color and theme.
 */
export function deriveAmbientPalette(accentHex: string, theme: "dark" | "light"): AmbientPalette {
  const normalized = normalizeHex(accentHex);
  const { c, h } = hexToOklch(normalized);
  const hueOffsets = c >= 0.05 ? CHROMATIC_HUE_OFFSETS : NEUTRAL_HUE_OFFSETS;
  const baseC = Math.max(c, 0.045);
  const curve = THEME_CURVES[theme];

  const colors = hueOffsets.map((offset, index) => {
    const targetC = clampUnit(baseC * curve.cMult[index], curve.cMin[index], curve.cMax[index]);
    return oklchToGamutHex(curve.l[index], targetC, h + offset);
  });

  return [colors[0], colors[1], colors[2], colors[3]];
}

/**
 * Resolve the ambient palette from a preset match (when accentSource is "custom")
 * or dynamically from the active accent color.
 */
export function resolveAmbientPalette(options: {
  accentSource?: string | null;
  accentColor?: string | null;
  theme?: "dark" | "light" | null;
}): AmbientPalette {
  const theme = options.theme === "light" ? "light" : "dark";
  if (options.accentSource === "custom") {
    const normalized = normalizeHex(options.accentColor);
    const preset = ACCENT_PRESETS.find((item) => item.hex.toLowerCase() === normalized);
    if (preset && AMBIENT_PRESETS[preset.id]) {
      return AMBIENT_PRESETS[preset.id][theme];
    }
  }
  return deriveAmbientPalette(options.accentColor ?? DEFAULT_ACCENT, theme);
}
