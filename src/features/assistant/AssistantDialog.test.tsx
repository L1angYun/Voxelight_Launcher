// @vitest-environment jsdom
import { freezeForExit } from "../../app/useWindowClose";
import * as markdown from "../../components/ui/MarkdownText";
import { act, createElement, useEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { I18nextProvider } from "react-i18next";
import { command } from "../../lib/launcher";
import { LauncherError } from "../../lib/errors";
import * as lumen from "../../app/controller/LumenProvider";
import { createLauncherI18n } from "../../i18n";
import { AssistantDialog } from "./AssistantDialog";
import type { AssistantStatus, AssistantTurnResponse, PendingToolCall } from "./types";
import type { ModelProfile } from "../../lib/assistantTypes";

const commandMock = vi.mocked(command);

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(),
  desktop: true,
  events: async (name: string, handle: (id: string) => void) => {
    const { listen } = await import("@tauri-apps/api/event");
    return listen<string>(name, event => handle(event.payload));
  },
}));

vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => ({ bootstrapped: false, config: {}, data: { instances: [] } }),
}));

// The header's profile menu reads the look; the dialog is otherwise mounted bare.
vi.mock("../../app/AppearanceProvider", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../app/AppearanceProvider")>()),
  useAppearance: () => ({ effects: "balanced", reducedMotion: false, reducedTransparency: false, highContrast: false }),
}));

vi.mock("../../visual/glass/GlassSystem", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../visual/glass/GlassSystem")>()),
  GlassSurface: ({ children, className }: { children: React.ReactNode; className?: string }) => createElement("div", { className }, children),
}));

// Rust's events reach the dialog through this stand-in: a test emits them by name.
const tauriEvents = vi.hoisted(() => {
  const handlers = new Map<string, Set<(event: { payload: unknown }) => void>>();
  return {
    handlers,
    count: (name: string) => handlers.get(name)?.size ?? 0,
    emit(name: string, payload: unknown) {
      for (const handler of [...(handlers.get(name) ?? [])]) handler({ payload });
    },
  };
});
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    const set = tauriEvents.handlers.get(name) ?? new Set();
    set.add(handler);
    tauriEvents.handlers.set(name, set);
    return () => { set.delete(handler); };
  }),
}));

let root: Root;
let container: HTMLDivElement;
let appBody: HTMLDivElement | null = null;

function statusFixture(overrides: Partial<AssistantStatus> = {}): AssistantStatus {
  return {
    profileId: "p", revision: 7, allowed: ["auto"], defaultLabel: null,
    apiKeyConfigured: true,
    apiKeyEndpoint: "https://api.openai.com",
    apiKeyUnconfirmed: false,
    provider: "openai",
    baseUrl: "",
    effectiveBaseUrl: "https://api.openai.com/v1",
    model: "gpt-4o-mini",
    permission: "controlled",
    proactive: true,
    loopbackEndpoint: false,
    ready: true,
    mcp: { running: false, port: 25590, url: null, tokenMasked: null },
    tools: [
      { name: "list_instances", tier: "readOnly", description: "List registered instances." },
      { name: "update_instance_notes", tier: "controlled", description: "Update instance notes." },
    ],
    ...overrides,
  };
}

async function renderDialog(props: {
  onOpenChange?: (open: boolean) => void;
  onConfigure?: () => void;
  onMutated?: () => Promise<void>;
  wakeRequest?: lumen.LumenWakeRequest | null;
  onConsumeWake?: () => void;
  notificationsEnabled?: boolean;
  locale?: string;
  open?: boolean;
  profiles?: ModelProfile[];
} = {}) {
  const locale = props.locale ?? "en-US";
  const i18n = createLauncherI18n(locale, locale);
  await i18n.initPromise;
  await act(async () => {
    root.render(
      createElement(
        I18nextProvider,
        { i18n },
        createElement(AssistantDialog, {
          open: props.open ?? true,
          onOpenChange: props.onOpenChange ?? vi.fn(),
          onConfigure: props.onConfigure ?? vi.fn(),
          onMutated: props.onMutated ?? vi.fn(async () => {}),
          wakeRequest: props.wakeRequest ?? null,
          onConsumeWake: props.onConsumeWake,
          profiles: props.profiles,
          notificationsEnabled: props.notificationsEnabled,
        }),
      ),
    );
  });
}

function buttonByText(label: string): HTMLButtonElement {
  const found = [...document.querySelectorAll<HTMLButtonElement>("button")].find(
    (candidate) => candidate.textContent?.trim() === label,
  );
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}

function sendButton(): HTMLButtonElement {
  const found = document.querySelector<HTMLButtonElement>('.vx-threads__slot:not([inert]) .vx-assistant-composer button[type="submit"]');
  if (!found) throw new Error("Missing send button");
  return found;
}

/** Starter prompts fill the composer; sending is a separate, deliberate press. */
async function askStarter(index = 0) {
  const prompt = document.querySelectorAll<HTMLButtonElement>(".vx-assistant-prompts button")[index];
  if (!prompt) throw new Error("Missing starter prompt");
  await act(async () => prompt.click());
  await act(async () => {
    sendButton().click();
    await Promise.resolve();
  });
}

const sessionMeta = { steps: [], sessionId: "session", turnId: "turn", profileLabel: "Lumen" };

async function typeMessage(prompt: string) {
  const field = document.querySelector<HTMLTextAreaElement>(".vx-threads__slot:not([inert]) .vx-assistant-composer textarea")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(field, prompt);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function askTyped(prompt: string) {
  await typeMessage(prompt);
  await act(async () => sendButton().click());
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  commandMock.mockReset().mockResolvedValue(undefined);
  tauriEvents.handlers.clear();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  appBody?.remove();
  appBody = null;
  container.remove();
  document.querySelectorAll("dialog").forEach((dialog) => dialog.remove());
  vi.clearAllMocks();
});

describe("Aurora image messages", () => {
  const field = () => document.querySelector<HTMLTextAreaElement>(".vx-threads__slot:not([inert]) textarea")!;
  const draft = () => document.querySelectorAll(".vx-threads__slot:not([inert]) form img");
  const calls = () => commandMock.mock.calls.filter(([name]) => name === "assistant_chat")
    .map(([, args]) => (args as { request: { images?: string[]; prompt: string } }).request);

  beforeEach(() => {
    commandMock.mockImplementation(async name => {
      if (name === "get_assistant_status") return statusFixture();
      if (name === "open_assistant_session") return "Aurora";
      if (name === "assistant_chat") return {
        ...sessionMeta, reply: "Aurora", pendingApprovals: [], traces: [],
      };
    });
    vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 3840, height: 2160, close: vi.fn() })));
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      fillRect: vi.fn(), drawImage: vi.fn(),
    } as unknown as CanvasRenderingContext2D);
    vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation(function (this: HTMLCanvasElement, done, type) {
      expect(Math.max(this.width, this.height)).toBeLessThanOrEqual(1568);
      done(new Blob(["Aurora"], { type }));
    });
  });
  afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  // Minimal dimension headers. The decoder itself is stubbed in these tests.
  const headers: Record<string, number[]> = {
    png: [137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,16,0,0,0,16],
    gif: [71,73,70,56,57,97,16,0,16,0],
    jpeg: [255,216,255,225,0,4,0,1,255,192,0,11,8,0,16,0,16,1,1,17,0],
    webp: [82,73,70,70,22,0,0,0,87,69,66,80,86,80,56,88,10,0,0,0,0,0,0,0,15,0,0,15,0,0],
  };

  async function paste(text = "", types = ["png"], bytes?: BlobPart, pending = false) {
    const files = types.map(type => new File([bytes ?? new Uint8Array(headers[type] ?? [])], "Aurora." + type, { type: "image/" + type }));
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", { value: { files, getData: () => text } });
    await act(async () => { field().dispatchEvent(event); });
    if (!pending) await waitForImages(types.length > 4 ? 4 : undefined);
    return event.defaultPrevented;
  }

  async function waitForImages(count?: number) {
    await vi.waitFor(async () => {
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 10)); });
      if (count !== undefined) expect(draft()).toHaveLength(count);
      expect(document.body.textContent).not.toContain("Preparing images");
    });
  }

  it("keeps mixed Aurora text at the caret, bounds attachments, and restores keyboard focus", async () => {
    await renderDialog();
    await typeMessage("A B");
    field().setSelectionRange(1, 2);
    expect(await paste("urora", ["png", "jpeg", "webp", "gif", "png"])).toBe(true);
    expect(field().value).toBe("AuroraB");
    expect(draft()).toHaveLength(4);
    expect(document.body.textContent).toContain("4 images");
    expect(calls()).toHaveLength(0);
    expect(await paste("plain", [])).toBe(false);
    const remove = document.querySelector<HTMLButtonElement>('button[aria-label="Remove image 1"]')!;
    remove.focus();
    await act(async () => remove.click());
    expect(document.activeElement === field() || document.activeElement?.getAttribute("aria-label") === "Remove image 1").toBe(true);
    await act(async () => sendButton().click());
    expect(calls()[0].images).toHaveLength(3);
    expect(calls()[0].prompt).toBe("AuroraB");
    expect(document.querySelectorAll(".vx-assistant-message--user img")).toHaveLength(3);
  });

  it("keeps Aurora images in their own thread and sends an image without text", async () => {
    await renderDialog();
    await paste();
    expect(sendButton().disabled).toBe(false);
    await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="New conversation"]')!.click());
    expect(draft()).toHaveLength(0);
    await askTyped("other");
    expect(calls()[0].images).toBeUndefined();
    await act(async () => document.querySelector<HTMLButtonElement>('[role="tab"]')!.click());
    expect(draft()).toHaveLength(1);
    await act(async () => sendButton().click());
    expect(calls()[1].images).toEqual(["data:image/jpeg;base64,QXVyb3Jh"]);
    expect(calls()[1].prompt).toBe("");
  });

  it.each(["assistant.imageRefused", "assistant.imageTooLarge"])("restores Aurora on %s and sends edited text alone only on request", async code => {
    await renderDialog();
    await paste();
    commandMock.mockResolvedValueOnce("Aurora").mockRejectedValueOnce(new LauncherError(code));
    await askTyped("Aurora");
    expect(field().value).toBe("Aurora");
    expect(draft()).toHaveLength(1);
    expect(document.querySelector(".vx-assistant-message--user")).toBeNull();
    expect(calls()).toHaveLength(1);
    await typeMessage("edited");
    await act(async () => buttonByText("Send text only").click());
    expect(calls()[1].prompt).toBe("edited");
    expect(calls()[1].images).toBeUndefined();
    expect(document.querySelector(".vx-assistant-message--user img")).toBeNull();
  });

  it("keeps the Aurora draft out of an automatic wake and a later text turn", async () => {
    await renderDialog();
    await paste("Aurora");
    commandMock.mockResolvedValueOnce("wake").mockResolvedValueOnce({
      ...sessionMeta, reply: "checked", pendingApprovals: [], traces: [],
    });
    await renderDialog({ wakeRequest: { id: 92, prompt: "Automatic", autoSend: true } });
    const wake = commandMock.mock.calls.find(([name]) => name === "assistant_wake");
    expect(wake?.[1]?.request).toEqual({ sessionId: "wake", prompt: "Automatic" });
    expect(field().value).toBe("Aurora");
    expect(draft()).toHaveLength(1);
    await act(async () => sendButton().click());
    await askTyped("Next");
    expect(calls()[0].images).toHaveLength(1);
    expect(calls()[1].images).toBeUndefined();
  });

  it("keeps Aurora images editable after a failed send and retries without duplicate bubbles", async () => {
    await renderDialog();
    await paste("Aurora");
    commandMock.mockResolvedValueOnce("chat").mockRejectedValueOnce(new LauncherError("assistant.providerError"));
    await act(async () => sendButton().click());
    expect(field().value).toBe("Aurora");
    await typeMessage("Aurora again");
    await act(async () => sendButton().click());
    expect(calls()[1]).toMatchObject({ prompt: "Aurora again", images: calls()[0].images });
    expect(document.querySelectorAll('[role="log"] .vx-assistant-message--user')).toHaveLength(1);
  });

  it.each(["ready", "preparing"])("keeps the newer Aurora draft %s when Use Auto fails", async state => {
    await renderDialog();
    await paste("Aurora A");
    commandMock.mockResolvedValueOnce("chat").mockRejectedValueOnce(new LauncherError("assistant.unsupportedEffort"));
    await act(async () => sendButton().click());
    let finish!: (bitmap: ImageBitmap) => void;
    if (state === "preparing") {
      vi.mocked(createImageBitmap).mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    }
    await paste("Aurora B", ["png"], undefined, state === "preparing");
    if (state === "preparing") await vi.waitFor(() => expect(finish).toBeDefined());
    commandMock.mockRejectedValueOnce(new LauncherError("assistant.imageRefused"));
    await act(async () => buttonByText("Use Auto in this chat").click());
    expect(calls()[1]).toMatchObject({ prompt: "Aurora A", images: calls()[0].images });
    expect(field().value).toBe("Aurora A\n\nAurora B");
    if (state === "preparing") {
      expect.soft(sendButton().disabled).toBe(true);
      await act(async () => {
        finish({ width: 16, height: 16, close: vi.fn() } as unknown as ImageBitmap);
      });
      await waitForImages();
    }
    expect(draft()).toHaveLength(2);
    await act(async () => sendButton().click());
    expect(calls()[2].images).toHaveLength(2);
  });

  it("never silently drops images when two full Aurora drafts meet after retry", async () => {
    await renderDialog();
    await paste("Aurora A", ["png", "png", "png", "png"]);
    commandMock.mockResolvedValueOnce("chat").mockRejectedValueOnce(new LauncherError("assistant.unsupportedEffort"));
    await act(async () => sendButton().click());
    await paste("Aurora B");
    commandMock.mockRejectedValueOnce(new LauncherError("assistant.imageRefused"));
    await act(async () => buttonByText("Use Auto in this chat").click());
    expect(draft()).toHaveLength(5);
    expect(sendButton().disabled).toBe(true);
    expect(document.body.textContent).toContain("4 images");
    await act(async () => document.querySelector<HTMLButtonElement>('button[aria-label="Remove image 1"]')!.click());
    expect(sendButton().disabled).toBe(false);
  });

  it("restores the original Aurora text including whitespace after a refusal", async () => {
    await renderDialog();
    await paste();
    commandMock.mockResolvedValueOnce("chat").mockRejectedValueOnce(new LauncherError("assistant.imageRefused"));
    await askTyped("  Aurora\n\n");
    expect(field().value).toBe("  Aurora\n\n");
    expect(calls()[0].prompt).toBe("Aurora");
  });

  it.each(["reply", "refusal"])("holds an Aurora image %s until the exit handoff fails", async outcome => {
    await renderDialog();
    let finish!: () => void;
    commandMock.mockResolvedValueOnce("chat").mockImplementationOnce(() => new Promise((resolve, reject) => {
      finish = () => outcome === "reply"
        ? resolve({ ...sessionMeta, reply: "Aurora answer", pendingApprovals: [], traces: [] })
        : reject(new LauncherError("assistant.imageRefused"));
    }));
    await paste("Aurora");
    await act(async () => sendButton().click());
    const restore = freezeForExit();
    try {
      await act(async () => finish());
      expect(document.body.textContent).not.toContain("Aurora answer");
      expect(document.querySelector(".vx-assistant-message--user")).not.toBeNull();
    } finally {
      await act(async () => restore());
    }
    if (outcome === "reply") expect(document.body.textContent).toContain("Aurora answer");
    else expect(draft()).toHaveLength(1);
  });

  it("cancels an Aurora image turn and ignores a late refusal after Clear", async () => {
    await renderDialog();
    let reject!: (reason: unknown) => void;
    commandMock.mockResolvedValueOnce("chat").mockImplementationOnce(() => new Promise((_resolve, fail) => { reject = fail; }));
    await paste("Aurora");
    await act(async () => sendButton().click());
    expect(calls()[0].images).toHaveLength(1);
    await act(async () => buttonByText("Clear").click());
    expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "chat" });
    await typeMessage("New draft");
    await act(async () => reject(new LauncherError("assistant.imageRefused")));
    expect(field().value).toBe("New draft");
    expect(draft()).toHaveLength(0);
    expect(document.querySelector(".vx-assistant-message--user")).toBeNull();
  });

  it("does not send an Aurora image while it is still decoding", async () => {
    await renderDialog();
    let reject!: () => void;
    vi.mocked(createImageBitmap).mockImplementationOnce(() => new Promise((_resolve, fail) => { reject = fail; }));
    await paste("Aurora", ["png"], undefined, true);
    await vi.waitFor(() => expect(reject).toBeDefined());
    expect(sendButton().disabled).toBe(true);
    await act(async () => {
      field().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(calls()).toHaveLength(0);
    await act(async () => reject());
    expect(document.body.textContent).toContain("Couldn’t read this image");
    expect(sendButton().disabled).toBe(false);
  });

  it("rejects an oversized Aurora PNG before decoding its pixels", async () => {
    await renderDialog();
    const header = new Uint8Array([137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,39,16,0,0,39,16]);
    await paste("Aurora", ["png"], header);
    expect(createImageBitmap).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain("64 megapixels");
    expect(field().value).toBe("Aurora");
    expect(draft()).toHaveLength(0);
  });

  it.each([
    ["gif", [...headers.gif.slice(0, 6), 16, 39, 16, 39]],
    ["jpeg", [...headers.jpeg.slice(0, 13), 39, 16, 39, 16, 1, 1, 17, 0]],
    ["webp", [...headers.webp.slice(0, 24), 15, 39, 0, 15, 39, 0]],
    ["webp", [...headers.webp.slice(0, 15), 32, 10, 0, 0, 0, 0, 0, 0, 157, 1, 42, 16, 39, 16, 39]],
    ["webp", [...headers.webp.slice(0, 15), 76, 5, 0, 0, 0, 47, 255, 255, 255, 15]],
  ] as const)("checks the Aurora %s header before allocating a bitmap", async (type, header) => {
    await renderDialog();
    await paste("", [type], new Uint8Array(header));
    expect(createImageBitmap).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain("64 megapixels");
  });

  it("does not pass an unreadable Aurora header to the decoder", async () => {
    await renderDialog();
    await paste("", ["jpeg"], new Uint8Array([255, 216, 255, 225, 0, 1]));
    expect(createImageBitmap).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain("Couldn’t read this image");
  });

  it("rejects unsupported Aurora files without swallowing ordinary text", async () => {
    await renderDialog();
    await paste("Aurora", ["svg+xml"]);
    expect(field().value).toBe("Aurora");
    expect(draft()).toHaveLength(0);
    expect(document.body.textContent).toContain("PNG");
    expect(createImageBitmap).not.toHaveBeenCalled();
  });
});

