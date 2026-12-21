// SPDX-License-Identifier: GPL-3.0-only
import type { ServerEntry } from "../features/multiplayer/useMultiplayer";

// The game owns the address book. Keep only a bounded recency index here.
// A launch result means the process started, not that the server accepted it.
const STORAGE_KEY = "vx:quick-play:servers";
const LIMIT = 32;
interface Visit { id: string; time: number }

async function serverId(instanceId: string, address: string): Promise<string> {
  const pair = JSON.stringify([instanceId, address.trim().toLowerCase()]);
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(pair));
  return Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, "0")).join("");
}

function history(): Visit[] {
  try {
    const items: unknown = JSON.parse(globalThis.localStorage.getItem(STORAGE_KEY) ?? "[]");
    if (!Array.isArray(items)) return [];
    return items.slice(0, LIMIT).filter(item =>
      typeof item?.id === "string" && /^[a-f0-9]{64}$/.test(item.id) &&
      Number.isSafeInteger(item.time) && item.time > 0 && item.time <= Date.now()
    ).map(({ id, time }) => ({ id, time }));
  } catch {
    return [];
  }
}

export async function rememberServer(instanceId: string, address: string): Promise<void> {
  try {
    const id = await serverId(instanceId, address);
    const visits = [{ id, time: Date.now() }, ...history().filter(item => item.id !== id)];
    globalThis.localStorage.setItem(STORAGE_KEY, JSON.stringify(visits.slice(0, LIMIT)));
  } catch {
    // Optional history must never block a launch.
  }
}

export async function recentServers(instanceId: string, read: () => Promise<ServerEntry[]>) {
  const visits = history();
  if (!visits.length || !globalThis.crypto?.subtle) return [];
  const servers = await read();
  const bookmarks = await Promise.all(servers.map(async server =>
    [await serverId(instanceId, server.address), server] as const
  ));
  // Visits identify an address, not a particular bookmark. Respect the most
  // private entry when the same server is saved under more than one name.
  const byId = new Map<string, ServerEntry>();
  for (const [id, server] of bookmarks) {
    if (!byId.has(id) || server.hideAddress) byId.set(id, server);
  }
  return visits.flatMap(({ id, time }) => {
    const server = byId.get(id);
    return server ? [{ server, time }] : [];
  }).slice(0, 3);
}
