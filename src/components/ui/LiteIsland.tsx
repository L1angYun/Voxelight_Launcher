// SPDX-License-Identifier: GPL-3.0-only
import "./lite-island.css";

const ROWS = 5, COLUMNS = 10, HALF_W = 15, HALF_H = 5.5;
const CENTER_X = 170, CENTER_Y = 60, TONES = 5;

interface IslandRow { row: number; sides: string; edges: string; tops: string[] }

/** Back to front, one set of paths per row: tiles of one row never overlap. */
const ISLAND: IslandRow[] = Array.from({ length: ROWS * 2 + 1 }, (_, index) => {
  const row = index - ROWS;
  const result: IslandRow = { row, sides: "", edges: "", tops: Array<string>(TONES).fill("") };
  for (let col = -COLUMNS; col <= COLUMNS; col += 1) {
    if ((col + row) % 2 !== 0) continue;
    const distance = (col / 9) ** 2 + (row / 5.8) ** 2;
    if (distance > 1.03) continue;
    // Fixed numbers from the tile's place, so the ground is the same every time.
    const seed = Math.abs(col * row * 3 + row * 37 + col * 19 + 51);
    const x = CENTER_X + col * HALF_W;
    const y = CENTER_Y + row * HALF_H + (distance > .64 ? seed % 4 * 2 : 0);
    const depth = 10 + seed % 6 * 3;
    const tone = distance > .66 ? 2 + seed % 2 : seed % TONES;
    result.sides += `M${x - HALF_W} ${y}v${depth}l${HALF_W} ${HALF_H} ${HALF_W} ${-HALF_H}v${-depth}Z`;
    result.edges += `M${x - HALF_W} ${y}v${depth}l${HALF_W} ${HALF_H}v${-depth}Z`;
    result.tops[tone] += `M${x} ${y - HALF_H}l${HALF_W} ${HALF_H} ${-HALF_W} ${HALF_H} ${-HALF_W} ${-HALF_H}Z`;
  }
  return result;
});

/** The ground under the character when the live world, and its island, is off. */
export function LiteIsland() {
  return (
    <svg className="vx-lite-island" viewBox="0 0 340 128" aria-hidden="true" focusable="false">
      <radialGradient id="vx-lite-island-shadow">
        <stop className="vx-lite-island-shadow" />
        <stop className="vx-lite-island-shadow" offset="1" stopOpacity="0" />
      </radialGradient>
      {ISLAND.map(({ row, sides, edges, tops }) => (
        <g key={row}>
          <path className="vx-lite-island-side" d={sides} />
          <path className="vx-lite-island-edge" d={edges} />
          {tops.map((d, tone) => d ? <path key={tone} className="vx-lite-island-top" data-tone={tone} d={d} /> : null)}
        </g>
      ))}
      <ellipse cx={CENTER_X} cy={CENTER_Y + 1} rx="75" ry="17" fill="url(#vx-lite-island-shadow)" />
    </svg>
  );
}
