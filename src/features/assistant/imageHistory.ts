// SPDX-License-Identifier: GPL-3.0-only
import { useEffect, useLayoutEffect, useState } from "react";
import { exitHandoff, pendingWrites as pendingHistoryWrites, trackWrite } from "../../app/exitWrites";
import { useLeaveGuard } from "../../app/leaveGuard";
import type { DraftImage } from "./useImageDraft";
import { MAX_IMAGE_BYTES, MAX_IMAGES } from "./useImageDraft";

// Display data only. Never serialize a transcript object wholesale: it can
// contain private session IDs, reasoning, tool arguments and approval state.
type DisplayRow = { role: string; content?: string; images?: DraftImage[]; imageState?: "pending" | "declined" };
type RecordRow = { thread: number; index: number; role: "user" | "assistant" | "boundary"; content: string; images?: string[]; pending?: boolean };
export type SavedChat = { id: number; rows: RecordRow[] };

const DATABASE = "voxelight-lumen-images";
const STORE = "messages";
const IMAGE_BUDGET = 16 * 1024 * 1024; // encoded bytes per thread
const MAX_SAVED_IMAGES = 64;
const MAX_TEXT = 2 * 1024 * 1024;

export function fitsChat(rows: readonly DisplayRow[], added: DraftImage[]) {
  let count = 0;
  let bytes = 0;
  for (const row of [...rows, { images: added }]) {
    if ("imageState" in row && row.imageState === "declined") continue;
    for (const image of row.images ?? []) {
      count++;
      bytes += image.url.length;
    }
  }
  return count <= MAX_SAVED_IMAGES && bytes <= IMAGE_BUDGET;
}

function openHistory() {
  return new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open(DATABASE, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE, { keyPath: ["thread", "index"] });
    request.onsuccess = () => {
      const db = request.result;
      db.onversionchange = () => db.close();
      resolve(db);
    };
    request.onerror = request.onblocked = () => reject();
  });
}

// One connection per mounted deck. Transactions on the same store execute
// in order, including a clear immediately following an answer.
async function loadChats() {
  const db = await openHistory();
  const chats = new Map<number, SavedChat>();
  const rows = await new Promise<RecordRow[]>((resolve, reject) => {
    const read = db.transaction(STORE).objectStore(STORE).getAll();
    read.onsuccess = () => resolve(read.result);
    read.onerror = () => { db.close(); reject(); };
  });
  for (const row of rows) {
    if (!Number.isSafeInteger(row.thread) || row.thread < 1 || typeof row.content !== "string"
      || !["user", "assistant", "boundary"].includes(row.role)) continue;
    const chat = chats.get(row.thread) ?? { id: row.thread, rows: [] };
    if (row.role === "user" && Array.isArray(row.images)) {
      row.images = row.images.slice(0, MAX_IMAGES).filter(url => typeof url === "string"
        && url.length <= Math.ceil(MAX_IMAGE_BYTES / 3) * 4 + 23 && /^data:image\/jpeg;base64,[a-zA-Z0-9+/]+=*$/.test(url));
    } else delete row.images;
    chat.rows.push(row);
    chats.set(row.thread, chat);
  }
  return { db, chats: Array.from(chats.values()) };
}

// Reserve the text budget for the newest messages. Older images stay even
// when their captions fall outside the retained window.
export function historyRows(thread: number, entries: readonly DisplayRow[]): RecordRow[] {
  const rows: RecordRow[] = [];
  let remaining = MAX_TEXT;
  let hasImages = false;
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i];
    if (entry.role !== "user" && entry.role !== "assistant" && entry.role !== "boundary") continue;
    if (entry.imageState === "declined") continue;
    const images = entry.role === "user" ? entry.images : undefined;
    if (!remaining && !images?.length) continue;
    let content = entry.content ?? "";
    if (content.length > remaining) {
      const start = content.length - remaining + 1;
      // Avoid retaining half a surrogate pair at the cut.
      content = remaining ? "…" + content.slice(start).replace(/^[\uDC00-\uDFFF]/, "") : "";
      remaining = 0;
    } else remaining -= content.length;
    const row: RecordRow = { thread, index: 0, role: entry.role, content };
    if (images?.length) {
      hasImages = true;
      row.images = images.map(image => image.url);
      if (entry.imageState === "pending") row.pending = true;
    }
    rows.push(row);
  }
  if (!hasImages) return [];
  rows.reverse().forEach((row, index) => { row.index = index; });
  return rows;
}

export { pendingHistoryWrites };

function unchanged(row: RecordRow, old: RecordRow | undefined) {
  return old && row.index === old.index && row.role === old.role && row.content === old.content
    && row.pending === old.pending && row.images?.length === old.images?.length
    && (!row.images || row.images.every((url, index) => old.images?.[index] === url));
}

