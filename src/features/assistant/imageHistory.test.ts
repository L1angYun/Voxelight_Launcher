// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it, vi } from "vitest";
import { fitsChat, saveRows } from "./imageHistory";

describe("Aurora image history", () => {
  it("writes only the visible Aurora messages once, never tool or session state", async () => {
    const put = vi.fn();
    const tx = { objectStore: () => ({ put }), oncomplete: () => {} };
    const db = { transaction: () => tx } as unknown as IDBDatabase;
    const entries = [
      { role: "user", content: "Aurora", images: [{ id: 3, url: "data:image/jpeg;base64,QXVyb3Jh" }] },
      { role: "assistant", content: "Answer", sessionId: "private", traces: ["private"], steps: ["private"] },
      { role: "condensed", recap: "private" },
    ];
    const save = saveRows(db, 2, entries, 0);
    tx.oncomplete();
    await save;
    expect(put.mock.calls.map(([row]) => row)).toEqual([
      { thread: 2, index: 0, role: "user", content: "Aurora", images: ["data:image/jpeg;base64,QXVyb3Jh"] },
      { thread: 2, index: 1, role: "assistant", content: "Answer" },
    ]);
    put.mockClear();
    const append = saveRows(db, 2, [...entries, { role: "user", content: "Next" }], entries.length);
    tx.oncomplete();
    await append;
    expect(put.mock.calls).toEqual([[{ thread: 2, index: 3, role: "user", content: "Next" }]]);
  });

  it("bounds both Aurora image count and total encoded size", () => {
    const small = { id: 1, url: "Aurora" };
    const large = { id: 2, url: "a".repeat(512 * 1024) };
    expect(fitsChat([{ role: "user", images: Array(63).fill(small) }], [small])).toBe(true);
    expect(fitsChat([{ role: "user", images: Array(64).fill(small) }], [small])).toBe(false);
    expect(fitsChat([{ role: "user", images: Array(32).fill(large) }], [small])).toBe(false);
  });
});
