// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it, vi } from "vitest";
import { fitsChat, historyRows, pendingHistoryWrites, saveRows } from "./imageHistory";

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
    const first = historyRows(2, entries);
    const save = saveRows(db, 2, first, []);
    const guard = pendingHistoryWrites();
    expect(guard).not.toBeNull();
    tx.oncomplete();
    await save;
    await guard;
    expect(pendingHistoryWrites()).toBeNull();
    expect(put.mock.calls.map(([row]) => row)).toEqual([
      { thread: 2, index: 0, role: "user", content: "Aurora", images: ["data:image/jpeg;base64,QXVyb3Jh"] },
      { thread: 2, index: 1, role: "assistant", content: "Answer" },
    ]);
    put.mockClear();
    const append = saveRows(db, 2, historyRows(2, [...entries, { role: "user", content: "Next" }]), first);
    tx.oncomplete();
    await append;
    expect(put.mock.calls).toEqual([[{ thread: 2, index: 2, role: "user", content: "Next" }]]);
  });

  it("reports an aborted Aurora write to the close guard without leaking a rejection", async () => {
    const tx = { objectStore: () => ({ put: vi.fn() }), onabort: () => {} };
    const db = { transaction: () => tx } as unknown as IDBDatabase;
    const save = saveRows(db, 1, historyRows(1, [{ role: "user", images: [{ id: 1, url: "Aurora" }] }]), []);
    const guard = pendingHistoryWrites();
    tx.onabort();
    await expect(save).rejects.toBeUndefined();
    await expect(guard).resolves.toBe(false);
    expect(pendingHistoryWrites()).toBeNull();
  });

  it("keeps saving recent Aurora turns and all images when the text budget fills", async () => {
    const put = vi.fn();
    const tx = { objectStore: () => ({ put }), oncomplete: () => {}, abort: vi.fn() };
    const db = { transaction: () => tx } as unknown as IDBDatabase;
    const entries = [
      { role: "user", content: "Aurora", images: [{ id: 1, url: "first" }] },
      { role: "assistant", content: "a".repeat(2 * 1024 * 1024) },
      { role: "user", content: "Aurora again", images: [{ id: 2, url: "second" }] },
      { role: "assistant", content: "Latest" },
    ];
    const save = saveRows(db, 1, historyRows(1, entries), []);
    tx.oncomplete();
    await save;
    expect(tx.abort).not.toHaveBeenCalled();
    const rows = put.mock.calls.map(([row]) => row);
    expect(rows.flatMap(row => row.images ?? [])).toEqual(["first", "second"]);
    expect(rows.at(-1).content).toBe("Latest");
    expect(rows.reduce((sum, row) => sum + row.content.length, 0)).toBeLessThanOrEqual(2 * 1024 * 1024);
  });

  it("excludes unresolved Aurora prompts even with a later marker or another saved image", () => {
    const user = { role: "user", content: "Aurora", images: [{ id: 1, url: "saved" }] };
    const retry = { ...user, images: [{ id: 2, url: "unresolved" }] };
    expect(historyRows(1, [user, { ...retry, imageState: "pending" }])[1].pending).toBe(true);
    const rows = historyRows(1, [user, { ...retry, imageState: "declined" }, { role: "auto" }, { role: "boundary" }]);
    expect(rows.map(row => row.role)).toEqual(["user", "boundary"]);
    expect(rows.flatMap(row => row.images ?? [])).toEqual(["saved"]);
  });

  it("bounds both Aurora image count and total encoded size", () => {
    const small = { id: 1, url: "Aurora" };
    const large = { id: 2, url: "a".repeat(512 * 1024) };
    expect(fitsChat([{ role: "user", images: Array(63).fill(small) }], [small])).toBe(true);
    expect(fitsChat([{ role: "user", images: Array(64).fill(small) }], [small])).toBe(false);
    expect(fitsChat([{ role: "user", images: Array(32).fill(large) }], [small])).toBe(false);
  });
});