// Reconcile visible rows, independent of transient dividers or busy state.
// An omitted previous snapshot forces a full replacement after a failed write.
function commitRows(db: IDBDatabase, thread: number, rows: RecordRow[], previous?: RecordRow[]) {
  let from = 0;
  while (previous && from < rows.length && unchanged(rows[from], previous[from])) from++;
  if (from === rows.length && from === previous?.length) return Promise.resolve();
  return new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE, "readwrite");
    const store = tx.objectStore(STORE);
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject();
    if (!previous || previous.length > rows.length || (previous.at(-1)?.index ?? -1) >= rows.length) {
      store.delete(IDBKeyRange.bound([thread, rows.length], [thread, Number.MAX_SAFE_INTEGER]));
    }
    for (let i = from; i < rows.length; i++) {
      if (!unchanged(rows[i], previous?.[i])) store.put(rows[i]);
    }
  });
}

// A tab can close before its last write completes. Queue its delete on the
// same connection and thread, and diff only against a committed transaction.
type Writer = { committed?: RecordRow[]; tail?: Promise<void> };
const connections = new WeakMap<IDBDatabase, Map<number, Writer>>();

export function saveRows(db: IDBDatabase, thread: number, rows: RecordRow[], initial?: RecordRow[]): Promise<void> {
  // A render scheduled before approval can still commit during native exit.
  const paused = exitHandoff();
  if (paused) return paused.then(() => saveRows(db, thread, rows, initial));
  let writers = connections.get(db);
  if (!writers) connections.set(db, writers = new Map());
  const writer = writers.get(thread) ?? { committed: initial };
  if (!writer.tail && writer.committed?.length === 0 && !rows.length) return Promise.resolve();
  writers.set(thread, writer);
  const commit = async () => {
    try {
      await commitRows(db, thread, rows, writer.committed);
      writer.committed = rows;
    } catch (error) {
      writer.committed = undefined;
      throw error;
    }
  };
  const write = writer.tail ? writer.tail.then(commit, commit) : commit();
  writer.tail = write;
  const finish = () => {
    if (writer.tail !== write) return;
    writer.tail = undefined;
    if (writer.committed?.length === 0) writers.delete(thread);
  };
  void write.then(finish, finish);
  return trackWrite(write);
}

export interface History {
  db?: IDBDatabase;
  chats: SavedChat[];
  failed?: boolean;
}

// A committed launcher reset invalidates the mounted deck as well as disk.
// Close its connection before waiting for deletion, including during a reply.
const resetListeners = new Set<(deletion: Promise<void>) => void>();

export function clearImageHistory() {
  if (typeof indexedDB === "undefined") return Promise.resolve();
  const deletion = trackWrite(new Promise<void>((resolve, reject) => {
    const request = indexedDB.deleteDatabase(DATABASE);
    request.onsuccess = () => resolve();
    request.onerror = request.onblocked = () => reject();
  }));
  for (const reset of resetListeners) reset(deletion);
  return deletion;
}

export function useImageHistory() {
  useLeaveGuard(false, { running: pendingHistoryWrites, save: () => pendingHistoryWrites() ?? true, discard() {} });
  const [history, setHistory] = useState<History | null>(() => typeof indexedDB === "undefined" ? { chats: [] } : null);
  useEffect(() => {
    if (typeof indexedDB === "undefined") return;
    let generation = 0;
    let db: IDBDatabase | undefined;
    function load(deletion?: Promise<void>) {
      const current = ++generation;
      if (deletion) {
        db?.close();
        setHistory(null);
      }
      void (deletion ? deletion.then(loadChats) : loadChats()).then(result => {
        if (generation !== current) result.db.close();
        else {
          db = result.db;
          setHistory(result);
        }
      }, () => { if (generation === current) setHistory({ chats: [], failed: true }); });
    }
    resetListeners.add(load);
    load();
    return () => { resetListeners.delete(load); generation++; db?.close(); };
  }, []);
  useEffect(() => {
    // Once the keyed conversations own their initial rows, do not retain a
    // second reference to deleted chats for the lifetime of the launcher.
    if (history?.chats.length) setHistory({ db: history.db, chats: [] });
  }, [history]);
  return history;
}

export function useSaveChat(
  db: IDBDatabase | undefined, threadId: number, saved: SavedChat | undefined,
  entries: readonly DisplayRow[], onStorageError: () => void,
) {
  useLayoutEffect(() => {
    if (!db) return;
    const rows = historyRows(threadId, entries);
    void saveRows(db, threadId, rows, saved?.rows ?? []).catch(onStorageError);
  }, [db, threadId, entries, onStorageError]);
}
