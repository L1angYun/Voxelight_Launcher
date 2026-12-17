// @vitest-environment jsdom
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { createLauncherI18n } from "../../i18n";
import { command, defaults, type Config } from "../../lib/launcher";
import type { AssistantConfigV2, ModelProfile, ProfileList, ProfileStatus } from "../../lib/assistantTypes";
import { ConfirmContext } from "../../components/ui/ConfirmDialog";
import { LumenProfiles, draftPending, profilePatch } from "./LumenProfiles";

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
}));

const commandMock = vi.mocked(command);
let root: Root;
let container: HTMLDivElement;
let saved: AssistantConfigV2;
let statuses: ProfileStatus[];
let confirmAnswer = true;
let confirmCalls: string[] = [];
let patches: Partial<Config>[] = [];

function profile(id: string, name: string, baseUrl: string, model: string, extra: Partial<ModelProfile> = {}): ModelProfile {
  return {
    id, name, revision: 3, model, thinking: "auto",
    route: { kind: "preset", presetId: id === "b" ? "dashscope" : "deepseek", plan: false, style: "openai", baseUrl },
    ...extra,
  };
}

function status(id: string, ready: boolean, notReadyReason: ProfileStatus["notReadyReason"] = null): ProfileStatus {
  return { id, ready, notReadyReason, origin: "", allowed: ["auto"], defaultLabel: null, keyState: ready ? "bound" : "missing", keyOrigin: null };
}

function configFor(assistant: AssistantConfigV2, override: Partial<Config> = {}): Config {
  const current = assistant.profiles.find((p) => p.id === assistant.defaultProfileId)!;
  return {
    ...defaults,
    assistant,
    assistantProvider: current.route.style,
    assistantBaseUrl: current.route.baseUrl,
    assistantModel: current.model,
    ...override,
  };
}

let confirmation: ProfileList["defaultConfirmation"] = null;

function list(): ProfileList {
  return { config: structuredClone(saved), statuses: structuredClone(statuses), legacy: null,
    defaultConfirmation: saved.needsDefaultConfirmation ? confirmation : null };
}

beforeEach(() => {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  saved = {
    schemaVersion: 2,
    defaultProfileId: "a",
    profiles: [
      profile("a", "Daily", "https://api.deepseek.com", "deepseek-flash", { thinking: "high" }),
      profile("b", "Qwen coder", "https://dashscope.aliyuncs.com/compatible-mode/v1", "qwen3.5-27b"),
    ],
  };
  statuses = [status("a", true), status("b", false, "keyMissing")];
  confirmAnswer = true;
  confirmCalls = [];
  confirmation = null;
  patches = [];
  commandMock.mockReset();
  commandMock.mockImplementation(async (name, args) => {
    if (name === "list_assistant_profiles") return list();
    if (name === "edit_assistant_profile") {
      const change = (args as { change: Record<string, unknown> }).change;
      const target = saved.profiles.find((p) => p.id === change.id);
      if (change.kind === "setDefault" && target) {
        saved.defaultProfileId = target.id;
        saved.needsDefaultConfirmation = undefined;
      } else if (change.kind === "create") {
        saved.profiles.push(profile("c", String(change.name), "https://api.deepseek.com", ""));
        statuses.push(status("c", false, "keyMissing"));
      } else if (change.kind === "duplicate" && target) {
        saved.profiles.push({ ...structuredClone(target), id: "d", revision: 1, name: String(change.name) });
        statuses.push(status("d", false, "keyMissing"));
      } else if (change.kind === "rename" && target) {
        target.name = String(change.name);
        target.revision += 1;
      } else if (change.kind === "delete" && target) {
        saved.profiles = saved.profiles.filter((p) => p.id !== target.id);
        statuses = statuses.filter((s) => s.id !== target.id);
        if (change.replacement) saved.defaultProfileId = String(change.replacement);
      }
      return list();
    }
    return null;
  });
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  document.querySelectorAll("dialog").forEach((node) => node.remove());
});

