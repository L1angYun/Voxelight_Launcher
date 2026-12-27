// SPDX-License-Identifier: GPL-3.0-only
import { useEffect, useRef, useState } from "react";
import type { DraftImage } from "./useImageDraft";
import { MAX_IMAGE_BYTES, MAX_IMAGES } from "./useImageDraft";

// Display data only. Never serialize a transcript object wholesale: it can
// contain private session IDs, reasoning, tool arguments and approval state.
type DisplayRow = { role: string; content?: string; images?: DraftImage[] };
type RecordRow = { thread: number; index: number; role: "user" | "assistant" | "boundary"; content: string; images?: string[] };
export type SavedChat = { id: number; rows: RecordRow[] };

const STORE = "messages";
const IMAGE_BUDGET = 16 * 1024 * 1024; // encoded bytes per thread
const MAX_SAVED_IMAGES = 64;
const MAX_TEXT = 2 * 1024 * 1024;

export function fitsChat(rows: readonly DisplayRow[], added: DraftImage[]) {
  let count = 0;
  let bytes = 0;
  for (const row of [...rows, { images: added }]) {
    for (const image of row.images ?? []) {
      count++;
      bytes += image.url.length;
    }
  }
  return count <= MAX_SAVED_IMAGES && bytes <= IMAGE_BUDGET;
}

function openHistory() {
  return new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open("voxelight-lumen-images", 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE, { keyPath: ["thread", "index"] });
    request.onsuccess = () => resolve(request.result);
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

export function saveRows(db: IDBDatabase, thread: number, entries: readonly DisplayRow[], from: number, offset = 0) {
  return new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE, "readwrite");
    const store = tx.objectStore(STORE);
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject();
    if (!entries.length) {
      store.delete(IDBKeyRange.bound([thread, 0], [thread, Number.MAX_SAFE_INTEGER]));
      return;
    }
    let text = 0;
    for (const [index, entry] of entries.entries()) {
      if (entry.role !== "user" && entry.role !== "assistant" && entry.role !== "boundary") continue;
      text += entry.content?.length ?? 0;
      if (text > MAX_TEXT) {
        tx.abort();
        return;
      }
      if (index < from) continue;
      const row: RecordRow = { thread, index: index + offset, role: entry.role, content: entry.content ?? "" };
      if (entry.role === "user" && entry.images?.length) row.images = entry.images.map(image => image.url);
      store.put(row);
    }
  });
}

export interface History {
  db?: IDBDatabase;
  chats: SavedChat[];
  failed?: boolean;
}

export function useImageHistory() {
  const [history, setHistory] = useState<History | null>(() => typeof indexedDB === "undefined" ? { chats: [] } : null);
  useEffect(() => {
    if (typeof indexedDB === "undefined") return;
    let disposed = false;
    let db: IDBDatabase | undefined;
    void loadChats().then(result => {
      if (disposed) result.db.close();
      else {
        db = result.db;
        setHistory(result);
      }
    }, () => { if (!disposed) setHistory({ chats: [], failed: true }); });
    return () => { disposed = true; db?.close(); };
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
  entries: readonly DisplayRow[], busy: boolean, onStorageError: () => void,
) {
  const stored = useRef(saved?.rows.length ?? 0);
  // Some transient items (such as progress markers) have no saved row.
  const offset = useRef((saved?.rows.at(-1)?.index ?? -1) + 1 - (saved?.rows.length ?? 0)).current;
  useEffect(() => {
    if (!db || busy) return;
    // Commit only settled turns. A refused image goes back to its draft.
    if (!entries.length && stored.current) {
      stored.current = 0;
      void saveRows(db, threadId, [], 0).catch(onStorageError);
    } else if (entries.length > stored.current && entries.at(-1)?.role !== "boundary"
      && entries.some(entry => entry.role === "user" && entry.images?.length)) {
      const from = stored.current;
      stored.current = entries.length;
      void saveRows(db, threadId, entries, from, offset).catch(() => {
        stored.current = Math.min(stored.current, from);
        onStorageError();
      });
    }
  }, [db, threadId, entries, busy, offset, onStorageError]);
}
