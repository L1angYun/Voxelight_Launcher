// SPDX-License-Identifier: GPL-3.0-only
import type { CSSProperties } from "react";
import type { LoaderFamily } from "../lib/instanceLoader";

export type InstanceIconFamily = Exclude<LoaderFamily, "unknown"> | "other";

// A default icon is a window into the world's ink layer with the lattice
// showing through it as small square dots. The loader's mark is a 5×5 glyph
// of lit cells inside a ring of unlit dots: "#" is lit, "+" is lit in the
// second tone and "." stays an unlit lattice dot. The key light comes from above, so each row steps from
// the warm top tone to the cold bottom tone.
export const GLYPHS: Record<InstanceIconFamily, readonly string[]> = {
  // A grass block: the lit top, its edge and the soil below.
  vanilla: ["#####", "#+#+#", "+++++", "+++++", "+++++"],
  // A plain weave.
  fabric: ["#.#.#", ".#.#.", "#.#.#", ".#.#.", "#.#.#"],
  // An anvil: the face with its horn, the waist and the foot.
  forge: ["#####", ".####", "..#..", ".###.", "#####"],
  // A fox head with its eyes in the second tone.
  neoforge: ["#...#", "#####", "#+#+#", ".###.", "..#.."],
  // Four patches sewn together.
  quilt: ["##.++", "##.++", ".....", "++.##", "++.##"],
  // A lens.
  optifine: [".###.", "#...#", "#.#.#", "#...#", ".###."],
  // One voxel for anything else.
  other: [".....", ".###.", ".###.", ".###.", "....."],
};

const SIZE = 48;
const PITCH = 6;
const CELL = 5;
const ORIGIN = 3;
const DOT = 2;

type Cell = { tone: "a" | "b"; row: number; d: string };

function drawGlyph(rows: readonly string[]) {
  const cells = new Map<string, Cell>();
  const dots: Array<{ x: number; y: number }> = [];
  // The glyph sits in the middle of a 7×7 lattice; its outer ring is unlit.
  const lattice = [".......", ...rows.map(row => `.${row}.`), "......."];
  for (const [y, row] of lattice.entries()) {
    for (const [x, mark] of [...row].entries()) {
      const left = ORIGIN + x * PITCH;
      const top = ORIGIN + y * PITCH;
      if (mark === ".") {
        dots.push({ x: left + (CELL - DOT) / 2, y: top + (CELL - DOT) / 2 });
        continue;
      }
      const tone = mark === "+" ? "b" : "a";
      const key = `${tone}${y}`;
      const cell = cells.get(key) ?? { tone, row: y - 1, d: "" };
      cell.d += `M${left} ${top}h${CELL}v${CELL}h-${CELL}z`;
      cells.set(key, cell);
    }
  }
  return { cells: [...cells.values()], dots };
}

const DRAWN = Object.fromEntries(
  Object.entries(GLYPHS).map(([family, rows]) => [family, drawGlyph(rows)]),
) as Record<InstanceIconFamily, ReturnType<typeof drawGlyph>>;

export function InstanceIconTile({ family }: { family: InstanceIconFamily }) {
  const { cells, dots } = DRAWN[family];
  return (
    <svg
      className="vx-instance-icon-tile"
      data-family={family}
      viewBox={`0 0 ${SIZE} ${SIZE}`}
      aria-hidden="true"
      focusable="false"
    >
      <rect className="vx-instance-icon-tile__well" width={SIZE} height={SIZE} rx="6" />
      <rect className="vx-instance-icon-tile__rim" x=".5" y=".5" width={SIZE - 1} height={SIZE - 1} rx="5.5" />
      <g className="vx-instance-icon-tile__glyph">
        {dots.map(({ x, y }) => (
          <rect key={`${x},${y}`} className="vx-instance-icon-tile__dot" x={x} y={y} width={DOT} height={DOT} />
        ))}
        {cells.map(({ tone, row, d }) => (
          <path
            key={`${tone}${row}`}
            className="vx-instance-icon-tile__cell"
            data-tone={tone}
            style={{ "--vx-glyph-row": row } as CSSProperties}
            d={d}
          />
        ))}
      </g>
    </svg>
  );
}
