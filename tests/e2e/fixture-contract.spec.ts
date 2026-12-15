import { expect, test } from "@playwright/test";
import type { AssistantTurnResponse, ProfileList } from "../../src/lib/assistantTypes";
import type { Config } from "../../src/lib/launcher";
import { installLauncherFixture } from "./fixtures";

test("M10 fixture rejects unnamed IPC commands instead of pretending they succeeded", async ({ page }) => {
  await page.route("http://fixture.local/", (route) => route.fulfill({
    status: 200, contentType: "text/html", body: "<!doctype html><title>IPC fixture only</title>",
  }));
  await installLauncherFixture(page);
  await page.goto("http://fixture.local/");
  const outcome = await page.evaluate(async () => {
    const { invoke } = (window as unknown as {
      __TAURI_INTERNALS__: { invoke(name: string, args?: Record<string, unknown>): Promise<unknown> };
    }).__TAURI_INTERNALS__;
    async function unhandled(name: string) {
      try {
        await invoke(name);
        return "resolved";
      } catch (error) {
        return String(error);
      }
    }
    return {
      existingEmpty: await invoke("list_worlds", { versionId: "1.21.1" }),
      unrecognizedQuery: await unhandled("list_unknown_fixture_probe"),
      unrecognizedAction: await unhandled("unknown_fixture_probe"),
    };
  });
  expect(outcome.existingEmpty).toEqual([]);
  expect(outcome.unrecognizedQuery).toContain("Unhandled launcher fixture IPC: list_unknown_fixture_probe");
  expect(outcome.unrecognizedAction).toContain("Unhandled launcher fixture IPC: unknown_fixture_probe");
});

test("M10 fixture shares an event between independent subscribers and unlistens one by ID", async ({ page }) => {
  await page.route("http://fixture.local/", (route) => route.fulfill({
    status: 200, contentType: "text/html", body: "<!doctype html><title>IPC fixture only</title>",
  }));
  await installLauncherFixture(page);
  await page.goto("http://fixture.local/");
  const observed = await page.evaluate(async () => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: {
        transformCallback(cb: (event: unknown) => void): number;
        invoke(name: string, args?: Record<string, unknown>): Promise<unknown>;
      };
    }).__TAURI_INTERNALS__;
    const event = "launcher://tasks";
    const firstEvents: unknown[] = [];
    const secondEvents: unknown[] = [];
    const one = await internals.invoke("plugin:event|listen", { event, handler: internals.transformCallback((entry) => firstEvents.push(entry)) });
    const two = await internals.invoke("plugin:event|listen", { event, handler: internals.transformCallback((entry) => secondEvents.push(entry)) });
    await internals.invoke("reserve_launch_task", { versionId: "1.21.1" });
    await internals.invoke("plugin:event|unlisten", { event, eventId: two });
    await internals.invoke("reserve_launch_task", { versionId: "1.21.1" });
    return { distinctIds: one !== two, first: firstEvents.length, second: secondEvents.length };
  });
  expect(observed).toEqual({ distinctIds: true, first: 2, second: 1 });
});

test("Lumen fixture isolates profile bindings, revisions and single-use answer retries", async ({ page }) => {
  await installLauncherFixture(page, {
    assistant: { baseUrl: "https://api.deepseek.com", model: "deepseek-flash", failFirstAnswer: true },
  });
  await page.route("http://fixture.local/", route => route.fulfill({ contentType: "text/html", body: "<title>IPC</title>" }));
  await page.goto("http://fixture.local/");
  const result = await page.evaluate(async () => {
    const { __TAURI_INTERNALS__: { invoke }, __appearanceFixtures: { calls } } = window as unknown as {
      __TAURI_INTERNALS__: { invoke<T>(name: string, args?: unknown): Promise<T> };
      __appearanceFixtures: { calls: unknown[] };
    };
    const { config } = await invoke<{ config: Config }>("bootstrap");
    const [{ id, revision }] = config.assistant!.profiles;
    const edit = (change: unknown) => invoke<ProfileList>("edit_assistant_profile", { change });
    const saved = await edit({ kind: "saveKey", id, revision, expectedOrigin: "https://api.deepseek.com", secret: "fixture-only" });
    const live = saved.config.profiles[0];
    const copy = await edit({ kind: "duplicate", id, revision: live.revision, name: "Other" });
    // An unrelated settings save must not put back the original snapshot.
    const merged = await invoke<Config>("save_config", { config });
    const stale = await invoke("save_config", { config: { ...config, assistantModel: "stale" } }).catch(e => e.code);
    const sessionId = await invoke<string>("open_assistant_session", { profileId: id, revision: live.revision });
    const turn = await invoke<AssistantTurnResponse>("assistant_chat", { request: { sessionId, prompt: "List instances" } });
    const reasoning = () => invoke("get_assistant_reasoning", { sessionId, stepId: turn.steps[0].stepId });
    const expanded = await reasoning();
    const retry = () => invoke<AssistantTurnResponse>("retry_assistant_answer", { request: { sessionId, handle: turn.handle } });
    const answer = await retry();
    const reused = await retry().catch(e => e.code);
    await invoke("cancel_assistant_session", { sessionId });
    return {
      keys: copy.statuses.map(s => s.keyState), revisions: merged.assistant!.profiles.map(p => p.revision),
      leaked: JSON.stringify([calls, saved, copy, merged]).includes("fixture-only"), stale,
      before: turn.traces.length, after: answer.traces.length, sameTurn: answer.turnId === turn.turnId,
      expanded, cancelled: await reasoning(), reused,
    };
  });
  expect(result).toEqual({
    keys: ["bound", "missing"], revisions: [2, 1], leaked: false, stale: "assistant.staleProfile",
    before: 1, after: 0, sameTurn: true, expanded: "Checked the instance list.", cancelled: null, reused: "assistant.invalidHandle",
  });
});
