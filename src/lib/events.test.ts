// @vitest-environment jsdom
import { expect, it, vi } from "vitest";

const { listen, emitTo } = vi.hoisted(() => ({ listen: vi.fn(), emitTo: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen, emitTo }));
vi.mock("@tauri-apps/api/core", async (original) => ({ ...await original<typeof import("@tauri-apps/api/core")>(), isTauri: () => true }));

import { acknowledgeGameLog, events } from "./launcher";
import { listenAssistantChildren } from "./assistantCommands";
import type { AssistantChildProgress, AssistantTurnResponse } from "./assistantTypes";

it("returns the Aurora sequence to the main window after delivery", () => {
  emitTo.mockResolvedValueOnce(undefined);
  acknowledgeGameLog("Aurora", 64);
  expect(emitTo).toHaveBeenCalledWith("main", "launcher://log-ack", { gameId: "Aurora", sequence: 64 });
});

it("resolves to a disposer when a native listener cannot be registered", async () => {
  const log = vi.spyOn(console, "error").mockImplementation(() => {});
  listen.mockRejectedValueOnce(new Error("no window"));
  const dispose = await events("launcher://games", () => {});
  expect(() => dispose()).not.toThrow();
  expect(log).toHaveBeenCalledWith(expect.stringContaining("launcher://games"), expect.any(Error));
});

it("keeps child progress markers through a pause and releases them for the next turn", async () => {
  listen.mockResolvedValueOnce(() => {});
  const received: string[] = [];
  const listener = await listenAssistantChildren("chat", (event) => {
    received.push(`${event.turnGeneration}/${event.childId}/${event.seq}`);
  });
  const dispatch = listen.mock.lastCall![1] as (event: { payload: AssistantChildProgress }) => void;
  function progress(turnGeneration: number, childId: string, seq: number) {
    dispatch({ payload: { sessionId: "chat", turnGeneration, childId, seq, state: "running", elapsedMs: 0 } });
  }
  const pause: AssistantTurnResponse = {
    sessionId: "chat", turnGeneration: 1, turnId: "turn", handle: "resume", reply: "",
    profileLabel: "test", model: "test", provider: "test", steps: [], pendingApprovals: [],
    traces: [{
      id: "call", name: "delegate_task", arguments: {}, tier: "readOnly", status: "executed", summary: "",
      child: { id: "a", task: "Check memory", state: "completed", facts: [], unknowns: [], summary: "", calls: [] },
    }],
  };
  progress(1, "a", 1);
  listener.reconcile(pause);
  progress(1, "a", 2); // The authoritative trace already closed this child.
  progress(1, "b", 1);
  listener.reconcile({ ...pause, handle: null, traces: [] });
  progress(1, "late", 1);
  // Reuse both IDs to detect state carried over from the previous generation.
  progress(2, "a", 1);
  progress(2, "b", 1);
  listener.close();
  expect(received).toEqual(["1/a/1", "1/b/1", "2/a/1", "2/b/1"]);
});
