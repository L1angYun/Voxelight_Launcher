// SPDX-License-Identifier: GPL-3.0-only
import { webcrypto } from "node:crypto";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { recentServers, rememberServer } from "./quickPlay";

const server = { index: 0, name: "Aurora", address: "private.example.invalid", hideAddress: true, snapshot: "one" };
let record: string | null;
beforeEach(() => {
  record = null;
  vi.stubGlobal("crypto", webcrypto);
  vi.stubGlobal("localStorage", {
    getItem: () => record, setItem: (_: string, value: string) => { record = value; },
  });
});
afterEach(() => { vi.unstubAllGlobals(); });

it("matches only saved addresses for Aurora and never persists their names or addresses", async () => {
  await rememberServer("Aurora", server.address);
  await rememberServer("Aurora", server.address.toUpperCase());
  expect(JSON.parse(record!)).toHaveLength(1);
  expect(record).not.toContain(server.address);
  expect(record).not.toContain("Aurora");
  expect(await recentServers("other", async () => [server])).toEqual([]);
  expect(await recentServers("Aurora", async () => [])).toEqual([]);
  expect(await recentServers("Aurora", async () => [server])).toEqual([{ server, time: expect.any(Number) }]);
});

it("keeps Aurora hidden when another bookmark uses the same address", async () => {
  await rememberServer("Aurora", server.address);
  const hidden = { ...server, hideAddress: true, name: "Aurora" };
  const visible = { ...server, hideAddress: false, name: "Aurora Public" };
  for (const rows of [[hidden, visible], [visible, hidden]]) {
    expect((await recentServers("Aurora", async () => rows))[0].server).toEqual(hidden);
  }
});

it("bounds the history and keeps the latest three Aurora servers still saved", async () => {
  const servers = Array.from({ length: 40 }, (_, index) => ({ ...server, address: `${index}.example.invalid` }));
  for (const item of servers) await rememberServer("Aurora", item.address);
  expect(JSON.parse(record!)).toHaveLength(32);
  const recent = await recentServers("Aurora", async () => servers.slice(0, 38));
  expect(recent.map(entry => entry.server)).toEqual(servers.slice(35, 38).reverse());
});

it("leaves Aurora usable when history is absent, unreadable or unavailable", async () => {
  const read = vi.fn(async () => [server]);
  for (record of [null, "[", "{}", "[null,{},false]"]) expect(await recentServers("Aurora", read)).toEqual([]);
  vi.stubGlobal("localStorage", undefined);
  await rememberServer("Aurora", server.address);
  expect(await recentServers("Aurora", read)).toEqual([]);
  expect(read).not.toHaveBeenCalled();
});