async function render(config = configFor(saved)) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  function Harness() {
    const [draft, setDraft] = useState(config);
    return createElement(LumenProfiles, {
      config: draft,
      onPersistedPatch: async (patch: Partial<Config>) => {
        patches.push(patch);
        setDraft((current) => ({ ...current, ...patch }));
      },
      onError: vi.fn(),
      onNotice: vi.fn(),
      onStatusChanged: async () => {},
      effortLabel: (effort) => effort === "high" ? "High" : effort,
    });
  }
  const confirm = async (message: string) => {
    confirmCalls.push(message);
    return confirmAnswer;
  };
  await act(async () => {
    root.render(createElement(I18nextProvider, { i18n },
      createElement(ConfirmContext.Provider, { value: confirm }, createElement(Harness))));
  });
  await act(async () => { await Promise.resolve(); });
}

function cards() {
  return [...container.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
}
function card(name: string) {
  return cards().find((item) => item.textContent?.includes(name))!;
}
function button(label: string) {
  return [...document.querySelectorAll<HTMLButtonElement>("button")].find((item) => item.textContent?.trim() === label)!;
}
async function click(element: HTMLElement) {
  await act(async () => element.click());
  await act(async () => { await Promise.resolve(); });
}
async function type(value: string) {
  const input = document.querySelector<HTMLInputElement>(".vx-lumen-profile-name input")!;
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    setter.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
function edits() {
  return commandMock.mock.calls.filter(([name]) => name === "edit_assistant_profile").map(([, args]) => (args as { change: object }).change);
}

describe("Lumen profiles", () => {
  it("lists every profile with its service host and model, and marks the one Lumen uses", async () => {
    await render();
    expect(cards()).toHaveLength(2);
    expect(card("Daily").getAttribute("aria-checked")).toBe("true");
    expect(card("Qwen coder").getAttribute("aria-checked")).toBe("false");
    expect(card("Daily").textContent).toContain("api.deepseek.com");
    expect(card("Daily").textContent).toContain("deepseek-flash");
    expect(card("Daily").textContent).toContain("Thinking: High");
    expect(card("Qwen coder").textContent).toContain("dashscope.aliyuncs.com");
    expect(card("Qwen coder").textContent).not.toContain("Thinking:");
    expect(card("Daily").textContent).toContain("Ready");
    expect(card("Qwen coder").textContent).toContain("Needs an API key");
  });

  it("makes a chosen profile the one Lumen uses and moves the service fields with it", async () => {
    await render();
    await click(card("Qwen coder"));
    expect(edits()).toEqual([{ kind: "setDefault", id: "b", revision: 3 }]);
    expect(patches.at(-1)).toMatchObject({
      assistantProvider: "openai",
      assistantBaseUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1",
      assistantModel: "qwen3.5-27b",
    });
    expect(patches.at(-1)?.assistant?.defaultProfileId).toBe("b");
    expect(card("Qwen coder").getAttribute("aria-checked")).toBe("true");
  });

  it("creates a profile under the name typed in the dialog", async () => {
    await render();
    await click(button("New profile"));
    const input = document.querySelector<HTMLInputElement>(".vx-lumen-profile-name input")!;
    expect(input.value).toBe("Profile 3");
    await type("  Local Ollama ");
    await click(button("Create"));
    expect(edits()).toEqual([{ kind: "create", name: "Local Ollama" }]);
    expect(document.querySelector(".vx-lumen-profile-name")).toBeNull();
    expect(cards().map((item) => item.querySelector(".vx-choice-card__title, strong")?.textContent ?? item.textContent)).toHaveLength(3);
  });

  it("does not create a profile without a name", async () => {
    await render();
    await click(button("New profile"));
    await type("   ");
    expect(button("Create").disabled).toBe(true);
  });

  it("duplicates the profile in use and says the copy has no key", async () => {
    await render();
    await click(button("Duplicate"));
    expect(document.querySelector<HTMLInputElement>(".vx-lumen-profile-name input")!.value).toBe("Daily copy");
    expect(document.querySelector(".vx-lumen-profile-name")?.textContent).toContain("starts without an API key");
    await click(button("Create"));
    expect(edits()).toEqual([{ kind: "duplicate", id: "a", revision: 3, name: "Daily copy" }]);
  });

  it("renames the profile in use", async () => {
    await render();
    await click(button("Rename"));
    await type("Work");
    await click(button("Save"));
    expect(edits()).toEqual([{ kind: "rename", id: "a", revision: 3, name: "Work" }]);
    expect(card("Work").getAttribute("aria-checked")).toBe("true");
  });

  it("asks before deleting and names the profile Lumen uses next", async () => {
    await render();
    confirmAnswer = false;
    await click(button("Delete"));
    expect(confirmCalls[0]).toContain("“Daily”");
    expect(confirmCalls[0]).toContain("Lumen will use “Qwen coder” instead.");
    expect(edits()).toEqual([]);
    confirmAnswer = true;
    await click(button("Delete"));
    expect(edits()).toEqual([{ kind: "delete", id: "a", revision: 3, replacement: "b" }]);
    expect(patches.at(-1)).toMatchObject({ assistantModel: "qwen3.5-27b" });
  });

  it.each(["a", "b"])("only protects deletion of the migration source %s", async (retirementProfileId) => {
    commandMock.mockResolvedValueOnce({ ...list(), retirementNeedsReview: true, retirementProfileId });
    await render();
    expect(button("Delete").disabled).toBe(retirementProfileId === "a");
  });

  it("keeps the last profile", async () => {
    saved.profiles = [saved.profiles[0]];
    statuses = [statuses[0]];
    await render();
    expect(button("Delete").disabled).toBe(true);
  });

  it("asks for a choice when an older version changed the service, and accepts either profile", async () => {
    saved.needsDefaultConfirmation = true;
    statuses = [status("a", false, "confirmDefault"), status("b", false, "confirmDefault")];
    confirmation = {
      saved: { id: "a", revision: 3, name: "Daily", host: "api.deepseek.com", model: "deepseek-flash" },
      recovered: { id: "b", revision: 3, name: "Qwen coder", host: "dashscope.aliyuncs.com", model: "qwen3.5-27b" },
      candidates: [],
    };
    await render();
    expect(container.textContent).toContain("Choose the profile Lumen uses");
    expect(card("Daily").textContent).toContain("Your saved choice");
    expect(card("Qwen coder").textContent).toContain("Changed by an older version");
    expect(cards().every((item) => item.getAttribute("aria-checked") === "false")).toBe(true);
    expect(button("Duplicate").disabled).toBe(true);
    await click(card("Daily"));
    expect(edits()).toEqual([{ kind: "setDefault", id: "a", revision: 3 }]);
    expect(container.textContent).not.toContain("Choose the profile Lumen uses");
  });

  it("holds profile changes while an edit to the service on screen is not saved yet", async () => {
    await render(configFor(saved, { assistantModel: "deepseek-v4-pro" }));
    await click(card("Qwen coder"));
    expect(edits()).toEqual([]);
    expect(card("Daily").getAttribute("aria-checked")).toBe("true");
    expect(button("New profile").disabled).toBe(true);
  });
});

describe("profile helpers", () => {
  it("mirrors the default profile into the flat service fields", () => {
    const next = structuredClone(saved);
    next.defaultProfileId = "b";
    expect(profilePatch(next)).toEqual({
      assistant: next,
      assistantProvider: "openai",
      assistantBaseUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1",
      assistantModel: "qwen3.5-27b",
    });
  });

  it("calls a draft pending only when its service fields differ from the saved default", () => {
    expect(draftPending(configFor(saved))).toBe(false);
    expect(draftPending(configFor(saved, { assistantBaseUrl: "https://api.deepseek.com/beta" }))).toBe(true);
    expect(draftPending({ ...defaults })).toBe(false);
  });
});