describe("AssistantDialog", () => {
  it("shows unconfigured guidance and opens Assistant settings on Configure Lumen", async () => {
    commandMock.mockResolvedValueOnce(
      statusFixture({ apiKeyConfigured: false, model: "", ready: false }),
    );
    const onOpenChange = vi.fn();
    const onConfigure = vi.fn();
    await renderDialog({ onOpenChange, onConfigure });

    expect(document.body.textContent).toContain("Model not configured");
    expect(document.querySelector(".vx-assistant-status")?.textContent).toContain("Model not configured");
    expect(sendButton().disabled).toBe(true);
    await act(async () => buttonByText("Configure Lumen").click());
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(onConfigure).toHaveBeenCalledTimes(1);
  });

  it("keeps the service and model in the header and the readiness, context and tool count in the strip", async () => {
    commandMock.mockResolvedValueOnce(statusFixture());
    await renderDialog();
    const headerMeta = document.querySelector<HTMLElement>(".vx-dialog__header p")!;
    // An empty address is OpenAI's own, so the service is named.
    expect(headerMeta.textContent).toBe("OpenAI gpt-4o-mini");
    const status = document.querySelector<HTMLElement>(".vx-assistant-status")!;
    expect(status.textContent).toBe("Ready");
    expect(status.querySelector(".vx-status-mark")).not.toBeNull();
    const context = document.querySelector<HTMLElement>(".vx-assistant-context")!;
    expect([...context.children].map((part) => part.textContent)).toEqual([
      "Asks before changes",
      "2 tools",
    ]);
    expect(document.querySelector(".vx-assistant-warning")).toBeNull();

    await act(async () => root.unmount());
    root = createRoot(container);
    commandMock.mockResolvedValueOnce(statusFixture({ model: "", ready: false, baseUrl: "https://llm.example.test/v1" }));
    await renderDialog();
    expect(document.querySelector(".vx-assistant-status")?.textContent).toBe("Model not configured");
    expect(document.querySelector(".vx-assistant-status .vx-status-mark")?.getAttribute("data-state")).toBe("warning");
    // An address of no listed service keeps its API format.
    expect(document.querySelector(".vx-dialog__header p")?.textContent).toBe("OpenAI-compatible");

    await act(async () => root.unmount());
    root = createRoot(container);
    commandMock.mockResolvedValueOnce(statusFixture({ model: "deepseek-flash", baseUrl: "https://api.deepseek.com/v1" }));
    await renderDialog();
    expect(document.querySelector(".vx-dialog__header p")?.textContent).toBe("DeepSeek deepseek-flash");
  });

  it("shows the current page and instance in the context strip and follows a page change", async () => {
    appBody = document.createElement("div");
    appBody.className = "vx-app-body";
    appBody.dataset.currentPage = "library";
    const instanceName = document.createElement("span");
    instanceName.className = "vx-topbar__instance-name";
    instanceName.textContent = "Fabric Test";
    appBody.append(instanceName);
    document.body.append(appBody);
    commandMock.mockResolvedValue(statusFixture());
    await renderDialog();
    const context = document.querySelector<HTMLElement>(".vx-assistant-context")!;
    expect(context.textContent).toContain("Page: Library");
    expect(context.textContent).toContain("Instance: Fabric Test");

    await act(async () => {
      appBody!.dataset.currentPage = "settings";
      await Promise.resolve();
    });
    await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 0)); });
    expect(document.querySelector(".vx-assistant-context")?.textContent).toContain("Page: Settings");
    expect(document.querySelector(".vx-assistant-context")?.textContent).toContain("Instance: Fabric Test");
  });

  it("fills the composer from a starter prompt without sending it", async () => {
    commandMock.mockResolvedValueOnce(statusFixture());
    await renderDialog();
    const prompt = document.querySelectorAll<HTMLButtonElement>(".vx-assistant-prompts button")[0];
    await act(async () => prompt.click());
    const textarea = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message for Lumen"]')!;
    expect(textarea.value).toBe("Summarize my instances and installed versions.");
    expect(document.activeElement).toBe(textarea);
    expect(commandMock).toHaveBeenCalledTimes(1);
    expect(commandMock).toHaveBeenCalledWith("get_assistant_status");
    expect(sendButton().disabled).toBe(false);
  });

  it("handles tool traces and Controlled-mode approval confirmation", async () => {
    const onMutated = vi.fn(async () => {});
    const notesCall: PendingToolCall = {
      id: "call_write_1",
      name: "update_instance_notes",
      arguments: { instanceId: "inst-1", notes: "Modded 1.21" },
      description: "Update the notes and/or category metadata of a registered instance.",
      details: [
        { field: "instance", value: "Fabric Test / 1.21.1 / fabric 0.16.5", unresolved: false },
        { field: "notes", value: "Modded 1.21", unresolved: false },
      ],
      unresolved: false,
      reason: "controlled",
    };
    const pendingTurn: AssistantTurnResponse = {
      reply: "I can update the instance notes for you.",
      traces: [
        {
          id: "t1",
          name: "list_instances",
          arguments: {},
          tier: "readOnly",
          status: "executed",
          summary: "{\"count\":1}",
        },
      ],
      pendingApprovals: [notesCall],
      ...sessionMeta, handle: "approve",
      model: "gpt-4o-mini",
      provider: "openai",
    };
    const approvedTurn: AssistantTurnResponse = {
      reply: "Updated notes for Fabric Test.",
      traces: [
        {
          id: "call_write_1",
          name: "update_instance_notes",
          arguments: { instanceId: "inst-1", notes: "Modded 1.21" },
          tier: "controlled",
          status: "approved",
          summary: "{\"notes\":\"Modded 1.21\"}",
        },
      ],
      pendingApprovals: [],
      ...sessionMeta, handle: null,
      model: "gpt-4o-mini",
      provider: "openai",
    };

    commandMock.mockImplementation(async (name) => {
      if (name === "open_assistant_session") return "session";
      if (name === "get_assistant_status") return statusFixture();
      if (name === "assistant_chat") return pendingTurn;
      if (name === "resume_assistant_turn") return approvedTurn;
      return null;
    });

    await renderDialog({ onMutated });
    await askStarter();

    expect(document.body.textContent).toContain("List instances");
    expect(document.body.textContent).toContain("Approve Lumen action");
    expect(document.body.textContent).toContain("Update instance notes");
    expect(document.body.textContent).not.toContain("list_instances");
    expect(onMutated).not.toHaveBeenCalled();

    // Resolved details come first with translated labels; raw arguments stay in a closed disclosure.
    const card = document.querySelector<HTMLElement>('[data-testid="lumen-approval"]')!;
    const rows = [...card.querySelectorAll(".vx-assistant-approval__details > div")].map((row) => [
      row.querySelector("dt")?.textContent,
      row.querySelector("dd")?.textContent,
    ]);
    expect(rows).toEqual([
      ["Instance", "Fabric Test / 1.21.1 / fabric 0.16.5"],
      ["Notes", "Modded 1.21"],
    ]);
    const technical = card.querySelector<HTMLDetailsElement>("details.vx-assistant-approval__technical")!;
    expect(technical.open).toBe(false);
    expect(technical.querySelector("summary")?.textContent).toBe("Technical details");
    expect(technical.textContent).toContain("instanceId");
    // The raw tool identifier moves out of the heading into the technical disclosure.
    expect(card.querySelector(".vx-assistant-approval__head")?.textContent).toBe("Update instance notes");
    expect(technical.querySelector(".vx-assistant-approval__tool-id")?.textContent).toBe("update_instance_notes");
    expect(document.querySelector(".vx-assistant-trace .vx-assistant-trace__name")?.getAttribute("title")).toBe("list_instances");
    expect(card.querySelector('[role="note"]')).toBeNull();
    expect(card.querySelector('input[type="checkbox"]')).toBeNull();

    // Focus lands on the card heading so a stray Enter or Space cannot approve.
    const heading = card.querySelector("h3")!;
    expect(document.activeElement).toBe(heading);
    expect(heading.tabIndex).toBe(-1);
    expect(card.getAttribute("role")).toBe("region");
    expect(card.getAttribute("aria-labelledby")).toBe(heading.id);

    await act(async () => buttonByText("Approve and run").click());
    expect(commandMock).toHaveBeenLastCalledWith("resume_assistant_turn", {
      streamId: expect.any(String), request: { sessionId: "session", handle: "approve", approved: ["call_write_1"], denied: [] },
    });
    expect(document.body.textContent).toContain("Updated notes for Fabric Test.");
    expect(onMutated).toHaveBeenCalledTimes(1);
  });

  it("displays proactive wake banner and auto-sends crash diagnostic prompt once", async () => {
    const onConsumeWake = vi.fn();
    commandMock.mockImplementation(async (name) => {
      if (name === "get_assistant_status") return statusFixture();
      if (name === "open_assistant_session") return "wake";
      if (name === "assistant_wake") {
        return {
          reply: "Crash caused by missing Fabric API dependency.",
          traces: [],
          pendingApprovals: [],
          ...sessionMeta, handle: null,
          model: "gpt-4o-mini",
          provider: "openai",
        } satisfies AssistantTurnResponse;
      }
      return null;
    });
    await renderDialog({
      wakeRequest: {
        id: 1,
        reason: "Lumen woke automatically: Modded 1.21 exited abnormally (exit code 1).",
        prompt: "Diagnose the crash for Modded 1.21",
        crashInstanceId: "modded",
        autoSend: true,
      },
      onConsumeWake,
    });
    expect(document.querySelector('[data-testid="lumen-wake-banner"]')?.textContent).toContain("exit code 1");
    expect(onConsumeWake).toHaveBeenCalledTimes(1);
    expect(commandMock).toHaveBeenCalledWith("assistant_wake", { streamId: expect.any(String), request: { sessionId: "wake", prompt: "Diagnose the crash for Modded 1.21", crashInstance: "modded" } });
    expect(commandMock).toHaveBeenCalledWith("open_assistant_session", { profileId: "p", revision: 7, wake: true });
    expect(document.body.textContent).toContain("Crash caused by missing Fabric API dependency.");
  });

  it("keeps a running wake going when closed and shows its reply on reopening", async () => {
    let finish!: (value: AssistantTurnResponse) => void;
    commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("wake")
      .mockImplementationOnce(() => new Promise((resolve) => { finish = resolve as typeof finish; }));
    await renderDialog({ wakeRequest: { id: 3, reason: "Crash", prompt: "Diagnose it", autoSend: true } });
    await renderDialog({ open: false });
    await act(async () => finish({
      reply: "Late diagnostic", traces: [], pendingApprovals: [], ...sessionMeta, handle: null, model: "m", provider: "openai",
    }));
    commandMock.mockResolvedValue(statusFixture());
    await renderDialog({});
    expect(commandMock).not.toHaveBeenCalledWith("cancel_assistant_session", expect.anything());
    expect(document.body.textContent).toContain("Late diagnostic");
  });

  it("grows to the window and back with the maximize button", async () => {
    commandMock.mockResolvedValue(statusFixture());
    await renderDialog();
    const dialog = document.querySelector<HTMLElement>(".vx-assistant-dialog")!;
    const toggle = () => document.querySelector<HTMLButtonElement>(".vx-assistant-dialog .vx-dialog__header-actions button[aria-pressed]")!;
    expect(dialog.classList.contains("vx-assistant-dialog--maximized")).toBe(false);
    expect(toggle().getAttribute("aria-label")).toBe("Maximize");
    await act(async () => toggle().click());
    expect(dialog.classList.contains("vx-assistant-dialog--maximized")).toBe(true);
    expect(toggle().getAttribute("aria-pressed")).toBe("true");
    expect(toggle().getAttribute("aria-label")).toBe("Restore");
    // It stays large when closed and opened again.
    await renderDialog({ open: false });
    await renderDialog();
    expect(dialog.classList.contains("vx-assistant-dialog--maximized")).toBe(true);
    await act(async () => toggle().click());
    expect(dialog.classList.contains("vx-assistant-dialog--maximized")).toBe(false);
  });

  it("keeps a message the user had not sent when a crash wakes Lumen", async () => {
    commandMock.mockImplementation(async (name) => {
      if (name === "get_assistant_status") return statusFixture();
      if (name === "open_assistant_session") return "wake";
      if (name === "assistant_wake") {
        return { reply: "Read the log.", traces: [], pendingApprovals: [], ...sessionMeta, handle: null, model: "m", provider: "openai" } satisfies AssistantTurnResponse;
      }
      return null;
    });
    const field = () => document.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message for Lumen"]')!;
    await renderDialog({});
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(field(), "Which shader fits?");
      field().dispatchEvent(new Event("input", { bubbles: true }));
    });
    await renderDialog({ wakeRequest: { id: 3, reason: "Crash", prompt: "Diagnose the crash", autoSend: true } });
    expect(document.body.textContent).toContain("Read the log.");
    expect(field().value).toBe("Which shader fits?");
    await renderDialog({ wakeRequest: { id: 4, reason: "Crash", prompt: "Diagnose it again", autoSend: false } });
    expect(field().value).toBe("Which shader fits?\n\nDiagnose it again");
  });

  it("lets the user allow calls one by one and sends the rest as denied", async () => {
    const call = (id: string, name: string, overrides: Partial<PendingToolCall> = {}): PendingToolCall => ({
      id,
      name,
      arguments: { instanceId: "inst-1" },
      description: "",
      details: [{ field: "instance", value: "Fabric Test / 1.21.1", unresolved: false }],
      unresolved: false,
      reason: "alwaysAsk",
      ...overrides,
    });
    const calls = [
      call("c_install", "install_modrinth_resource", {
        details: [
          { field: "instance", value: "Fabric Test / 1.21.1", unresolved: false },
          { field: "project", value: "Sodium (sodium)", unresolved: false },
          { field: "resourceVersion", value: "Totally Sodium (9.9.9)", unresolved: true },
        ],
        unresolved: true,
      }),
      call("c_save", "save_multiplayer_server"),
      call("c_loader", "change_instance_loader"),
    ];
    const pendingTurn: AssistantTurnResponse = {
      reply: "These need your approval.",
      traces: [],
      pendingApprovals: calls,
      ...sessionMeta, handle: "approve",
      model: "gpt-4o-mini",
      provider: "openai",
    };
    const doneTurn: AssistantTurnResponse = {
      reply: "Saved the server only.",
      traces: [],
      pendingApprovals: [],
      ...sessionMeta, handle: null,
      model: "gpt-4o-mini",
      provider: "openai",
    };
    commandMock.mockImplementation(async (name) => {
      if (name === "open_assistant_session") return "session";
      if (name === "get_assistant_status") return statusFixture({ permission: "fullAccess" });
      if (name === "assistant_chat") return pendingTurn;
      if (name === "resume_assistant_turn") return doneTurn;
      return null;
    });

    await renderDialog();
    await askStarter();

    const card = document.querySelector<HTMLElement>('[data-testid="lumen-approval"]')!;
    expect(card.textContent).toContain("Full access still asks before these actions.");
    expect(card.textContent).toContain("This kind of action always asks first.");
    expect(document.activeElement).toBe(card.querySelector("h3"));
    expect([...document.querySelectorAll("button")].some((item) => item.textContent?.trim() === "Approve and run")).toBe(false);

    const install = card.querySelector<HTMLElement>('[data-call-id="c_install"]')!;
    expect(install.querySelector('[role="note"]')?.textContent).toBe(
      "Some details could not be confirmed. Check the technical details before you approve.",
    );
    const flagged = install.querySelector('[data-unresolved="true"]')!;
    expect(flagged.querySelector("dt")?.textContent).toBe("Version");
    expect(flagged.textContent).toContain("not confirmed");
    expect(card.querySelector('[data-call-id="c_save"] [role="note"]')).toBeNull();

    const boxes = [...card.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')];
    expect(boxes).toHaveLength(3);
    expect(boxes.every((box) => !box.checked)).toBe(true);
    expect(buttonByText("Run selected").disabled).toBe(true);

    const saveBox = card.querySelector<HTMLInputElement>('[data-call-id="c_save"] input[type="checkbox"]')!;
    await act(async () => saveBox.click());
    expect(saveBox.checked).toBe(true);
    expect(buttonByText("Run selected").disabled).toBe(false);

    await act(async () => buttonByText("Run selected").click());
    expect(commandMock).toHaveBeenLastCalledWith("resume_assistant_turn", {
      streamId: expect.any(String), request: { sessionId: "session", handle: "approve", approved: ["c_save"], denied: ["c_install", "c_loader"] },
    });
    expect(document.body.textContent).toContain("Saved the server only.");
  });

  it("denies every pending call with Deny all and never sends a wake flag for typed prompts", async () => {
    const calls: PendingToolCall[] = ["a", "b"].map((id) => ({
      id,
      name: "update_instance_notes",
      arguments: { instanceId: "inst-1", notes: id },
      description: "",
      details: [],
      unresolved: false,
      reason: "limit",
    }));
    commandMock.mockImplementation(async (name) => {
      if (name === "open_assistant_session") return "session";
      if (name === "get_assistant_status") return statusFixture({ permission: "fullAccess" });
      if (name === "assistant_chat" || name === "resume_assistant_turn") {
        const resumed = name === "resume_assistant_turn";
        return {
          ...sessionMeta,
          reply: resumed ? "Nothing changed." : "More changes need approval.",
          traces: [],
          pendingApprovals: resumed ? [] : calls,
          handle: resumed ? null : "approve",
          model: "gpt-4o-mini",
          provider: "openai",
        } satisfies AssistantTurnResponse;
      }
      return null;
    });

    await renderDialog({ wakeRequest: { id: 7, reason: "Check this", prompt: "Look at my crash", autoSend: false } });
    const textarea = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message for Lumen"]')!;
    expect(textarea.value).toBe("Look at my crash");
    await act(async () => sendButton().click());
    expect(commandMock).toHaveBeenCalledWith("assistant_chat", {
      streamId: expect.any(String), request: { sessionId: "session", prompt: "Look at my crash" },
    });
    expect(document.body.textContent).toContain("Lumen already made several changes for this message");

    await act(async () => buttonByText("Deny all").click());
    expect(commandMock).toHaveBeenLastCalledWith("resume_assistant_turn", {
      streamId: expect.any(String), request: { sessionId: "session", handle: "approve", approved: [], denied: ["a", "b"] },
    });
    const lastRequest = (commandMock.mock.lastCall?.[1] as { request: Record<string, unknown> }).request;
    expect(lastRequest).not.toHaveProperty("wake");
    expect(document.body.textContent).toContain("Nothing changed.");
  });

  describe("Rust-owned sessions", () => {
    const answer = (reply: string, traces: AssistantTurnResponse["traces"] = []): AssistantTurnResponse => ({
      ...sessionMeta, reply, traces, pendingApprovals: [], handle: null, model: "m", provider: "openai",
    });
    const requests = () => commandMock.mock.calls.filter(([name]) => name === "assistant_chat").map(([, args]) => args?.request);
    const transcript = () => document.querySelector(".vx-threads__slot:not([inert]) .vx-assistant-transcript")?.textContent;

    describe("Aurora crash repair", () => {
      const crash = { id: 9, instanceId: "aurora-id", crashInstanceId: "aurora-id", autoSend: true, prompt: 'Check instanceId "aurora-id"' };
      const diagnosis = {
        ...answer("Aurora needs a dependency."), sessionId: "wake", repairInstanceId: "aurora-id", wakeContextAvailable: true,
      };
      const field = () => document.querySelector<HTMLTextAreaElement>(".vx-threads__slot:not([inert]) .vx-assistant-composer textarea")!;
      const repair = () => document.querySelector<HTMLButtonElement>(".vx-threads__slot:not([inert]) .vx-assistant-message--assistant .vx-assistant-repair button");
      function setup(response: Partial<AssistantTurnResponse> = {}) {
        const context: lumen.LumenContextValue = {
          managed: true, configured: true, proactive: true, open: true, status: statusFixture(),
          writableInstanceId: "aurora-id", wakeRequest: null, refreshStatus: vi.fn(async () => null),
          openLumen: vi.fn(), closeLumen: vi.fn(), consumeWakeRequest: vi.fn(),
        };
        const spy = vi.spyOn(lumen, "useLumen").mockReturnValue(context);
        onTestFinished(() => spy.mockRestore());
        commandMock.mockImplementation(async (name, args) => {
          if (name === "open_assistant_session") return args?.wake ? "wake" : "chat";
          if (name === "assistant_wake") return { ...diagnosis, ...response };
          if (name === "assistant_chat") return { ...diagnosis, sessionId: "chat" };
          return null;
        });
        return (patch: Partial<lumen.LumenContextValue>) => spy.mockReturnValue({ ...context, ...patch });
      }

      it("offers a draft only, then sends the player's edit as a single wake follow-up", async () => {
        setup();
        await renderDialog({ wakeRequest: crash });
        expect(repair()?.textContent).toBe("Help me fix this");
        expect(transcript()).not.toContain("aurora-id");
        expect(document.activeElement).not.toBe(repair());
        expect(field().value).toBe("");
        const calls = commandMock.mock.calls.length;
        await act(async () => repair()!.click());
        expect(commandMock.mock.calls).toHaveLength(calls);
        expect(document.activeElement).toBe(field());
        expect(repair()).toBeNull();
        const draft = field().value;
        expect(draft).toContain("instance that crashed");
        expect(draft).toContain("smallest fix");
        expect(draft).toContain("Don’t start the game or duplicate backups");
        expect(draft).not.toContain("aurora-id");
        await askTyped(draft + " Ask me first.");
        expect(requests()).toEqual([{ sessionId: "chat", afterWake: "wake", prompt: draft + " Ask me first." }]);
        expect(repair()).toBeNull();
      });

      it.each([
        ["missing hint", { repairInstanceId: undefined }],
        ["different instance", { repairInstanceId: "other" }],
        ["wrong session", { sessionId: "other" }],
        ["missing context", { wakeContextAvailable: false }],
        ["ended session", { sessionEnded: true }],
        ["empty reply", { reply: " " }],
        ["cutoff", { error: { code: "assistant.replyTruncated", params: {} } }],
        ["pending handle", { handle: "pending" }],
        ["pending approval", { pendingApprovals: [{
          id: "a", name: "update_instance_notes", reason: "controlled", description: "", details: [], unresolved: false, arguments: {},
        }] }],
        ["failed trace", { traces: [{
          id: "c", name: "diagnose_instance", arguments: {}, tier: "readOnly", status: "error", summary: "Failed",
        }] }],
      ] satisfies [string, Partial<AssistantTurnResponse>][])("withholds the action on %s", async (_, patch) => {
        setup(patch);
        await renderDialog({ wakeRequest: crash });
        expect(repair()).toBeNull();
        expect(requests()).toEqual([]);
      });

      it("ignores prompt text and hints on ordinary chat, help wakes and mismatched crashes", async () => {
        setup();
        await renderDialog();
        await askTyped(crash.prompt);
        expect(repair()).toBeNull();
        await renderDialog({ wakeRequest: { ...crash, crashInstanceId: undefined } });
        expect(repair()).toBeNull();
        await renderDialog({ wakeRequest: { ...crash, id: 10, crashInstanceId: "other" } });
        expect(repair()).toBeNull();
      });

      it("does not overwrite an earlier draft or restore an action after manual input", async () => {
        setup();
        await renderDialog();
        await typeMessage("  My draft  ");
        await renderDialog({ wakeRequest: crash });
        const tabs = document.querySelectorAll<HTMLButtonElement>(".vx-threads__tab");
        expect(tabs).toHaveLength(2);
        expect(field().value).toBe("");
        await act(async () => tabs[0].click());
        expect(field().value).toBe("  My draft  ");
        expect(repair()).toBeNull();
        await typeMessage("");
        expect(repair()).toBeNull();
        await renderDialog({ wakeRequest: { ...crash, id: 10 } });
        expect(repair()).not.toBeNull();
        await typeMessage(" ");
        await typeMessage("");
        expect(repair()).toBeNull();
        expect(requests()).toEqual([]);
      });

      it("does not revive a late answer after changing instances and returning", async () => {
        const change = setup();
        let resolve!: (reply: AssistantTurnResponse) => void;
        const pending = new Promise<AssistantTurnResponse>(done => { resolve = done; });
        commandMock.mockResolvedValueOnce("wake").mockReturnValueOnce(pending);
        await renderDialog({ wakeRequest: crash });
        change({ writableInstanceId: "another" });
        await renderDialog();
        change({});
        await renderDialog();
        await act(async () => resolve(diagnosis));
        expect(transcript()).toContain(diagnosis.reply);
        expect(repair()).toBeNull();
      });

      it.each([
        ["permission", { status: statusFixture({ permission: "readOnly" }) }],
        ["profile", { status: statusFixture({ revision: 8 }) }],
        ["selection", { writableInstanceId: "another" }],
        ["missing instance", { writableInstanceId: undefined }],
      ] satisfies [string, Partial<lumen.LumenContextValue>][])("drops the unchanged suggestion on %s changes", async (_, patch) => {
        const change = setup();
        await renderDialog({ wakeRequest: crash });
        await act(async () => repair()!.click());
        change(patch);
        await renderDialog();
        expect(field().value).toBe("");
        change({});
        await renderDialog();
        expect(repair()).toBeNull();
        expect(sendButton().disabled).toBe(true);
        expect(requests()).toEqual([]);
      });

      it("clears a suggestion with the conversation but preserves typed drafts", async () => {
        setup();
        await renderDialog({ wakeRequest: crash });
        await act(async () => repair()!.click());
        await act(async () => buttonByText("Clear").click());
        expect(field().value).toBe("");
        await renderDialog({ wakeRequest: { ...crash, id: 10 } });
        await act(async () => repair()!.click());
        await typeMessage("My own text");
        await act(async () => buttonByText("Clear").click());
        expect(field().value).toBe("My own text");
        expect(requests()).toEqual([]);
      });

      it("does not put an unchanged suggestion back into a new chat after the wake expires", async () => {
        setup();
        await renderDialog({ wakeRequest: crash });
        await act(async () => repair()!.click());
        commandMock.mockResolvedValueOnce("chat").mockRejectedValueOnce(new LauncherError("assistant.invalidSession"));
        await act(async () => sendButton().click());
        expect(requests()).toEqual([{ sessionId: "chat", afterWake: "wake", prompt: expect.stringContaining("smallest fix") }]);
        expect(repair()).toBeNull();
        expect(field().value).toBe("");
      });

      it("cannot send an expired suggestion into an unrelated fresh chat", async () => {
        setup();
        await renderDialog({ wakeRequest: crash });
        await act(async () => repair()!.click());
        const clock = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 30 * 60_000);
        onTestFinished(() => clock.mockRestore());
        await act(async () => sendButton().click());
        expect(requests()).toEqual([]);
        expect(field().value).toBe("");
      });
    });

    it("shows Aurora before the command settles, then commits only the final answer", async () => {
      let finish!: (v: AssistantTurnResponse) => void;
      const pending = new Promise<AssistantTurnResponse>(resolve => { finish = resolve; });
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session").mockReturnValueOnce(pending);
      await renderDialog();
      await askStarter();
      const streamId = commandMock.mock.calls.find(([name]) => name === "assistant_chat")?.[1]?.streamId;
      expect(streamId).toEqual(expect.any(String));
      const send = (seq: number, text: string, override = {}) => act(async () => {
        tauriEvents.emit("lumen://answer", { sessionId: "session", streamId, seq, text, ...override });
      });
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      onTestFinished(() => { vi.useRealTimers(); });
      await send(1, "**Aurora**");
      const preview = () => document.querySelector("[data-answer-preview]");
      expect(preview()?.querySelector("strong")?.textContent).toBe("Aurora");
      await send(3, "**Aurora** 正在生成");
      await send(2, "late");
      await send(4, "another session", { sessionId: "other" });
      await send(5, "another request", { streamId: "other" });
      expect(preview()?.textContent).not.toContain("正在生成");
      await act(async () => { vi.advanceTimersByTime(200); });
      expect(preview()?.textContent).toContain("Aurora 正在生成");
      await send(6, "");
      expect(preview()).toBeNull();
      await send(7, "Aurora 最终");
      await send(8, "Aurora 最终 pending");
      await act(async () => finish(answer("Aurora 最终回复", [
        { id: "c", name: "list_instances", arguments: {}, tier: "readOnly", status: "executed", summary: "" },
      ])));
      await act(async () => { vi.advanceTimersByTime(200); });
      expect(preview()).toBeNull();
      expect(transcript()).not.toContain("pending");
      expect(document.querySelectorAll(".vx-assistant-message--assistant")).toHaveLength(1);
      expect(transcript()).toContain("Aurora 最终回复");
      const body = document.querySelector("[data-streamed] .vx-assistant-message__body");
      expect(body?.textContent).toBe("Aurora 最终回复");
      expect(body?.closest("[inert]")).toBeNull();
      expect(body?.nextElementSibling?.classList.contains("vx-assistant-traces")).toBe(true);
      expect(tauriEvents.count("lumen://answer")).toBe(0);
    });

    it("drops the Aurora preview and listener immediately when Clear stops a turn", async () => {
      let finish!: (v: AssistantTurnResponse) => void;
      const pending = new Promise<AssistantTurnResponse>(resolve => { finish = resolve; });
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session").mockReturnValueOnce(pending);
      await renderDialog();
      await askStarter();
      const streamId = commandMock.mock.calls.find(([name]) => name === "assistant_chat")?.[1]?.streamId;
      const emit = (seq: number, text: string) => tauriEvents.emit("lumen://answer", { sessionId: "session", streamId, seq, text });
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      onTestFinished(() => { vi.useRealTimers(); });
      await act(async () => { emit(1, "Aurora"); emit(2, "Aurora pending"); });
      expect(transcript()).toContain("Aurora");
      expect(transcript()).not.toContain("pending");
      await act(async () => document.querySelector<HTMLButtonElement>(".vx-assistant-composer__actions button")!.click());
      expect(tauriEvents.count("lumen://answer")).toBe(0);
      commandMock.mockResolvedValueOnce("new-session").mockResolvedValueOnce(answer("New reply"));
      await askTyped("New conversation");
      await act(async () => {
        emit(3, "Aurora late");
        finish(answer("Aurora ended"));
        vi.advanceTimersByTime(200);
      });
      expect(transcript()).not.toContain("Aurora");
      expect(transcript()).toContain("New reply");
      expect(document.querySelector("[data-answer-preview]")).toBeNull();
    });

    it("reads the reply's Markdown and shows the player's own words as typed", async () => {
      commandMock.mockImplementation(async (name) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return "session";
        if (name === "assistant_chat") {
          return answer("已安装 **17 个版本**：\n\n| 版本 | 加载器 |\n|---|---|\n| 元素觉醒1.4.6 | Forge 47.4.22 |\n\n第一行\n第二行");
        }
        return null;
      });
      await renderDialog();
      await askTyped("**mine** stays");
      const reply = document.querySelector(".vx-assistant-message--assistant .vx-assistant-message__body")!;
      expect(reply.querySelector("strong")?.textContent).toBe("17 个版本");
      expect([...reply.querySelectorAll("th")].map((cell) => cell.textContent)).toEqual(["版本", "加载器"]);
      expect(reply.querySelector("td")?.textContent).toBe("元素觉醒1.4.6");
      expect(reply.textContent).not.toContain("|");
      expect(reply.querySelectorAll("br")).toHaveLength(1);
      const mine = document.querySelector(".vx-assistant-message--user .vx-assistant-message__body")!;
      expect(mine.textContent).toBe("**mine** stays");
      expect(mine.querySelector("strong")).toBeNull();
    });

    it("refreshes after a cancelled in-flight request rejects without traces", async () => {
      let fail!: (cause: unknown) => void;
      const onMutated = vi.fn(async () => {});
      commandMock.mockResolvedValueOnce(statusFixture({ permission: "fullAccess" })).mockResolvedValueOnce("session")
        .mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }));
      await renderDialog({ onMutated });
      await askStarter();
      await renderDialog({ onMutated, open: false });
      await act(async () => fail({ code: "assistant.invalidSession" }));
      expect(onMutated).toHaveBeenCalledTimes(1);
    });

    it("keeps both sides of an ordinary Aurora conversation out of the notification", async () => {
      commandMock.mockImplementation(async name => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return "Aurora";
        if (name === "assistant_chat") return answer("Private reply");
        return null;
      });
      await renderDialog({ notificationsEnabled: true, locale: "zh-CN" });
      await askTyped("Private question");
      expect(commandMock.mock.calls.filter(([name]) => name === "show_notification")).toEqual([
        ["show_notification", { id: "reply-1", title: "Lumen 已回复", body: "点击查看" }],
      ]);
    });

    it("notifies once per approval or answer and opens only a surviving Aurora thread", async () => {
      commandMock.mockImplementation(async name => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return "Aurora";
        if (name === "assistant_chat") return { ...answer("Private reply"), handle: "Aurora", pendingApprovals: [{
          id: "edit", name: "update_instance_notes", arguments: {}, details: [], unresolved: false,
        }] };
        if (name === "assistant_wake") return answer("Private diagnosis");
        return null;
      });
      const open = vi.fn();
      await renderDialog({ notificationsEnabled: true, onOpenChange: open });
      await askTyped("Private question");
      await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="New conversation"]')!.click());
      await renderDialog({ notificationsEnabled: true, onOpenChange: open, wakeRequest: {
        id: 1, prompt: "Private request", autoSend: true, crashInstanceId: "aurora", instanceName: "Aurora",
      } });
      expect(commandMock.mock.calls.filter(([name]) => name === "show_notification").map(([, args]) => args)).toEqual([
        { id: "approval-1", title: "Lumen needs your approval", body: "Actions awaiting approval: 1" },
        { id: "reply-2", title: "Lumen replied", body: "Aurora" },
      ]);
      await renderDialog({ notificationsEnabled: true, onOpenChange: open });
      await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="New conversation"]')!.click());
      await act(async () => tauriEvents.emit("launcher://notification", "approval-1"));
      expect(open).toHaveBeenCalledWith(true);
      const selected = () => document.querySelector('[role="tab"][aria-selected="true"]')?.getAttribute("data-thread");
      expect(selected()).toBe("1");
      await act(async () => tauriEvents.emit("launcher://notification", "reply-2"));
      expect(selected()).toBe("2");
      await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="Close current conversation"]')!.click());
      open.mockClear();
      await act(async () => tauriEvents.emit("launcher://notification", "reply-2"));
      expect(open).toHaveBeenCalledWith(true);
      expect(document.querySelector('[role="tab"][data-thread="3"]')?.getAttribute("aria-selected")).toBe("true");
    });

    it("moves focus to the last Aurora composer when its rail disappears", async () => {
      commandMock.mockImplementation(async name => name === "get_assistant_status" ? statusFixture() : "session");
      await renderDialog();
      await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="New conversation"]')!.click());
      const close = document.querySelector<HTMLButtonElement>('[aria-label="Close current conversation"]')!;
      await act(async () => { close.focus(); close.click(); });
      expect(document.activeElement).toBe(document.querySelector(".vx-threads__slot:not([inert]) textarea"));
    });

    it("does not render Aurora history again on every draft edit", async () => {
      commandMock.mockImplementation(async name => name === "get_assistant_status" ? statusFixture()
        : name === "assistant_chat" ? answer("**Aurora**") : "session");
      const renders = vi.spyOn(markdown, "MarkdownText");
      try {
        await renderDialog();
        await askTyped("Aurora history");
        expect(renders).toHaveBeenCalled();
        renders.mockClear();
        await typeMessage("Another question");
        expect(renders).not.toHaveBeenCalled();
      } finally {
        renders.mockRestore();
      }
    });

    it("rejects a manual submit from a hidden Aurora draft", async () => {
      commandMock.mockImplementation(async (name) => name === "get_assistant_status" ? statusFixture() : "session");
      await renderDialog();
      await typeMessage("Unsent");
      await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="New conversation"]')!.click());
      await act(async () => document.querySelector<HTMLFormElement>("[inert] form")!.requestSubmit());
      expect(commandMock.mock.calls.some(([name]) => name === "assistant_chat")).toBe(false);
    });

    it("keeps an Aurora approval with its original thread and handle", async () => {
      let count = 0;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return "thread-" + ++count;
        if (name === "assistant_chat" && (args?.request as { sessionId: string }).sessionId === "thread-1") {
          return { ...answer("Check this"), sessionId: "thread-1", handle: "approval-1", pendingApprovals: [{
            id: "edit", name: "update_instance_notes", description: "Update notes", reason: "controlled",
            arguments: { instanceId: "aurora", notes: "Test" }, details: [], unresolved: false,
          }] };
        }
        if (name === "assistant_chat") return { ...answer("Other reply"), sessionId: "thread-2" };
        if (name === "resume_assistant_turn") return { ...answer("Applied"), sessionId: "thread-1" };
        return null;
      });
      await renderDialog();
      await askTyped("Edit Aurora notes");
      await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="New conversation"]')!.click());
      expect(document.querySelector('.vx-threads__slot:not([inert]) [role="region"] h3')).toBeNull();
      await askTyped("What is installed?");
      expect(transcript()).toContain("Other reply");
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 100)); });
      await act(async () => buttonByText("Approve and run").click());
      expect(commandMock.mock.calls.some(([name]) => name === "resume_assistant_turn")).toBe(false);
      await act(async () => document.querySelector<HTMLButtonElement>(".vx-threads__tab")!.click());
      expect(document.querySelector<HTMLButtonElement>('[aria-label="Close current conversation"]')!.disabled).toBe(true);
      expect(document.querySelector('.vx-threads__slot:not([inert])')?.getAttribute("data-switch")).toBe("pending");
      await act(async () => buttonByText("Approve and run").click());
      expect(commandMock.mock.calls.some(([name]) => name === "resume_assistant_turn")).toBe(false);
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 100)); });
      await act(async () => buttonByText("Approve and run").click());
      expect(commandMock).toHaveBeenCalledWith("resume_assistant_turn", expect.objectContaining({
        request: expect.objectContaining({ sessionId: "thread-1", handle: "approval-1", approved: ["edit"] }),
      }));
    });

    it("waits for Aurora's active diagnosis before consuming a second crash", async () => {
      let finish!: (result: AssistantTurnResponse) => void;
      const consumed = vi.fn();
      let wakes = 0;
      commandMock.mockResolvedValueOnce(statusFixture()).mockImplementation(async (name, args) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return args?.wake ? "diagnostic-" + ++wakes : "next";
        if (name === "assistant_wake") {
          if (wakes === 1) return new Promise<AssistantTurnResponse>(resolve => { finish = resolve; });
          return { ...answer("Second cause"), sessionId: "diagnostic-2", wakeContextAvailable: true };
        }
        if (name === "assistant_chat") return { ...answer("Second fix"), sessionId: "next" };
        return null;
      });
      const crash = (id: number) => ({
        id, instanceId: "aurora-" + id, crashInstanceId: "aurora-" + id, autoSend: true, prompt: "Check " + id, reason: "Crash " + id,
      });
      await renderDialog({ wakeRequest: crash(1), onConsumeWake: consumed });
      await renderDialog({ wakeRequest: crash(2), onConsumeWake: consumed });
      expect(consumed).toHaveBeenCalledTimes(1);
      expect(document.querySelector('[data-testid="lumen-wake-banner"]')?.textContent).toContain("Crash 1");
      await act(async () => finish({ ...answer("First cause"), sessionId: "diagnostic-1", wakeContextAvailable: true }));
      expect(consumed).toHaveBeenCalledTimes(2);
      expect(transcript()).toContain("Second cause");
      await askTyped("Fix the latest crash");
      expect(requests()).toEqual([{ sessionId: "next", prompt: "Fix the latest crash", afterWake: "diagnostic-2" }]);
    });

    it("routes Aurora log requests by instance, keeping other diagnoses intact", async () => {
      let wakes = 0;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return args?.wake ? "wake-" + ++wakes : "next";
        if (name === "assistant_wake") return { ...answer("Aurora " + wakes), sessionId: "wake-" + wakes, wakeContextAvailable: true };
        if (name === "assistant_chat") return { ...answer("Done"), sessionId: "next" };
      });
      const logs = (id: number, instanceId: string) => ({ id, instanceId, instanceName: instanceId, prompt: "Logs", autoSend: true });
      await renderDialog({ wakeRequest: { ...logs(1, "Aurora"), crashInstanceId: "Aurora" } });
      await renderDialog({ wakeRequest: logs(2, "Aurora-2") });
      expect(document.querySelectorAll(".vx-threads__tab")).toHaveLength(2);
      await renderDialog({ wakeRequest: logs(3, "Aurora-2") });
      expect(document.querySelectorAll(".vx-threads__tab")).toHaveLength(2);
      await renderDialog({ wakeRequest: logs(4, "Aurora-3") });
      await renderDialog({ wakeRequest: logs(5, "Aurora-4") });
      expect(wakes).toBe(4);
      expect(document.querySelector(".vx-threads small")?.textContent).toContain("new diagnosis");
      await act(async () => document.querySelector<HTMLButtonElement>(".vx-threads__tab")!.click());
      await askTyped("Explain");
      expect(requests().at(-1)).toMatchObject({ afterWake: "wake-1" });
    });

    it("drafts a question about another instance at once, beside a reply still on its way", async () => {
      commandMock.mockImplementation(async (name) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return "busy";
        if (name === "assistant_chat") return new Promise(() => {});
      });
      await renderDialog();
      await askTyped("Keep going");
      await renderDialog({ wakeRequest: { id: 1, instanceId: "aurora", instanceName: "Aurora", prompt: "Why did it stop?" } });
      expect(document.querySelectorAll(".vx-threads__tab")).toHaveLength(2);
      expect(document.querySelector<HTMLTextAreaElement>(".vx-threads__slot:not([inert]) textarea")?.value).toBe("Why did it stop?");
      expect(requests()).toMatchObject([{ prompt: "Keep going" }]);
    });

    it("preserves Aurora drafts and pending approvals across transient status reads", async () => {
      let context!: lumen.LumenContextValue;
      function Managed() {
        context = lumen.useLumen();
        return context.configured ? <AssistantDialog open={context.open} onOpenChange={vi.fn()}
          onConfigure={vi.fn()} onMutated={async () => {}} /> : null;
      }
      const i18n = createLauncherI18n("en-US", "en-US");
      await i18n.initPromise;
      let mode = "ready";
      commandMock.mockImplementation(async name => {
        if (name === "get_assistant_status") {
          if (mode === "error") throw new Error("Aurora");
          return statusFixture(mode === "ready" ? {} : { ready: false,
            notReadyReason: mode === "key" ? "keyMissing" : "unsupportedEffort" });
        }
        if (name === "open_assistant_session") return "Aurora";
        if (name === "assistant_chat") return { ...answer("Aurora history"), sessionId: "Aurora", handle: "approval", pendingApprovals: [{
          id: "edit", name: "update_instance_notes", description: "Update notes", reason: "controlled",
          arguments: { instanceId: "aurora", notes: "Aurora" }, details: [], unresolved: false,
        }] };
      });
      await act(async () => root.render(
        <I18nextProvider i18n={i18n}><lumen.LumenProvider><Managed /></lumen.LumenProvider></I18nextProvider>,
      ));
      await act(async () => { await context.refreshStatus(); });
      await act(async () => context.openLumen());
      await askTyped("Edit Aurora");
      await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="New conversation"]')!.click());
      await typeMessage("Aurora draft");
      for (mode of ["unsupported", "error"]) {
        await act(async () => context.closeLumen());
        await act(async () => context.openLumen());
        expect(document.querySelector<HTMLTextAreaElement>(".vx-threads__slot:not([inert]) textarea")?.value).toBe("Aurora draft");
        expect(sendButton().disabled).toBe(true);
        expect(document.body.textContent).toContain("Aurora history");
        expect(buttonByText("Approve and run")).toBeDefined();
        expect(commandMock).not.toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "Aurora" });
      }
      mode = "key";
      await act(async () => { await context.refreshStatus(); });
      expect(context.configured).toBe(false);
      expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "Aurora" });
    });

    it("retries Aurora after a slot limit with the original diagnosis and reasoning", async () => {
      let limited = true;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") {
          if (args?.wake) return "wake";
          if (limited) throw new LauncherError("assistant.sessionLimit", {}, "");
          return "next";
        }
        if (name === "assistant_wake") return { ...answer("Aurora cause"), sessionId: "wake", wakeContextAvailable: true,
          steps: [{ stepId: "s1", kind: "full", hasText: true, tokens: 23 }] };
        if (name === "assistant_chat") return { ...answer("Done"), sessionId: "next" };
        if (name === "get_assistant_reasoning") return "Aurora detail";
      });
      await renderDialog({ wakeRequest: { id: 1, autoSend: true, prompt: "Aurora logs" } });
      const toggle = () => document.querySelector<HTMLButtonElement>(".vx-assistant-reasoning button")!.click();
      await act(async () => toggle());
      expect(transcript()).toContain("Aurora detail");
      await askTyped("Explain Aurora");
      expect(transcript()).toContain("Aurora cause");
      expect(commandMock).not.toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "wake" });
      limited = false;
      await act(async () => buttonByText("Retry").click());
      expect(requests()).toEqual([{ sessionId: "next", prompt: "Explain Aurora", afterWake: "wake" }]);
      expect(transcript()?.split("Explain Aurora")).toHaveLength(2);
      expect(transcript()).toContain("Aurora detail");
      await act(async () => toggle());
      await act(async () => toggle());
      expect(commandMock).toHaveBeenCalledWith("get_assistant_reasoning", { sessionId: "next", stepId: "s1" });
    });

    it("starts a fresh conversation with just a wake reference for the first follow-up", async () => {
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("old")
        .mockResolvedValueOnce(answer("Unrelated"));
      await renderDialog();
      await askStarter();
      commandMock.mockImplementation(async (name, args) => {
        if (name === "open_assistant_session") return args?.wake ? "diagnostic" : "next";
        if (name === "assistant_wake") return { ...answer("Two reasons"), sessionId: "diagnostic", wakeContextAvailable: true };
        if (name === "assistant_chat") return { ...answer("The fix"), sessionId: "next" };
        return null;
      });
      await renderDialog({ wakeRequest: { id: 9, prompt: "Crash", autoSend: true } });
      await askTyped("Fix the second one");
      await askTyped("Why?");
      expect(requests().slice(1)).toEqual([
        { sessionId: "next", prompt: "Fix the second one", afterWake: "diagnostic" },
        { sessionId: "next", prompt: "Why?" },
      ]);
      expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "old" });
    });

    it("reuses one ID, sends only the new prompt, and cancels on clear and unmount", async () => {
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockResolvedValueOnce(answer("First answer")).mockResolvedValueOnce(answer("Another answer"));
      await renderDialog();
      await askStarter();
      await askTyped("Second question");
      expect(commandMock).toHaveBeenCalledWith("open_assistant_session", { profileId: "p", revision: 7 });
      expect(requests()).toEqual([
        { sessionId: "session", prompt: "Summarize my instances and installed versions." },
        { sessionId: "session", prompt: "Second question" },
      ]);
      await act(async () => document.querySelector<HTMLButtonElement>(".vx-assistant-composer .vx-assistant-composer__actions button")!.click());
      expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "session" });
      expect(transcript()).not.toContain("First answer");
      commandMock.mockResolvedValueOnce("next").mockResolvedValueOnce({ ...answer("Clean answer"), sessionId: "next" });
      await askStarter();
      expect(requests()[2]).toMatchObject({ sessionId: "next" });
      await act(async () => root.unmount());
      root = createRoot(container);
      expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "next" });
    });

    it.each([
      statusFixture({ profileId: "q" }),
      statusFixture({ revision: 8, model: "another-model" }),
      statusFixture({ revision: 9 }),
    ])("keeps earlier text visible on a profile or revision change, without transferring it", async (nextStatus) => {
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockResolvedValueOnce(answer("First service answer"));
      await renderDialog();
      await askStarter();
      await renderDialog({ open: false });
      expect(commandMock).not.toHaveBeenCalledWith("cancel_assistant_session", expect.anything());

      commandMock.mockResolvedValueOnce(nextStatus);
      await renderDialog();
      expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "session" });
      expect(transcript()).toContain("First service answer");
      expect(document.querySelectorAll(".vx-assistant-transcript [role=status]")).toHaveLength(1);
      commandMock.mockResolvedValueOnce("next").mockResolvedValueOnce({ ...answer("Second answer"), sessionId: "next" });
      await askTyped("Another prompt");
      expect(commandMock).toHaveBeenCalledWith("open_assistant_session", {
        profileId: nextStatus.profileId, revision: nextStatus.revision,
      });
      expect(requests()[1]).toEqual({ sessionId: "next", prompt: "Another prompt" });
      expect(transcript()).toContain("First service answer");
      expect(transcript()).toContain("Second answer");
    });

    it("still sends a question asked just before closing and keeps its answer", async () => {
      let finish!: (id: string) => void;
      commandMock.mockResolvedValueOnce(statusFixture())
        .mockImplementationOnce(() => new Promise<string>((resolve) => { finish = resolve; }))
        .mockResolvedValueOnce({ ...answer("Answered while closed"), sessionId: "kept" });
      await renderDialog();
      await askStarter();
      await renderDialog({ open: false });
      await act(async () => finish("kept"));
      expect(requests()).toHaveLength(1);
      expect(requests()[0]).toMatchObject({ sessionId: "kept" });
      expect(commandMock).not.toHaveBeenCalledWith("cancel_assistant_session", expect.anything());
      commandMock.mockResolvedValue(statusFixture());
      await renderDialog();
      expect(transcript()).toContain("Answered while closed");
    });

    it("keeps the conversation when closed and continues it after reopening", async () => {
      commandMock.mockImplementation(async (name) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return "session";
        if (name === "assistant_chat") return answer("Kept answer");
        return null;
      });
      await renderDialog();
      await askStarter();
      await renderDialog({ open: false });
      await renderDialog();
      expect(transcript()).toContain("Kept answer");
      expect(document.querySelectorAll(".vx-assistant-transcript [role=status]")).toHaveLength(0);
      await askTyped("And the next step?");
      expect(commandMock.mock.calls.filter(([name]) => name === "open_assistant_session")).toHaveLength(1);
      expect(requests()[1]).toEqual({ sessionId: "session", prompt: "And the next step?" });
      expect(commandMock).not.toHaveBeenCalledWith("cancel_assistant_session", expect.anything());
    });

    it("starts a new conversation quietly when the old one went idle past Lumen's limit", async () => {
      let now = Date.parse("2026-12-18T10:00:00Z");
      vi.spyOn(Date, "now").mockImplementation(() => now);
      let opened = 0;
      commandMock.mockImplementation(async (name) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return `session-${++opened}`;
        if (name === "assistant_chat") return { ...answer("An answer"), sessionId: `session-${opened}` };
        return null;
      });
      await renderDialog();
      await askStarter();
      await renderDialog({ open: false });
      now += 31 * 60 * 1000;
      await renderDialog();
      expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "session-1" });
      expect(transcript()).toContain("An answer");
      expect(transcript()).toContain("New conversation");
      await askTyped("Still there?");
      expect(requests()[1]).toEqual({ sessionId: "session-2", prompt: "Still there?" });
      expect(document.querySelector(".vx-assistant-dialog [role=alert]")).toBeNull();
    });

    it("lets Clear stop a reply that is still being written", async () => {
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockImplementationOnce(() => new Promise(() => {}));
      await renderDialog();
      await askStarter();
      expect(sendButton().getAttribute("aria-busy")).toBe("true");
      const clear = buttonByText("Clear");
      expect(clear.disabled).toBe(false);
      await act(async () => clear.click());
      expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "session" });
      expect(sendButton().getAttribute("aria-busy")).not.toBe("true");
    });

    it("drops a late answer from the old service but still reloads what its tools changed", async () => {
      let finish!: (value: AssistantTurnResponse) => void;
      const onMutated = vi.fn(async () => {});
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockImplementationOnce(() => new Promise((resolve) => { finish = resolve as typeof finish; }));
      await renderDialog({ onMutated });
      await askStarter();
      await renderDialog({ onMutated, open: false });
      commandMock.mockResolvedValueOnce(statusFixture({ profileId: "q", provider: "anthropic", effectiveBaseUrl: "https://api.anthropic.com" }));
      await renderDialog({ onMutated });
      expect(sendButton().getAttribute("aria-busy")).not.toBe("true");

      await act(async () => finish(answer("Late answer", [
        { id: "t1", name: "update_instance_notes", arguments: {}, tier: "controlled", status: "executed", summary: "ok" },
      ])));
      expect(transcript()).not.toContain("Late answer");
      expect(onMutated).toHaveBeenCalledTimes(1);
    });

    it("hands even a cut-off diagnosis to the first follow-up and marks where it continues", async () => {
      commandMock.mockImplementation(async (name, args) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return args?.wake ? "diagnostic" : "next";
        if (name === "assistant_wake") return { ...answer("Two reas"), sessionId: "diagnostic", wakeContextAvailable: true,
          error: { code: "assistant.replyTruncated", params: {} } };
        if (name === "assistant_chat") return { ...answer("The fix"), sessionId: "next" };
        return null;
      });
      await renderDialog({ wakeRequest: { id: 3, prompt: "Crash", autoSend: true } });
      expect(transcript()).not.toContain("Continued from the automatic diagnosis");
      await askTyped("Fix it");
      expect(requests()).toEqual([{ sessionId: "next", prompt: "Fix it", afterWake: "diagnostic" }]);
      const divider = document.querySelector(".vx-assistant-divider--wake");
      expect(divider?.textContent).toContain("Continued from the automatic diagnosis");
      expect(divider?.nextElementSibling?.textContent).toContain("Fix it");
    });

    it("does not hand over a diagnosis the backend did not keep", async () => {
      commandMock.mockImplementation(async (name, args) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return args?.wake ? "diagnostic" : "next";
        if (name === "assistant_wake") return { ...answer("Two reasons"), sessionId: "diagnostic" };
        if (name === "assistant_chat") return { ...answer("The fix"), sessionId: "next" };
        return null;
      });
      await renderDialog({ wakeRequest: { id: 4, prompt: "Crash", autoSend: true } });
      await askTyped("Fix it");
      expect(requests()).toEqual([{ sessionId: "next", prompt: "Fix it" }]);
      expect(transcript()).not.toContain("Continued from the automatic diagnosis");
    });

    it("ends a conversation at Lumen's limit, keeps what ran, and starts fresh with the next message", async () => {
      let opened = 0;
      commandMock.mockImplementation(async (name) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") { opened += 1; return opened === 1 ? "first" : "second"; }
        if (name === "assistant_chat") return opened === 1
          ? { ...answer("", [{ id: "t1", name: "update_instance_notes", arguments: {}, tier: "controlled", status: "executed", summary: "ok" }]),
            sessionId: "first", sessionEnded: true, handle: "spent", steps: [{ stepId: "s1", kind: "full", hasText: true, durationMs: 2000 }] }
          : { ...answer("Fresh"), sessionId: "second" };
        return null;
      });
      await renderDialog();
      await askStarter();
      expect(transcript()).toContain("This conversation reached Lumen’s limit. Your next message starts a new one.");
      expect(document.querySelectorAll(".vx-assistant-trace")).toHaveLength(1);
      expect(document.querySelector(".vx-assistant-reasoning")?.textContent).toContain("Thought for 2\u00a0s");
      expect(document.querySelector(".vx-assistant-reasoning button")).toBeNull();
      expect(document.querySelector('[role="alert"]')).toBeNull();
      await askTyped("Next");
      expect(requests().at(-1)).toEqual({ sessionId: "second", prompt: "Next" });
      expect(transcript()).toContain("Fresh");
    });

    it.each(["assistant.invalidSession", "assistant.invalidReplay"])("starts over after %s and keeps the follow-up for manual resubmission", async (code) => {
      let calls = 0;
      commandMock.mockImplementation(async (name) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return calls === 0 ? "session" : "fresh";
        if (name === "assistant_chat") {
          calls += 1;
          if (calls === 2) throw new LauncherError(code, {}, "");
          return answer("Fine");
        }
        return null;
      });
      await renderDialog({ profiles: [
        { id: "p", name: "Daily", revision: 7, model: "m", thinking: "auto", route: { kind: "custom", style: "openai", baseUrl: "https://api.example.com" } },
      ] });
      await askTyped("One");
      await askTyped("Two");
      expect(transcript()).toContain("New conversation. Lumen doesn’t see the messages above.");
      expect(transcript()).not.toContain("New conversation with");
      expect(requests()).toHaveLength(2);
      expect(document.querySelector<HTMLTextAreaElement>(".vx-threads__slot:not([inert]) .vx-assistant-composer textarea")?.value).toBe("Two");
      await act(async () => sendButton().click());
      expect(requests().at(-1)).toEqual({ sessionId: "fresh", prompt: "Two" });
    });

    it("keeps a refused crash diagnosis open for a fresh read-only Auto wake and follow-up", async () => {
      let wakes = 0;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "get_assistant_status") return statusFixture({ ready: wakes === 0 });
        if (name === "open_assistant_session") return args?.wake ? `wake-${wakes}` : "follow-up";
        if (name === "assistant_wake") {
          wakes += 1;
          if (wakes === 1) throw new LauncherError("assistant.unsupportedEffort");
          if (wakes === 2) throw new LauncherError("assistant.providerError", { status: 503 });
          return { ...answer("Missing dependency"), sessionId: "wake-2", wakeContextAvailable: true };
        }
        if (name === "assistant_chat") return { ...answer("Install it"), sessionId: "follow-up" };
        return null;
      });
      function ManagedWake() {
        const { refreshStatus, configured } = lumen.useLumen();
        useEffect(() => { void refreshStatus(); }, [refreshStatus]);
        return configured ? <AssistantDialog open onOpenChange={vi.fn()} onConfigure={vi.fn()} onMutated={async () => {}}
          wakeRequest={{ id: 1, reason: "Crash", prompt: "Diagnose this crash", autoSend: true }} /> : null;
      }
      const i18n = createLauncherI18n("en-US", "en-US");
      await i18n.initPromise;
      await act(async () => root.render(
        <I18nextProvider i18n={i18n}><lumen.LumenProvider><ManagedWake /></lumen.LumenProvider></I18nextProvider>,
      ));
      expect(wakes).toBe(1);
      await act(async () => buttonByText("Use Auto in this chat").click());
      await act(async () => buttonByText("Retry").click());
      expect(commandMock.mock.calls.filter(([name]) => name === "open_assistant_session").map(([, args]) => args))
        .toEqual([
          { profileId: "p", revision: 7, wake: true },
          { profileId: "p", revision: 7, wake: true, useAuto: true },
          { profileId: "p", revision: 7, wake: true, useAuto: true },
        ]);
      expect(commandMock).toHaveBeenCalledWith("assistant_wake", { streamId: expect.any(String), request: { sessionId: "wake-2", prompt: "Diagnose this crash" } });
      expect(requests()).toEqual([]);
      expect(transcript()?.split("Diagnose this crash")).toHaveLength(2);
      expect(transcript()).toContain("Missing dependency");
      await askTyped("What now?");
      expect(commandMock).toHaveBeenCalledWith("open_assistant_session", { profileId: "p", revision: 7, useAuto: true });
      expect(requests()).toEqual([{ sessionId: "follow-up", prompt: "What now?", afterWake: "wake-2" }]);
      expect(commandMock).not.toHaveBeenCalledWith("edit_assistant_profile", expect.anything());
    });

    it("retries the refused follow-up on Auto in the session that received the diagnosis", async () => {
      let refused = false;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return args?.wake ? "wake" : args?.useAuto ? "empty" : "chat";
        if (name === "assistant_wake") return { ...answer("Missing dependency"), sessionId: "wake", wakeContextAvailable: true };
        if (name === "assistant_chat") {
          if (refused) return { ...answer("Install it"), sessionId: "chat" };
          refused = true;
          throw new LauncherError("assistant.unsupportedEffort", {}, "");
        }
        return null;
      });
      await renderDialog({ wakeRequest: { id: 4, reason: "Crash", prompt: "Diagnose", autoSend: true } });
      await askTyped("How do I fix that?");
      await act(async () => buttonByText("Use Auto in this chat").click());
      expect(requests()).toEqual([
        { sessionId: "chat", prompt: "How do I fix that?", afterWake: "wake" },
        { sessionId: "chat", prompt: "How do I fix that?", useAuto: true },
      ]);
      expect(commandMock).not.toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "chat" });
    });

    it("retries a pre-tool failure after Use Auto without repeating the session divider", async () => {
      let calls = 0;
      commandMock.mockImplementation(async (name) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return "plain";
        if (name === "assistant_chat") {
          calls += 1;
          if (calls === 1) throw new LauncherError("assistant.unsupportedEffort");
          if (calls === 2) throw new LauncherError("assistant.providerError", { status: 503 });
          return { ...answer("Recovered"), sessionId: "plain" };
        }
        return null;
      });
      await renderDialog();
      await askTyped("Why?");
      await act(async () => buttonByText("Use Auto in this chat").click());
      const retry = document.querySelector<HTMLButtonElement>(".vx-assistant-error button")!;
      expect.soft(retry.textContent).toBe("Retry");
      await act(async () => retry.click());
      expect.soft(transcript()?.split("Thinking is on Auto in this conversation.")).toHaveLength(2);
      expect(requests()).toEqual([
        { sessionId: "plain", prompt: "Why?" },
        { sessionId: "plain", prompt: "Why?", useAuto: true },
        { sessionId: "plain", prompt: "Why?" },
      ]);
      expect(transcript()).toContain("Recovered");
    });

    it("offers Auto for one conversation when the service refuses the saved thinking level", async () => {
      let calls = 0;
      commandMock.mockImplementation(async (name, args) => {
        if (name === "get_assistant_status") return statusFixture();
        if (name === "open_assistant_session") return args?.useAuto ? "auto" : "plain";
        if (name === "assistant_chat") {
          calls += 1;
          if (calls === 1) throw new LauncherError("assistant.unsupportedEffort", {}, "");
          return { ...answer(`Answer ${calls}`), sessionId: "plain" };
        }
        return null;
      });
      await renderDialog();
      await askTyped("Why did it crash?");
      expect(document.querySelector('[role="alert"]')?.textContent).toContain("cannot use the selected thinking setting");
      await act(async () => { buttonByText("Use Auto in this chat").click(); await Promise.resolve(); });
      expect(commandMock).not.toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "plain" });
      expect(requests().at(-1)).toEqual({ sessionId: "plain", prompt: "Why did it crash?", useAuto: true });
      expect(transcript()).toContain("Thinking is on Auto in this conversation.");
      expect(transcript()).toContain("Answer 2");
      expect(transcript()?.split("Why did it crash?")).toHaveLength(2);
      expect(document.querySelector('[role="alert"]')).toBeNull();
      await askTyped("And now?");
      expect(requests().at(-1)).toEqual({ sessionId: "plain", prompt: "And now?" });
      expect(commandMock.mock.calls.filter(([name]) => name === "open_assistant_session")).toHaveLength(1);
      expect(commandMock.mock.calls.some(([name]) => name === "edit_assistant_profile")).toBe(false);
    });

    describe("reasoning", () => {
      const row = () => document.querySelector<HTMLElement>(".vx-assistant-reasoning");
      const thought = (steps: AssistantTurnResponse["steps"]) => ({ ...answer("Done"), steps });

      it("sums thinking time and tokens into one closed row and fetches the text only when opened", async () => {
        commandMock.mockImplementation(async (name, args) => {
          if (name === "get_assistant_status") return statusFixture();
          if (name === "open_assistant_session") return "session";
          if (name === "assistant_chat") return thought([
            { stepId: "s1", kind: "full", hasText: true, tokens: 1240, durationMs: 3200 },
            { stepId: "s2", kind: "none", hasText: false, durationMs: 800 },
          ]);
          if (name === "get_assistant_reasoning") return args?.stepId === "s1" ? "Check the logs first." : null;
          return null;
        });
        await renderDialog();
        await askStarter();
        expect(row()?.textContent).toContain("Thought for 4\u00a0s");
        expect(row()?.textContent).toContain("1,240 tokens");
        expect(row()?.compareDocumentPosition(document.querySelector(".vx-assistant-message--assistant .vx-assistant-message__body")!))
          .toBe(Node.DOCUMENT_POSITION_FOLLOWING);
        expect(commandMock.mock.calls.some(([name]) => name === "get_assistant_reasoning")).toBe(false);
        const toggle = row()!.querySelector<HTMLButtonElement>("button")!;
        expect(toggle.getAttribute("aria-expanded")).toBe("false");
        await act(async () => toggle.click());
        expect(commandMock).toHaveBeenCalledWith("get_assistant_reasoning", { sessionId: "session", stepId: "s1" });
        expect(commandMock).not.toHaveBeenCalledWith("get_assistant_reasoning", { sessionId: "session", stepId: "s2" });
        expect(row()?.textContent).toContain("Check the logs first.");
        expect(toggle.getAttribute("aria-expanded")).toBe("true");
        await act(async () => toggle.click());
        expect(row()?.textContent).not.toContain("Check the logs first.");
        expect(toggle.getAttribute("aria-expanded")).toBe("false");
      });

      it("shows the row without a disclosure when no text was kept, and nothing when nothing was measured", async () => {
        const turns = [
          thought([{ stepId: "s1", kind: "summary", hasText: false, durationMs: 1500 }]),
          thought([{ stepId: "s2", kind: "none", hasText: false }]),
          thought([{ stepId: "s3", kind: "full", hasText: true, tokens: 36 }]),
          thought([{ stepId: "s4", kind: "summary", hasText: true }]),
        ];
        commandMock.mockImplementation(async (name) => {
          if (name === "get_assistant_status") return statusFixture();
          if (name === "open_assistant_session") return "session";
          if (name === "assistant_chat") return turns.shift();
          return null;
        });
        await renderDialog();
        await askStarter();
        expect(row()?.textContent).toContain("Thought for 1.5\u00a0s");
        expect(row()?.querySelector("button")).toBeNull();
        await askTyped("Again");
        expect(document.querySelectorAll(".vx-assistant-reasoning")).toHaveLength(1);
        // A service that does not time its thinking still names the row.
        await askTyped("Once more");
        expect(document.querySelectorAll(".vx-assistant-reasoning")[1]?.textContent).toBe("Reasoning36 tokens");
        // A service that returns only a summary says so.
        await askTyped("Last");
        expect(document.querySelectorAll(".vx-assistant-reasoning")[2]?.textContent).toBe("Reasoning summary");
      });

      it("says when the reasoning text is no longer available", async () => {
        commandMock.mockImplementation(async (name) => {
          if (name === "get_assistant_status") return statusFixture();
          if (name === "open_assistant_session") return "session";
          if (name === "assistant_chat") return thought([{ stepId: "s1", kind: "full", hasText: true, durationMs: 900 }]);
          if (name === "get_assistant_reasoning") return null;
          return null;
        });
        await renderDialog();
        await askStarter();
        expect(row()?.textContent).toContain("Thought for 0.9\u00a0s");
        await act(async () => row()!.querySelector<HTMLButtonElement>("button")!.click());
        expect(row()?.textContent).toContain("The reasoning is no longer available.");
      });
    });

    describe("sub-agents", () => {
      const progress = (patch: Record<string, unknown>) => act(async () => tauriEvents.emit("lumen://child", {
        sessionId: "session", turnGeneration: 1, childId: "c1", seq: 1, state: "running", elapsedMs: 200, ...patch,
      }));
      const live = () => document.querySelector(".vx-assistant-thinking__child:not([data-leaving])")?.textContent ?? null;
      const report = {
        id: "c1",
        task: "Check <b>installed</b> versions and free memory",
        state: "partial" as const,
        facts: [{ source: "list_installed_versions", value: "1.21.1 and 1.20.4 are installed" }],
        unknowns: ["Free memory was not reported"],
        summary: "Two versions are installed.",
        calls: [
          { id: "k1", name: "list_installed_versions", arguments: {}, tier: "readOnly", status: "executed" as const, summary: "[]" },
          { id: "k2", name: "get_memory_overview", arguments: {}, tier: "readOnly", status: "error" as const, summary: "Timed out" },
        ],
      };
      const delegated = answer("Two versions are installed.", [
        { id: "t1", name: "delegate_task", arguments: {}, tier: "readOnly", status: "executed", summary: "{}", child: report },
      ]);

      it("says what a sub-agent is checking while the turn runs, ignoring other sessions and stale events", async () => {
        let finish!: (reply: AssistantTurnResponse) => void;
        commandMock.mockImplementation(async (name) => {
          if (name === "get_assistant_status") return statusFixture();
          if (name === "open_assistant_session") return "session";
          if (name === "assistant_chat") return new Promise((resolve) => { finish = resolve; });
          return null;
        });
        await renderDialog();
        await askStarter();
        expect(tauriEvents.count("lumen://child")).toBe(1);
        expect(live()).toBeNull();
        await progress({ seq: 1, state: "queued" });
        expect(live()).toBe("Sub-agent starting");
        await progress({ seq: 2, toolLabel: "list_installed_versions" });
        expect(live()).toBe("Sub-agent: List installed versions");
        await progress({ sessionId: "other", seq: 3, toolLabel: "get_memory_overview" });
        await progress({ seq: 1, toolLabel: "get_memory_overview" });
        expect(live()).toBe("Sub-agent: List installed versions");
        await progress({ seq: 3, state: "partial" });
        expect(live()).toBeNull();
        await act(async () => finish(delegated));
        expect(document.querySelector(".vx-assistant-thinking")).toBeNull();
        // A late event of the finished turn shows nothing.
        await progress({ childId: "c2", seq: 1 });
        expect(live()).toBeNull();
      });

      it("shows the report under its step as plain text, with the findings closed until asked", async () => {
        commandMock.mockImplementation(async (name) => {
          if (name === "get_assistant_status") return statusFixture();
          if (name === "open_assistant_session") return "session";
          if (name === "assistant_chat") return delegated;
          return null;
        });
        await renderDialog();
        await askStarter();
        const block = document.querySelector<HTMLElement>(".vx-assistant-trace .vx-assistant-child")!;
        expect(block).not.toBeNull();
        expect(block.dataset.state).toBe("partial");
        expect(block.textContent).toContain("Sub-agent");
        expect(block.textContent).toContain("Partly answered");
        expect(block.querySelector(".vx-assistant-child__task")?.textContent).toBe("Check <b>installed</b> versions and free memory");
        expect(block.querySelector("b")).toBeNull();
        expect(block.querySelector(".vx-assistant-child__summary")?.textContent).toBe("Two versions are installed.");
        const toggle = block.querySelector<HTMLButtonElement>("button[aria-expanded]")!;
        expect(toggle.getAttribute("aria-expanded")).toBe("false");
        expect(block.textContent).not.toContain("1.21.1 and 1.20.4 are installed");
        await act(async () => toggle.click());
        expect(toggle.getAttribute("aria-expanded")).toBe("true");
        const panel = document.getElementById(toggle.getAttribute("aria-controls")!)!;
        const fact = panel.querySelector(".vx-assistant-child__fact")!;
        expect(fact.textContent).toContain("1.21.1 and 1.20.4 are installed");
        expect(fact.textContent).toContain("List installed versions");
        expect(panel.textContent).toContain("Not found");
        expect(panel.textContent).toContain("Free memory was not reported");
        const calls = [...panel.querySelectorAll<HTMLElement>(".vx-step-trajectory__item")];
        expect(calls.map((item) => item.dataset.stepStatus)).toEqual(["ok", "error"]);
        expect(calls[1].textContent).toContain("Timed out");
        await act(async () => toggle.click());
        expect(toggle.getAttribute("aria-expanded")).toBe("false");
        expect(document.getElementById(toggle.getAttribute("aria-controls")!)).toBeNull();
      });

      it("stops listening when the conversation ends", async () => {
        commandMock.mockImplementation(async (name) => {
          if (name === "get_assistant_status") return statusFixture();
          if (name === "open_assistant_session") return "session";
          if (name === "assistant_chat") return answer("Done");
          return null;
        });
        await renderDialog();
        await askStarter();
        expect(tauriEvents.count("lumen://child")).toBe(1);
        await renderDialog({ open: false });
        expect(tauriEvents.count("lumen://child")).toBe(1);
        await renderDialog();
        await act(async () => buttonByText("Clear").click());
        expect(tauriEvents.count("lumen://child")).toBe(0);
      });

      it("marks where earlier steps were condensed and shows what was kept on request", async () => {
        const turns: AssistantTurnResponse[] = [
          { ...answer("First"), condensed: { steps: 6, recap: "Listed 2 instances. Read the memory overview." } },
          { ...answer("Second"), condensed: { steps: 0, recap: "Listed 2 instances. Read the memory overview." } },
        ];
        commandMock.mockImplementation(async (name) => {
          if (name === "get_assistant_status") return statusFixture();
          if (name === "open_assistant_session") return "session";
          if (name === "assistant_chat") return turns.shift();
          return null;
        });
        await renderDialog();
        await askStarter();
        const marks = () => document.querySelectorAll<HTMLElement>(".vx-assistant-condensed");
        expect(marks()).toHaveLength(1);
        const toggle = marks()[0].querySelector<HTMLButtonElement>("button")!;
        expect(toggle.textContent).toBe("Earlier steps condensed");
        expect(toggle.getAttribute("aria-expanded")).toBe("false");
        expect(transcript()).not.toContain("Listed 2 instances.");
        await act(async () => toggle.click());
        expect(document.getElementById(toggle.getAttribute("aria-controls")!)?.textContent)
          .toBe("Listed 2 instances. Read the memory overview.");
        // The mark sits above the answer it belongs to.
        const order = [...document.querySelectorAll(".vx-assistant-condensed, .vx-assistant-message__body")];
        expect(order.findIndex((node) => node.classList.contains("vx-assistant-condensed")))
          .toBe(order.findIndex((node) => node.textContent === "First") - 1);
        await askTyped("Again");
        expect(marks()).toHaveLength(1);
      });
    });

    describe("profile switcher", () => {
      const profile = (id: string, name: string, model: string) => ({
        id, name, revision: 3, model, thinking: "auto" as const,
        route: { kind: "preset" as const, presetId: "deepseek", plan: false, style: "openai" as const, baseUrl: "https://api.deepseek.com" },
      });
      const profiles = [profile("p", "Daily", "deepseek-flash"), profile("q", "Qwen coder", "qwen3.5-27b")];
      let current = "p";
      let missing = "";
      const list = () => ({
        config: { schemaVersion: 2, defaultProfileId: current, profiles },
        statuses: profiles.map((item) => ({ id: item.id, ready: item.id !== missing, notReadyReason: item.id === missing ? (item.id === "p" ? "unsupportedEffort" : "keyMissing") : null, recoveryEffort: null,
          origin: null, allowed: ["auto"], defaultLabel: null, keyState: "saved", keyOrigin: null })),
        legacy: null,
      });
      const picker = () => document.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="Profile"]');

      beforeEach(() => {
        current = "p";
        missing = "";
        commandMock.mockImplementation(async (name, args) => {
          if (name === "get_assistant_status") return statusFixture({ profileId: current, revision: 3, model: current === "p" ? "deepseek-flash" : "qwen3.5-27b" });
          if (name === "list_assistant_profiles") return list();
          if (name === "edit_assistant_profile") {
            current = (args?.change as { id: string }).id;
            return list();
          }
          if (name === "open_assistant_session") return `session-${current}`;
          if (name === "assistant_chat") return { ...answer(`Answer from ${current}`), sessionId: `session-${current}`,
            steps: [{ stepId: "s1", kind: "full", hasText: true, durationMs: 1000 }] };
          if (name === "get_assistant_reasoning") return "Read the list first.";
          return null;
        });
      });

      it("recovers Aurora with Auto without sending a prompt to an unready service", async () => {
        const normal = commandMock.getMockImplementation()!;
        let recovered = false;
        commandMock.mockImplementation(async (name, args) => {
          if (name === "get_assistant_status" && !recovered) return statusFixture({
            profileId: "p", revision: 3, ready: false, notReadyReason: "unsupportedEffort", recoveryEffort: "auto",
          });
          if (name === "edit_assistant_profile") recovered = true;
          return normal(name, args);
        });
        missing = "p";
        await renderDialog({ profiles });
        await askTyped("Aurora draft");
        expect(requests()).toHaveLength(0);
        await act(async () => buttonByText("Use Auto").click());
        expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", {
          change: expect.objectContaining({ kind: "update", id: "p", revision: 3, thinking: "auto" }),
        });
        expect(requests()).toHaveLength(0);
        expect(sendButton().disabled).toBe(false);
      });

      it("waits for the newer managed status when overlapping refreshes finish oldest first", async () => {
        const layout = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(DOMRect.fromRect({ x: 600, y: 40, width: 200, height: 32 }));
        onTestFinished(() => layout.mockRestore());
        const reads: Array<(status: AssistantStatus) => void> = [];
        const original = commandMock.getMockImplementation()!;
        commandMock.mockImplementation(async (name, args) => {
          if (name === "get_assistant_status" && current === "q") {
            return new Promise<AssistantStatus>((resolve) => reads.push(resolve));
          }
          return original(name, args);
        });
        let refresh!: lumen.LumenContextValue["refreshStatus"];
        function ManagedDialog() {
          refresh = lumen.useLumen().refreshStatus;
          return <AssistantDialog open profiles={profiles} onOpenChange={vi.fn()} onConfigure={vi.fn()} onMutated={async () => {}} />;
        }
        const i18n = createLauncherI18n("en-US", "en-US");
        await i18n.initPromise;
        await act(async () => root.render(
          <I18nextProvider i18n={i18n}><lumen.LumenProvider><ManagedDialog /></lumen.LumenProvider></I18nextProvider>,
        ));
        await act(async () => picker()!.click());
        await act(async () => document.querySelector<HTMLElement>('[role="option"][data-value="q"]')!.click());
        await act(async () => { void refresh(); });
        expect(reads).toHaveLength(2);
        const next = statusFixture({ profileId: "q", revision: 3, model: "qwen3.5-27b" });
        await act(async () => reads[0](next));
        await askTyped("For Qwen");
        const field = document.querySelector<HTMLTextAreaElement>(".vx-threads__slot:not([inert]) .vx-assistant-composer textarea")!;
        await act(async () => { field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
        expect(commandMock).not.toHaveBeenCalledWith("open_assistant_session", expect.anything());
        expect(field.value).toBe("For Qwen");
        await act(async () => reads[1](next));
        await act(async () => sendButton().click());
        expect(commandMock).toHaveBeenCalledWith("open_assistant_session", { profileId: "q", revision: 3 });
        expect(requests()).toEqual([{ sessionId: "session-q", prompt: "For Qwen" }]);
      });

      it("blocks sends during a switch and refreshes the committed profile even when reload fails", async () => {
        let fail!: () => void;
        const onMutated = vi.fn(async () => {}).mockImplementationOnce(() =>
          new Promise<void>((_, reject) => { fail = () => reject(new Error("reload")); }));
        const layout = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(DOMRect.fromRect({ x: 600, y: 40, width: 200, height: 32 }));
        onTestFinished(() => layout.mockRestore());
        await renderDialog({ onMutated, profiles });
        await askStarter();
        await act(async () => picker()!.click());
        await act(async () => document.querySelector<HTMLElement>('[role="option"][data-value="q"]')!.click());
        await askTyped("Wait");
        const field = document.querySelector<HTMLTextAreaElement>(".vx-threads__slot:not([inert]) .vx-assistant-composer textarea")!;
        await act(async () => { field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
        expect.soft(requests()).toHaveLength(1);
        expect.soft(field.value).toBe("Wait");
        expect.soft(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "session-p" });
        await act(async () => fail());
        expect(picker()?.textContent).toContain("Qwen coder");
        expect(document.querySelector(".vx-assistant-error")).not.toBeNull();
        await act(async () => buttonByText("Retry").click());
        expect(onMutated).toHaveBeenCalledTimes(2);
        expect(commandMock.mock.calls.filter(([name]) => name === "edit_assistant_profile")).toHaveLength(1);
        expect(requests()).toHaveLength(1);
        expect(document.querySelector(".vx-assistant-error")).toBeNull();
        await act(async () => sendButton().click());
        expect(requests().at(-1)).toEqual({ sessionId: "session-q", prompt: "Wait" });
      });

      it("switches the profile from the header and starts a new conversation that names it", async () => {
        const onMutated = vi.fn(async () => {});
        // jsdom lays nothing out; the menu opens only for a trigger on screen.
        const layout = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(DOMRect.fromRect({ x: 600, y: 40, width: 200, height: 32 }));
        onTestFinished(() => layout.mockRestore());
        await renderDialog({ onMutated, profiles });
        await askStarter();
        await act(async () => document.querySelector<HTMLButtonElement>(".vx-assistant-reasoning button")!.click());
        expect(transcript()).toContain("Read the list first.");
        expect(picker()?.textContent).toContain("Daily");
        await act(async () => picker()!.click());
        const option = [...document.querySelectorAll<HTMLElement>('[role="option"][data-value="q"]')]
          .find((item) => !item.closest('[aria-hidden="true"]'))!;
        await act(async () => option.click());
        await act(async () => { await Promise.resolve(); });
        expect(commandMock).toHaveBeenCalledWith("edit_assistant_profile", { change: { kind: "setDefault", id: "q", revision: 3 } });
        expect(onMutated).toHaveBeenCalled();
        expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "session-p" });
        expect(transcript()).toContain("New conversation with Qwen coder. The earlier one was not sent to it.");
        // The reasoning belonged to the closed conversation.
        expect(transcript()).not.toContain("Read the list first.");
        expect(document.querySelector(".vx-assistant-reasoning button")).toBeNull();
        await askTyped("Hello");
        expect(requests().at(-1)).toEqual({ sessionId: "session-q", prompt: "Hello" });
      });

      async function openProfileMenu() {
        const layout = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(DOMRect.fromRect({ x: 600, y: 40, width: 200, height: 32 }));
        onTestFinished(() => layout.mockRestore());
        await act(async () => picker()!.click());
        return (id: string) => [...document.querySelectorAll<HTMLElement>(`[role="option"][data-value="${id}"]`)]
          .find((item) => !item.closest('[aria-hidden="true"]'))!;
      }

      it("refreshes refusal readiness without losing Use Auto or offering the refused profile again", async () => {
        const original = commandMock.getMockImplementation()!;
        commandMock.mockImplementation(async (name, args) => {
          if (name === "assistant_chat") {
            missing = "p";
            throw new LauncherError("assistant.unsupportedEffort", {}, "");
          }
          return original(name, args);
        });
        await renderDialog({ profiles: [{ ...profiles[0], thinking: "high" }, profiles[1]] });
        await askStarter();
        expect(buttonByText("Use Auto in this chat").disabled).toBe(false);
        const option = await openProfileMenu();
        expect.soft(option("p").getAttribute("aria-disabled")).toBe("true");
        await act(async () => option("q").click());
        expect(current).toBe("q");
        await act(async () => picker()!.click());
        expect(option("p").getAttribute("aria-disabled")).toBe("true");
      });

      it("rechecks readiness before switching after a background probe", async () => {
        await renderDialog({ profiles });
        const option = await openProfileMenu();
        missing = "q";
        await act(async () => option("q").click());
        expect(current).toBe("p");
        expect(commandMock).not.toHaveBeenCalledWith("edit_assistant_profile", expect.anything());
      });

      it("uses the statuses returned by a default change even at the same revision", async () => {
        const original = commandMock.getMockImplementation()!;
        commandMock.mockImplementation(async (name, args) => {
          if (name === "edit_assistant_profile") missing = "p";
          return original(name, args);
        });
        await renderDialog({ profiles });
        const option = await openProfileMenu();
        await act(async () => option("q").click());
        expect(current).toBe("q");
        await act(async () => picker()!.click());
        expect(option("p").getAttribute("aria-disabled")).toBe("true");
      });

      it("disables a duplicate that has a model but no key and explains why", async () => {
        missing = "q";
        await renderDialog({ profiles });
        const layout = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(DOMRect.fromRect({ x: 600, y: 40, width: 200, height: 32 }));
        onTestFinished(() => layout.mockRestore());
        await act(async () => picker()!.click());
        const option = document.querySelector<HTMLElement>('[role="option"][data-value="q"]')!;
        expect(option.getAttribute("aria-disabled")).toBe("true");
        expect(option.textContent).toContain("Needs an API key");
        await act(async () => option.click());
        expect(current).toBe("p");
      });

      it("hides the switcher with a single profile and offers no profile without a model", async () => {
        await renderDialog({ profiles: profiles.slice(0, 1) });
        expect(picker()).toBeNull();
        await renderDialog({ profiles: [...profiles, profile("r", "Local", "")] });
        const layout = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(DOMRect.fromRect({ x: 600, y: 40, width: 200, height: 32 }));
        onTestFinished(() => layout.mockRestore());
        await act(async () => picker()!.click());
        const option = (value: string) => [...document.querySelectorAll<HTMLElement>(`[role="option"][data-value="${value}"]`)]
          .find((item) => !item.closest('[aria-hidden="true"]'));
        expect(option("q")?.getAttribute("aria-disabled")).not.toBe("true");
        expect(option("r")?.getAttribute("aria-disabled")).toBe("true");
      });
    });
  });

  it("labels every instance setting and retried task on a card and shows a cleared value", async () => {
    const calls: PendingToolCall[] = [
      {
        id: "c_settings",
        name: "update_instance_settings",
        arguments: { instanceId: "inst-1", notes: "", maxMemoryMb: 4096, gameProxyMode: "off", resetRuntime: true },
        description: "",
        details: [
          { field: "instance", value: "Fabric Test / 1.21.1", unresolved: false },
          { field: "notes", value: "", unresolved: false },
          { field: "maxMemory", value: "4096 MB", unresolved: false },
          { field: "gameProxyMode", value: "off", unresolved: false },
          { field: "resetRuntime", value: "true", unresolved: false },
        ],
        unresolved: false,
        reason: "controlled",
      },
      {
        id: "c_retry",
        name: "retry_failed_downloads",
        arguments: {},
        description: "",
        details: [
          { field: "retryCount", value: "1", unresolved: false },
          { field: "retryTask", value: "resource / Sodium", unresolved: false },
        ],
        unresolved: false,
        reason: "alwaysAsk",
      },
    ];
    commandMock.mockImplementation(async (name) => {
      if (name === "open_assistant_session") return "session";
      if (name === "get_assistant_status") return statusFixture();
      if (name === "assistant_chat") {
        return {
          reply: "These need your approval.",
          traces: [],
          pendingApprovals: calls,
          ...sessionMeta, handle: "approve",
          model: "gpt-4o-mini",
          provider: "openai",
        } satisfies AssistantTurnResponse;
      }
      return null;
    });

    await renderDialog();
    await askStarter();

    const rows = (id: string) =>
      [...document.querySelectorAll(`[data-call-id="${id}"] .vx-assistant-approval__details > div`)].map((row) => [
        row.querySelector("dt")?.textContent,
        row.querySelector("dd")?.textContent,
      ]);
    expect(rows("c_settings")).toEqual([
      ["Instance", "Fabric Test / 1.21.1"],
      ["Notes", "(empty)"],
      ["Maximum memory", "4096 MB"],
      ["Game network proxy", "off"],
      ["Reset memory, Java, JVM arguments, window size and proxy", "true"],
    ]);
    expect(rows("c_retry")).toEqual([
      ["Failed tasks to retry", "1"],
      ["Retry", "resource / Sodium"],
    ]);
  });

  it("renders localized Lumen errors cleanly and retries the same turn", async () => {
    let attempt = 0;
    commandMock.mockImplementation(async (name) => {
      if (name === "open_assistant_session") return "session";
      if (name === "get_assistant_status") return statusFixture();
      if (name === "assistant_chat") {
        attempt += 1;
        if (attempt === 1) throw new LauncherError("assistant.apiKeyRequired");
        return {
          reply: "Retried successfully.",
          traces: [],
          pendingApprovals: [],
          ...sessionMeta, handle: null,
          model: "gpt-4o-mini",
          provider: "openai",
        } satisfies AssistantTurnResponse;
      }
      return null;
    });
    await renderDialog();
    await askStarter();
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      "Save your own AI API key in Settings → Lumen & MCP first.",
    );
    expect(document.querySelector(".vx-assistant-composer")?.textContent).not.toContain("Save your own AI API key");

    await act(async () => {
      buttonByText("Retry").click();
      await Promise.resolve();
    });
    expect(document.body.textContent).toContain("Retried successfully.");
    const requests = commandMock.mock.calls.filter(([name]) => name === "assistant_chat");
    expect(requests).toHaveLength(2);
    expect(requests[1][1]?.request).toEqual(requests[0][1]?.request);
    expect(requests[1][1]?.streamId).toEqual(expect.any(String));
    expect(requests[1][1]?.streamId).not.toEqual(requests[0][1]?.streamId);
    expect([...document.querySelectorAll(".vx-assistant-message__body")].map((node) => node.textContent))
      .toEqual(["Summarize my instances and installed versions.", "Retried successfully."]);
  });

  it("says in plain words why the service refused, and quotes the service only for an HTTP error", async () => {
    const failures = [
      new LauncherError("assistant.providerError", { kind: "balance", status: 402 }, "Insufficient Balance (request_id: 3f2a-77)"),
      new LauncherError("assistant.providerError", { kind: "invalidResponse", status: 200 }, "missing choices"),
      new LauncherError("assistant.providerError", {}, "Settings changed"),
    ];
    commandMock.mockImplementation(async (name) => {
      if (name === "open_assistant_session") return "session";
      if (name === "get_assistant_status") return statusFixture();
      if (name === "assistant_chat") throw failures.shift();
      return null;
    });
    await renderDialog();
    const alert = () => document.querySelector('[role="alert"]')?.textContent ?? "";
    await askStarter();
    expect(alert()).toContain("Insufficient credit. Add funds with your provider and try again. The service said: Insufficient Balance");
    await act(async () => { buttonByText("Retry").click(); await Promise.resolve(); });
    expect(alert()).toContain("Couldn’t read the response. This address may not support the OpenAI-compatible API format.");
    expect(alert()).not.toContain("missing choices");
    await act(async () => { buttonByText("Retry").click(); await Promise.resolve(); });
    expect(alert()).toContain("returned an error");
    expect(alert()).toContain("(Settings changed)");
  });

  describe("when something fails after an approval decision", () => {
    const call: PendingToolCall = {
      id: "c1", name: "update_instance_notes", arguments: {}, description: "", details: [], unresolved: false, reason: "controlled",
    };
    const waiting = "approve";
    const answered = "answer";
    const turn = (patch: Partial<AssistantTurnResponse>): AssistantTurnResponse => ({
      reply: "", traces: [], pendingApprovals: [], ...sessionMeta, handle: null, model: "m", provider: "openai", ...patch,
    });
    const done: AssistantTurnResponse["traces"] = [
      { id: "c1", name: "update_instance_notes", arguments: {}, tier: "controlled", status: "approved", summary: "ok" },
    ];
    const requests = () => commandMock.mock.calls.filter(([name]) => ["assistant_chat", "resume_assistant_turn", "retry_assistant_answer"].includes(name));
    const button = (label: string) => Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find((item) => item.textContent === label)!;
    const approve = () => act(async () => button("Approve and run").click());
    const retry = () => act(async () => button("Retry").click());

    it("keeps reasoning expandable when a reply contains only an approval", async () => {
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockResolvedValueOnce(turn({ handle: waiting, pendingApprovals: [call],
          steps: [{ stepId: "s1", kind: "full", hasText: true }] }))
        .mockResolvedValueOnce("Check the notes first.");
      await renderDialog();
      await askStarter();
      expect(document.querySelector('[data-testid="lumen-approval"]')).not.toBeNull();
      const toggle = document.querySelector<HTMLButtonElement>(".vx-assistant-reasoning button");
      expect(toggle).not.toBeNull();
      await act(async () => toggle!.click());
      expect(document.querySelector(".vx-assistant-reasoning")?.textContent).toContain("Check the notes first.");
    });

    it("shows a cut-off answer with a note under it and no Retry", async () => {
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockResolvedValueOnce(turn({ reply: "The first half", error: { code: "assistant.replyTruncated", params: {} } }));
      await renderDialog();
      await askStarter();
      const answer = document.querySelector(".vx-assistant-message--assistant");
      expect(answer?.textContent).toContain("The first half");
      expect(answer?.textContent).toContain("length limit");
      expect(document.querySelector(".vx-assistant-error")).toBeNull();
    });

    it.each([
      ["assistant.replyTruncated", "length limit"],
      ["assistant.emptyReply", "empty reply"],
    ])("shows %s and retries only the answer", async (code, message) => {
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockResolvedValueOnce(turn({ pendingApprovals: [call], handle: waiting }))
        .mockResolvedValueOnce(turn({ traces: done, handle: answered, error: { code, params: {} } }))
        .mockResolvedValueOnce(turn({ reply: "Saved." }));
      await renderDialog();
      await askStarter();
      await approve();
      expect(document.querySelector('[role="alert"]')?.textContent).toContain(message);
      await retry();
      expect(requests()[2]).toEqual(["retry_assistant_answer", { streamId: expect.any(String), request: { sessionId: "session", handle: answered } }]);
      expect(document.querySelector(".vx-assistant-transcript")?.textContent).toContain("Saved.");
    });

    it("clears a denied approval and unlocks the input when the reply fails", async () => {
      const onMutated = vi.fn(async () => {});
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockResolvedValueOnce(turn({ pendingApprovals: [call], handle: waiting }))
        .mockResolvedValueOnce(turn({
          traces: [{ ...done[0], status: "denied" }], handle: answered,
          error: { code: "assistant.providerError", params: {} },
        }))
        .mockResolvedValueOnce(turn({ reply: "Nothing changed." }));
      await renderDialog({ onMutated });
      await askStarter();
      await act(async () => buttonByText("Deny").click());
      expect(document.querySelector('[data-testid="lumen-approval"][data-present="true"]')).toBeNull();
      expect(document.querySelector<HTMLTextAreaElement>(".vx-threads__slot:not([inert]) .vx-assistant-composer textarea")?.disabled).toBe(false);
      await retry();
      expect(requests()[2]).toEqual(["retry_assistant_answer", { streamId: expect.any(String), request: { sessionId: "session", handle: answered } }]);
      expect(onMutated).not.toHaveBeenCalled();
    });

    it("keeps the result and asks only for the missing reply", async () => {
      const onMutated = vi.fn(async () => {});
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockResolvedValueOnce(turn({ pendingApprovals: [call], handle: waiting }))
        .mockResolvedValueOnce(turn({ traces: done, handle: answered, error: { code: "assistant.providerError", params: {} } }));
      await renderDialog({ onMutated });
      await askStarter();
      await approve();
      expect(document.querySelectorAll(".vx-assistant-trace__summary, .vx-assistant-trace__name").length).toBeGreaterThan(0);
      expect(onMutated).toHaveBeenCalledTimes(1);
      expect(document.querySelector(".vx-assistant-error")?.textContent).toContain("returned an error");

      // It fails once more, then answers: the approval is never sent a second time.
      commandMock.mockResolvedValueOnce(turn({ handle: "answer-again", error: { code: "assistant.providerError", params: {} } }));
      await retry();
      commandMock.mockResolvedValueOnce(turn({ reply: "The notes are saved." }));
      await retry();
      expect(requests().slice(2)).toEqual([
        ["retry_assistant_answer", { streamId: expect.any(String), request: { sessionId: "session", handle: answered } }],
        ["retry_assistant_answer", { streamId: expect.any(String), request: { sessionId: "session", handle: "answer-again" } }],
      ]);
      expect(document.querySelector(".vx-assistant-error")).toBeNull();
      expect(document.querySelector(".vx-assistant-transcript")?.textContent).toContain("The notes are saved.");
      expect(onMutated).toHaveBeenCalledTimes(1);
    });

    it("cancels a pending handle as soon as a live profile revision changes", async () => {
      const context: lumen.LumenContextValue = {
        managed: true, configured: true, proactive: false, status: statusFixture(), open: true,
        wakeRequest: null, refreshStatus: vi.fn(async () => null),
        openLumen: vi.fn(), closeLumen: vi.fn(), consumeWakeRequest: vi.fn(),
      };
      const spy = vi.spyOn(lumen, "useLumen").mockReturnValue(context);
      try {
        commandMock.mockResolvedValueOnce("session")
          .mockResolvedValueOnce(turn({ pendingApprovals: [call], handle: waiting }));
        await renderDialog();
        await askStarter();
        expect(document.querySelector('[data-testid="lumen-approval"]')).not.toBeNull();
        spy.mockReturnValue({ ...context, status: statusFixture({ revision: 8 }) });
        await renderDialog();
        expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "session" });
        expect(document.querySelector('[data-testid="lumen-approval"]')).toBeNull();
        expect(requests()).toHaveLength(1);
      } finally {
        spy.mockRestore();
      }
    });

    it("never repeats a prompt if its outcome was lost in transit", async () => {
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockRejectedValueOnce(new Error("IPC unavailable"));
      await renderDialog();
      await askStarter();
      expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "session" });
      expect(document.querySelector(".vx-assistant-error button")).toBeNull();
      expect(requests()).toHaveLength(1);
    });

    it("cancels stale approvals and never resubmits decisions after a rejected handle", async () => {
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockResolvedValueOnce(turn({ pendingApprovals: [call], handle: waiting }))
        .mockRejectedValueOnce(new LauncherError("assistant.invalidHandle"));
      await renderDialog();
      await askStarter();
      await approve();
      expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "session" });
      expect(document.querySelector('[data-testid="lumen-approval"][data-present="true"]')).toBeNull();
      expect(requests()).toHaveLength(2);
      expect(document.querySelector(".vx-assistant-error button")).toBeNull();
    });

    it("drops an outstanding answer handle when the user sends a different request", async () => {
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockResolvedValueOnce(turn({ traces: done, handle: answered, error: { code: "assistant.providerError", params: {} } }));
      await renderDialog();
      await askStarter();
      commandMock.mockResolvedValueOnce(undefined).mockResolvedValueOnce("another")
        .mockResolvedValueOnce(turn({ sessionId: "another", reply: "New answer" }));
      await askTyped("New prompt");
      expect(commandMock).toHaveBeenCalledWith("cancel_assistant_session", { sessionId: "session" });
      expect(requests()[1]).toEqual(["assistant_chat", { streamId: expect.any(String), request: { sessionId: "another", prompt: "New prompt" } }]);
      expect(document.querySelector(".vx-assistant-error")).toBeNull();
    });

    it("reads the launcher again when only that failed, without another request", async () => {
      const onMutated = vi.fn(async () => {}).mockRejectedValueOnce({ code: "storage.stateChanged", params: {} });
      commandMock.mockResolvedValueOnce(statusFixture()).mockResolvedValueOnce("session")
        .mockResolvedValueOnce(turn({ pendingApprovals: [call], handle: waiting }))
        .mockResolvedValueOnce(turn({ reply: "Done.", traces: done }));
      await renderDialog({ onMutated });
      await askStarter();
      await approve();
      expect(document.querySelector(".vx-assistant-error")).not.toBeNull();
      await retry();
      expect(onMutated).toHaveBeenCalledTimes(2);
      expect(requests()).toHaveLength(2);
      expect(document.querySelector(".vx-assistant-error")).toBeNull();
    });
  });

  it("loads the status again after it could not be read", async () => {
    commandMock.mockRejectedValueOnce({ code: "storage.stateChanged", params: {} }).mockResolvedValueOnce(statusFixture());
    await renderDialog();
    const retry = Array.from(document.querySelectorAll<HTMLButtonElement>(".vx-assistant-error button"))[0];
    await act(async () => retry.click());
    expect(document.querySelector(".vx-assistant-error")).toBeNull();
    expect(document.querySelector(".vx-assistant-status")?.getAttribute("data-ready")).toBe("true");
  });

  it("keeps the approval card between the transcript and the composer and shows the lock line", async () => {
    const pendingCall: PendingToolCall = {
      id: "call-notes",
      name: "update_instance_notes",
      arguments: { instanceId: "inst-1", notes: "Updated" },
      description: "Update the notes and/or category metadata of a registered instance.",
      details: [{ field: "instance", value: "Fabric Test", unresolved: false }],
      unresolved: false,
      reason: "controlled",
    };
    commandMock.mockImplementation(async (name) => {
      if (name === "open_assistant_session") return "session";
      if (name === "get_assistant_status") return statusFixture();
      if (name === "assistant_chat") {
        return {
          reply: "May I update the notes?",
          traces: [],
          pendingApprovals: [pendingCall],
          ...sessionMeta, handle: "approve",
          model: "gpt-4o-mini",
          provider: "openai",
        } satisfies AssistantTurnResponse;
      }
      return null;
    });
    await renderDialog();
    await askStarter();

    const card = document.querySelector<HTMLElement>('[data-testid="lumen-approval"]')!;
    const box = document.querySelector<HTMLElement>(".vx-assistant-transcript-box")!;
    const transcript = document.querySelector<HTMLElement>(".vx-assistant-transcript")!;
    const form = document.querySelector<HTMLElement>(".vx-assistant-composer")!;
    const pane = document.querySelector<HTMLElement>(".vx-threads__pane")!;
    expect(card.closest(".vx-assistant-transcript")).toBeNull();
    expect(card.previousElementSibling).toBe(box);
    expect(box.contains(transcript)).toBe(true);
    expect(pane.lastElementChild).toBe(card);
    expect(form.previousElementSibling).toBe(pane);
    expect(buttonByText("Approve and run").closest('[data-testid="lumen-approval"]')).toBe(card);

    const textarea = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message for Lumen"]')!;
    const locked = document.querySelector<HTMLElement>(".vx-assistant-locked")!;
    expect(textarea.disabled).toBe(true);
    expect(textarea.getAttribute("aria-describedby")).toBe(locked.id);
    expect(locked.textContent).toBe("Approve or deny the action above to continue.");
    expect(locked.querySelector("svg")).not.toBeNull();
  });

  it("hides raw JSON summaries for successful traces but keeps a failure reason", async () => {
    commandMock.mockImplementation(async (name) => {
      if (name === "open_assistant_session") return "session";
      if (name === "get_assistant_status") return statusFixture();
      if (name === "assistant_chat") {
        return {
          reply: "",
          traces: [
            { id: "t1", name: "list_instances", arguments: {}, tier: "readOnly", status: "executed", summary: "{\"count\":4}" },
            { id: "t2", name: "update_instance_notes", arguments: {}, tier: "controlled", status: "error", summary: "Instance not found." },
          ],
          pendingApprovals: [],
          ...sessionMeta, handle: null,
          model: "gpt-4o-mini",
          provider: "openai",
        } satisfies AssistantTurnResponse;
      }
      return null;
    });
    await renderDialog();
    await askStarter();

    const summaries = [...document.querySelectorAll<HTMLElement>(".vx-assistant-trace__summary")].map((node) => node.textContent);
    expect(document.body.textContent).not.toContain('{"count"');
    expect(summaries).toEqual(["Instance not found."]);
    expect(document.querySelector(".vx-assistant-trace .vx-assistant-trace__name")?.getAttribute("title")).toBe("list_instances");
  });

  it("shows a deferred call as a neutral next-reply step and localizes launcher refusals", async () => {
    const traces: AssistantTurnResponse["traces"] = [
      { id: "t-deferred", name: "list_instances", arguments: {}, tier: "readOnly", status: "deferred", summary: "This call did not run because one reply can call at most 16 tools. Call it again in your next reply to run it." },
      { id: "t-loader", name: "change_instance_loader", arguments: {}, tier: "controlled", status: "error", summary: "instance.loaderSwitchShared" },
      { id: "t-readonly", name: "update_instance_notes", arguments: {}, tier: "controlled", status: "blocked", summary: "Action blocked because permission is now Read-only." },
      { id: "t-approval", name: "update_instance_notes", arguments: {}, tier: "controlled", status: "expired", summary: "Approval expired or was never issued for this call. Ask the user again." },
      { id: "t-denied", name: "update_instance_notes", arguments: {}, tier: "controlled", status: "denied", summary: "User denied this action." },
      { id: "t-turn-limit", name: "list_instances", arguments: {}, tier: "readOnly", status: "error", summary: "One request can call at most 40 tools." },
      { id: "t-expired", name: "list_instances", arguments: {}, tier: "readOnly", status: "error", summary: "This request ran out of time." },
      { id: "t-wake", name: "update_instance_notes", arguments: {}, tier: "controlled", status: "blocked", summary: "This automatic check is read-only. Explain the fix and let the user ask for it." },
      { id: "t-offered", name: "list_instances", arguments: {}, tier: "readOnly", status: "blocked", summary: "Tool not offered for this request." },
      { id: "t-large", name: "update_instance_notes", arguments: {}, tier: "controlled", status: "error", summary: "This turn is too large to pause for approval. Ask the user to send the request again with fewer steps." },
    ];
    commandMock.mockImplementation(async (name) => {
      if (name === "open_assistant_session") return "session";
      if (name === "get_assistant_status") return statusFixture();
      if (name === "assistant_chat") {
        return {
          reply: "",
          traces,
          pendingApprovals: [],
          ...sessionMeta, handle: null,
          model: "gpt-4o-mini",
          provider: "openai",
        } satisfies AssistantTurnResponse;
      }
      return null;
    });
    await renderDialog({ locale: "zh-CN" });
    await askStarter();

    const toggle = document.querySelector<HTMLButtonElement>(".vx-assistant-transcript .vx-step-trajectory__toggle");
    if (toggle) await act(async () => toggle.click());
    const items = [...document.querySelectorAll<HTMLElement>(".vx-assistant-trace")];
    expect(items).toHaveLength(traces.length);
    const deferred = items[0];
    expect(deferred.dataset.status).toBe("deferred");
    expect(deferred.dataset.stepStatus).toBe("idle");
    expect(deferred.textContent).toContain("下一轮再试");
    expect(deferred.querySelector(".vx-assistant-trace__summary")).toBeNull();
    expect(deferred.textContent).not.toContain("did not run");
    const summaries = items.slice(1).map((item) => item.querySelector(".vx-assistant-trace__summary")?.textContent);
    expect(summaries).toEqual([
      expect.stringContaining("此实例的版本文件夹"),
      "权限已改为只读，操作已拦截。",
      "批准已过期，请重新确认该操作。",
      "你已拒绝此操作。",
      "本条消息的 Lumen 工具调用次数已达上限。",
      "本条消息处理超时。",
      "自动检查只读取，不做改动。需要修复时请告诉 Lumen。",
      "本次请求未提供此工具。",
      "本条消息的操作过多，无法暂停等待批准。",
    ]);
    const shown = document.querySelector(".vx-assistant-transcript")?.textContent ?? "";
    for (const trace of traces) expect(shown).not.toContain(trace.summary);
  });

  it("uses a localized tool description on the approval card instead of the backend English", async () => {
    const pendingCall: PendingToolCall = {
      id: "call-notes",
      name: "update_instance_notes",
      arguments: { instanceId: "inst-1", notes: "Modded 1.21" },
      description: "Update the notes and/or category metadata of a registered instance.",
      details: [],
      unresolved: false,
      reason: "controlled",
    };
    commandMock.mockImplementation(async (name) => {
      if (name === "open_assistant_session") return "session";
      if (name === "get_assistant_status") return statusFixture();
      if (name === "assistant_chat") {
        return {
          reply: "May I update the notes?",
          traces: [],
          pendingApprovals: [pendingCall],
          ...sessionMeta, handle: "approve",
          model: "gpt-4o-mini",
          provider: "openai",
        } satisfies AssistantTurnResponse;
      }
      return null;
    });
    await renderDialog({ locale: "zh-CN" });
    await askStarter();

    const card = document.querySelector<HTMLElement>('[data-testid="lumen-approval"]')!;
    expect(card.textContent).toContain("修改实例的备注或分类。");
    expect(card.textContent).not.toContain("Update the notes and/or category metadata");
  });

  it("uses the singular tool count label for one active tool", async () => {
    commandMock.mockResolvedValueOnce(statusFixture({
      tools: [{ name: "list_instances", tier: "readOnly", description: "List registered instances." }],
    }));
    await renderDialog();
    const context = document.querySelector<HTMLElement>(".vx-assistant-context")!;
    expect(context.textContent).toContain("1 tool");
    expect(context.textContent).not.toContain("1 tools");
  });

  it("labels resource update checks and approvals with both versions", async () => {
    const pendingCall: PendingToolCall = {
      id: "call-update-resource",
      name: "update_instance_resource",
      arguments: {
        instanceId: "inst-1",
        resourceType: "mod",
        fileName: "sodium-1.0.0.jar",
        newVersionId: "ver-2",
        source: "modrinth",
      },
      description: "Apply an available update.",
      details: [
        { field: "instance", value: "Fabric Test / 1.21.1 / fabric 0.16.5", unresolved: false },
        { field: "name", value: "Sodium", unresolved: false },
        { field: "currentVersion", value: "1.0.0", unresolved: false },
        { field: "newVersion", value: "2.0.0", unresolved: false },
      ],
      unresolved: false,
      reason: "controlled",
    };
    commandMock.mockImplementation(async (name) => {
      if (name === "open_assistant_session") return "session";
      if (name === "get_assistant_status") return statusFixture();
      if (name === "assistant_chat") {
        return {
          reply: "May I update Sodium?",
          traces: [{
            id: "t-check",
            name: "check_instance_resource_updates",
            arguments: { instanceId: "inst-1", resourceType: "mod" },
            tier: "readOnly",
            status: "executed",
            summary: "{\"count\":1}",
          }],
          pendingApprovals: [pendingCall],
          ...sessionMeta, handle: "approve",
          model: "gpt-4o-mini",
          provider: "openai",
        } satisfies AssistantTurnResponse;
      }
      return null;
    });
    await renderDialog();
    await askStarter();

    expect(document.body.textContent).toContain("Check for updates");
    const card = document.querySelector<HTMLElement>('[data-testid="lumen-approval"]')!;
    expect(card.querySelector(".vx-assistant-approval__head")?.textContent).toBe("Update a resource");
    const rows = [...card.querySelectorAll(".vx-assistant-approval__details > div")].map((row) => [
      row.querySelector("dt")?.textContent,
      row.querySelector("dd")?.textContent,
    ]);
    expect(rows).toEqual([
      ["Instance", "Fabric Test / 1.21.1 / fabric 0.16.5"],
      ["Name", "Sodium"],
      ["Current version", "1.0.0"],
      ["New version", "2.0.0"],
    ]);
  });
});
