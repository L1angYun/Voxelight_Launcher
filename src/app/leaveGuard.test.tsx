// @vitest-environment jsdom
import { act, createElement, useRef, useState, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { NavigationPage } from "./FloatingNav";
import type { LauncherContextValue } from "./controller/types";
import { defaults, type Config } from "../lib/launcher";
import { createLauncherI18n } from "../i18n";
import { useShortcuts } from "./useShortcuts";
import {
  LeaveGuardProvider,
  LeaveGuardScope,
  useLeaveGuard,
  useLeaveGuardController,
  useLeaveConfirmation,
  useLeaveGuardScope,
  useSharedSave,
  type LeaveGuardSaveHandler,
  type LeaveGuardSaveResult,
} from "./leaveGuard";
import { historyRows, pendingHistoryWrites, saveRows, useImageHistory, useSaveChat } from "../features/assistant/imageHistory";
import { AppShell } from "./App";
import { Dialog } from "../components/ui/Dialog";

const close = vi.hoisted(() => ({
  enabled: false,
  blocked: () => {},
  ack: (_event: { payload: boolean }) => {},
  stage: vi.fn(async (_name: string) => {}),
  listen: vi.fn(async (_handler: () => void) => () => {}),
  finish: vi.fn(async (..._args: unknown[]) => {}),
  ready: vi.fn(async () => { close.ack({ payload: false }); }),
}));
vi.mock("../lib/window", async (original) => ({
  ...await original<typeof import("../lib/window")>(),
  getLauncherWindow: () => close.enabled ? {
    label: "main",
    listen: async (name: string, handler: () => void) => {
      if (name === "launcher://close-requested") return close.listen(handler);
      if (name === "launcher://close-blocked") close.blocked = handler;
      if (name === "launcher://close-guard-ack") close.ack = handler as typeof close.ack;
      return () => {};
    },
    emitTo: (...args: unknown[]) => {
      if (args[1] === "launcher://close-guard-ready") return close.ready();
      if (args[1] === "launcher://close-stage") return close.stage(String(args[2]));
      return close.finish(...args);
    },
  } : null,
}));
const allPages: NavigationPage[] = ["home", "library", "discover", "multiplayer", "downloads", "accounts", "settings"];

const shellState = vi.hoisted(() => ({ launcher: null as unknown as LauncherContextValue }));

vi.mock("./controller/LauncherProvider", () => ({ useLauncher: () => shellState.launcher }));
vi.mock("./AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: true, highContrast: false }),
}));
vi.mock("../design/useMotionTier", () => ({ useMotionTier: () => ({ tier: "none", sceneStatic: true }) }));
vi.mock("../components/WorldScene", () => ({ WorldScene: () => null }));
vi.mock("../features/downloads/useDownloadTasks", () => ({ useDownloadTasks: () => ({ activeCount: 0 }) }));
vi.mock("../features/home/HomePage", () => ({ HomePage: () => null }));
vi.mock("../features/library/LibraryPage", () => ({ LibraryPage: () => null }));
vi.mock("../features/discover/DiscoverPage", () => ({ DiscoverPage: () => null }));
vi.mock("../features/downloads/DownloadsPage", () => ({ DownloadsPage: () => null }));
vi.mock("../features/accounts/AccountsPage", () => ({ AccountsPage: () => null }));
vi.mock("../features/multiplayer/MultiplayerPage", () => ({ MultiplayerPage: () => null }));
vi.mock("./FloatingNav", async () => {
  const { createElement: h } = await import("react");
  return {
    FloatingNav: ({ onNavigate }: { onNavigate: (page: NavigationPage) => void }) => h("nav", null,
      h("button", { type: "button", "data-nav": "library", onClick: () => onNavigate("library") }, "Library"),
      h("button", { type: "button", "data-nav": "settings", onClick: () => onNavigate("settings") }, "Settings"),
    ),
  };
});
vi.mock("../features/settings/SettingsPage", async () => {
  const { createElement: h, useState: useDirty } = await import("react");
  const { useLeaveGuard: registerGuard } = await import("./leaveGuard");
  function SettingsPage() {
    const [dirty, setDirty] = useDirty(false);
    registerGuard(dirty, {
      save: async () => ({ ok: true }),
      discard: () => setDirty(false),
    });
    return h("div", { "data-test-page": "settings" },
      h("button", { type: "button", onClick: () => setDirty(true) }, "Make dirty"),
    );
  }
  return { SettingsPage };
});

let root: Root;
let container: HTMLDivElement;
const originalScrollTo = HTMLElement.prototype.scrollTo;

type SaveHandler = LeaveGuardSaveHandler;

function GuardedSettings({
  dirty,
  save,
  discard,
}: {
  dirty: boolean;
  save: SaveHandler;
  discard: () => void;
}) {
  useLeaveGuard(dirty, { save, discard });
  return createElement("div", { "data-testid": "settings-page" }, "Settings draft");
}

function Harness({
  initialDirty = true,
  save = async () => ({ ok: true }),
  discard = () => {},
}: {
  initialDirty?: boolean;
  save?: SaveHandler;
  discard?: () => void;
}) {
  const [page, setPage] = useState<NavigationPage>("settings");
  const [dirty, setDirty] = useState(initialDirty);
  const [draft, setDraft] = useState("draft");
  const { requestLeave } = useLeaveGuardController();

  async function navigate(next: NavigationPage) {
    if (next === page) return;
    if (await requestLeave()) setPage(next);
  }

  useShortcuts({ navigate: (next) => void navigate(next), implemented: new Set(allPages) });

  return (
    <>
      {page === "settings" ? (
        <GuardedSettings
          dirty={dirty}
          save={save}
          discard={() => {
            discard();
            setDraft("saved");
            setDirty(false);
          }}
        />
      ) : (
        <div data-testid="library-page">Library</div>
      )}
      <button type="button" data-testid="nav-library" onClick={() => void navigate("library")}>Library nav</button>
      <span data-testid="draft">{draft}</span>
    </>
  );
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((settleResolve, settleReject) => {
    resolve = settleResolve;
    reject = settleReject;
  });
  return { promise, resolve, reject };
}

/** A page whose own Save button starts `pendingSave`; it is clean once that save succeeds. */
function PageWithOwnSave({
  pendingSave,
  save,
  discard,
  staysDirty = false,
  cleanWhileSaving = false,
}: {
  pendingSave: Promise<LeaveGuardSaveResult>;
  save: SaveHandler;
  discard: () => void;
  staysDirty?: boolean;
  cleanWhileSaving?: boolean;
}) {
  const [dirty, setDirty] = useState(true);
  const running = useRef<Promise<LeaveGuardSaveResult> | null>(null);
  useLeaveGuard(dirty, { save, discard, running: () => running.current });
  return createElement("button", {
    type: "button",
    "data-testid": "page-save",
    onClick: () => {
      if (cleanWhileSaving) setDirty(false);
      running.current = pendingSave.then((result) => {
        running.current = null;
        if (result.ok && !staysDirty) setDirty(false);
        return result;
      }, (cause: unknown) => {
        running.current = null;
        throw cause;
      });
    },
  }, "Save page");
}

/** The page save runs while a typed credential still needs a prompt. */
function OwnSaveWithTyped(props: Parameters<typeof PageWithOwnSave>[0]) {
  const [page, setPage] = useState<NavigationPage>("settings");
  const [typed, setTyped] = useState(true);
  const { requestLeave } = useLeaveGuardController();
  useLeaveGuard(typed, {
    save: async () => {
      setTyped(false);
      return { ok: true };
    },
    discard: () => setTyped(false),
  });
  async function navigate(next: NavigationPage) {
    if (await requestLeave()) setPage(next);
  }
  return (
    <>
      {page === "settings" ? (
        <>
          <PageWithOwnSave {...props} />
          <span data-testid="typed">typed</span>
        </>
      ) : (
        <div data-testid="library-page">Library</div>
      )}
      <button type="button" data-testid="nav-library" onClick={() => void navigate("library")}>Library nav</button>
    </>
  );
}

function OwnSaveHarness(props: Parameters<typeof PageWithOwnSave>[0]) {
  const [page, setPage] = useState<NavigationPage>("settings");
  const { requestLeave } = useLeaveGuardController();
  async function navigate(next: NavigationPage) {
    if (await requestLeave()) setPage(next);
  }
  return (
    <>
      {page === "settings" ? <PageWithOwnSave {...props} /> : <div data-testid="library-page">Library</div>}
      <button type="button" data-testid="nav-library" onClick={() => void navigate("library")}>Library nav</button>
    </>
  );
}

/** A section that holds typed text outside the page draft, like a typed API key. */
function TypedSection({ save, discard, initiallyTyped }: { save: SaveHandler; discard: () => void; initiallyTyped: boolean }) {
  const [typed, setTyped] = useState(initiallyTyped);
  useLeaveGuard(typed, {
    save: async () => {
      const outcome = await save();
      if (outcome !== false && !(typeof outcome === "object" && outcome && !outcome.ok)) setTyped(false);
      return outcome;
    },
    discard: () => {
      discard();
      setTyped(false);
    },
  });
  return createElement("div", { "data-testid": "section-a" }, typed ? "typed" : "empty");
}

/** A page with its own dirty draft that swaps one scoped section for another. */
function ScopedPage({
  pageSave = async () => ({ ok: true }),
  pageDiscard = () => {},
  sectionSave = async () => ({ ok: true }),
  sectionDiscard = () => {},
  pageDirty = true,
  sectionTyped = true,
}: {
  pageSave?: SaveHandler;
  pageDiscard?: () => void;
  sectionSave?: SaveHandler;
  sectionDiscard?: () => void;
  pageDirty?: boolean;
  sectionTyped?: boolean;
}) {
  const scope = useLeaveGuardScope();
  const { requestLeave } = useLeaveGuardController();
  const [section, setSection] = useState<"a" | "b">("a");
  const [left, setLeft] = useState(false);
  useLeaveGuard(pageDirty, { save: pageSave, discard: pageDiscard });
  if (left) return createElement("div", { "data-testid": "left-page" }, "Left");
  return createElement("div", null,
    createElement(LeaveGuardScope, { scope },
      section === "a"
        ? createElement(TypedSection, { save: sectionSave, discard: sectionDiscard, initiallyTyped: sectionTyped })
        : createElement("div", { "data-testid": "section-b" }, "B")),
    createElement("button", {
      type: "button",
      "data-testid": "switch-section",
      onClick: () => void scope.requestLeave().then((allowed) => { if (allowed) setSection("b"); }),
    }, "Switch"),
    createElement("button", {
      type: "button",
      "data-testid": "leave-page",
      onClick: () => void requestLeave().then((allowed) => { if (allowed) setLeft(true); }),
    }, "Leave"),
  );
}

async function render(node: ReactNode) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n }, node)));
}

function dialog(): HTMLDialogElement | null {
  return document.querySelector<HTMLDialogElement>("dialog[open]");
}

function namedButton(scope: ParentNode, label: string): HTMLButtonElement {
  const found = [...scope.querySelectorAll<HTMLButtonElement>("button")]
    .find((candidate) => candidate.textContent?.trim() === label);
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}

async function click(button: HTMLButtonElement) {
  await act(async () => button.click());
}

async function press(init: KeyboardEventInit) {
  const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  await act(async () => window.dispatchEvent(event));
  return event;
}

function installShellLauncher() {
  const config: Config = { ...defaults, tourCompleted: true, tourVersion: "0.8" };
  const launcher = {
    bootstrapped: true,
    bootstrapFailed: false,
    data: { config, accounts: [], instances: [], installedVersions: [], capabilities: {} },
    config,
    manifest: null,
    activeAccount: undefined,
    accountAppearance: { skinUrl: undefined },
    selectedInstance: undefined,
    selectedVersion: undefined,
    selectedVersionId: "",
    selectedRunningGame: undefined,
    running: [],
    preparing: false,
    progress: null,
    resourceProgress: null,
    logs: [],
    busy: "",
    notice: null,
    gamePid: undefined,
    reload: vi.fn(async () => {}),
    saveConfig: vi.fn(async (next: Config) => next),
    setConfig: vi.fn(),
    selectInstance: vi.fn(),
    selectVersion: vi.fn(),
    launch: vi.fn(async () => {}),
    launchMultiplayer: vi.fn(async () => {}),
    stop: vi.fn(async () => {}),
    cancelPreparation: vi.fn(async () => {}),
    run: vi.fn(async (_label: string, action: () => Promise<unknown>) => action()),
    dismissNotice: vi.fn(),
    refresh: vi.fn(async () => true),
    watchSelection: () => () => true,
  };
  shellState.launcher = launcher as unknown as LauncherContextValue;
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  Object.defineProperty(HTMLElement.prototype, "scrollTo", { configurable: true, value: vi.fn() });
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", {
    configurable: true,
    value: function (this: HTMLDialogElement) { this.open = true; },
  });
  Object.defineProperty(HTMLDialogElement.prototype, "close", {
    configurable: true,
    value: function (this: HTMLDialogElement) {
      this.open = false;
      this.dispatchEvent(new Event("close"));
    },
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  document.querySelectorAll("dialog").forEach((dialogElement) => dialogElement.remove());
  if (originalScrollTo) Object.defineProperty(HTMLElement.prototype, "scrollTo", { configurable: true, value: originalScrollTo });
  else Reflect.deleteProperty(HTMLElement.prototype, "scrollTo");
  close.enabled = false;
  vi.restoreAllMocks();
});

function beginImageWrite() {
  const tx = { objectStore: () => ({ put: vi.fn() }), onabort: () => {}, oncomplete: () => {} };
  const db = { transaction: () => tx } as unknown as IDBDatabase;
  const rows = historyRows(1, [{ role: "user", images: [{ id: 1, url: "Aurora" }] }]);
  void saveRows(db, 1, rows, []).catch(() => {});
  return tx;
}

describe("leave guard", () => {
  it("replaces the whole Aurora chat after an overlapping question save aborts", async () => {
    const transactions: { put: ReturnType<typeof vi.fn>; oncomplete: () => void; onabort: () => void }[] = [];
    const db = { transaction() {
      const put = vi.fn();
      const tx = { put, objectStore: () => ({ put, delete: vi.fn() }), oncomplete() {}, onabort() {} };
      transactions.push(tx);
      return tx;
    } } as unknown as IDBDatabase;
    const question = { role: "user", content: "Aurora?", images: [{ id: 1, url: "Aurora" }] };
    const warn = vi.fn();
    function Chat({ answered }: { answered: boolean }) {
      useSaveChat(db, 1, undefined, answered ? [question, { role: "assistant", content: "Yes" }] : [question], warn);
      return null;
    }
    vi.stubGlobal("IDBKeyRange", { bound: vi.fn() });
    try {
      await render(<Chat answered={false} />);
      await render(<Chat answered />);
      const opened = transactions.length;
      const done = vi.fn();
      void pendingHistoryWrites()!.then(done);
      await act(async () => transactions[0].onabort());
      expect(warn).toHaveBeenCalledOnce();
      expect(done).not.toHaveBeenCalled();
      await act(async () => transactions[1].oncomplete());
      expect(done).toHaveBeenCalledWith(false);
      expect(transactions[1].put.mock.calls.map(([row]) => row.content)).toEqual(["Aurora?", "Yes"]);
      expect(opened).toBe(1);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it.each(["close", "install"])("blocks Aurora %s after a save aborts inside Discover confirmation", async kind => {
    close.enabled = true;
    close.finish.mockClear();
    close.stage.mockClear();
    const decision = deferred<boolean>();
    const confirm = vi.fn(() => decision.promise);
    const result = vi.fn();
    function ChatAndQueue() {
      useImageHistory();
      useLeaveConfirmation(true, confirm);
      const { requestLeave } = useLeaveGuardController();
      return <button onClick={() => void requestLeave("install").then(result)}>Install</button>;
    }
    await render(<LeaveGuardProvider><ChatAndQueue /></LeaveGuardProvider>);
    if (kind === "close") await act(async () => { close.listen.mock.calls.at(-1)![0](); });
    else await click(namedButton(container, "Install"));
    expect(confirm).toHaveBeenCalledOnce();
    const tx = beginImageWrite();
    await act(async () => tx.onabort());
    await act(async () => decision.resolve(true));
    if (kind === "close") {
      expect(close.finish).not.toHaveBeenCalled();
      expect(close.stage).toHaveBeenLastCalledWith("cancel");
    } else expect(result).toHaveBeenCalledWith(false);
  });

  it("cancels closing Aurora when a pending Lumen image write aborts", async () => {
    close.enabled = true;
    close.finish.mockClear();
    close.stage.mockClear();
    function Chat() {
      useImageHistory();
      return null;
    }
    await render(<LeaveGuardProvider><Chat /></LeaveGuardProvider>);
    const tx = beginImageWrite();
    await act(async () => { close.listen.mock.calls.at(-1)![0](); });
    expect(close.finish).not.toHaveBeenCalled();
    await act(async () => tx.onabort());
    expect(close.finish).not.toHaveBeenCalled();
    expect(close.stage).toHaveBeenLastCalledWith("cancel");
    await act(async () => { close.listen.mock.calls.at(-1)![0](); });
    expect(close.finish).toHaveBeenCalledOnce();
  });

  it("waits for Aurora image saves started during Discover confirmation before an update", async () => {
    const decision = deferred<boolean>();
    const confirm = vi.fn(() => decision.promise);
    const result = vi.fn();
    function ChatAndQueue() {
      useImageHistory();
      useLeaveConfirmation(true, confirm);
      const { requestLeave } = useLeaveGuardController();
      return <button onClick={() => void requestLeave("install").then(result)}>Install</button>;
    }
    await render(<LeaveGuardProvider><ChatAndQueue /></LeaveGuardProvider>);
    await click(namedButton(container, "Install"));
    expect(confirm).toHaveBeenCalledOnce();
    const tx = beginImageWrite();
    await act(async () => decision.resolve(true));
    const early = result.mock.calls.length;
    await act(async () => tx.oncomplete());
    expect(early).toBe(0);
    expect(result).toHaveBeenCalledWith(true);
    expect(confirm).toHaveBeenCalledOnce();
  });

  it("defers a late Aurora history effect until native close is blocked", async () => {
    close.enabled = true;
    close.finish.mockClear();
    const tx = { objectStore: () => ({ put: vi.fn() }), oncomplete() {} };
    const transaction = vi.fn(() => tx);
    const db = { transaction } as unknown as IDBDatabase;
    const rows = historyRows(1, [{ role: "user", images: [{ id: 1, url: "Aurora" }] }]);
    await render(<LeaveGuardProvider />);
    await act(async () => { close.listen.mock.calls.at(-1)![0](); });
    expect(close.finish).toHaveBeenCalledOnce();
    const saved = saveRows(db, 1, rows, []);
    const early = transaction.mock.calls.length;
    await act(async () => close.blocked());
    expect(transaction).toHaveBeenCalledOnce();
    tx.oncomplete();
    await saved;
    expect(early).toBe(0);
  });

  it("prevents edits after Aurora approves closing and restores interaction on cancellation", async () => {
    close.enabled = true;
    close.finish.mockClear();
    await render(createElement(LeaveGuardProvider, null, createElement(Harness, { initialDirty: false })));
    const request = () => close.listen.mock.calls.at(-1)![0]();
    await act(async () => { request(); });
    expect(document.body.hasAttribute("inert")).toBe(true);
    const shortcut = vi.fn();
    window.addEventListener("keydown", shortcut, { once: true });
    window.dispatchEvent(new KeyboardEvent("keydown", { key: ",", ctrlKey: true }));
    expect(shortcut).not.toHaveBeenCalled();
    await act(async () => { request(); });
    expect(close.finish).toHaveBeenCalledOnce();
    await act(async () => { close.blocked(); });
    expect(document.body.hasAttribute("inert")).toBe(false);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: ",", ctrlKey: true }));
    expect(shortcut).toHaveBeenCalledOnce();
    close.finish.mockRejectedValueOnce(new Error("delivery failed"));
    await act(async () => { request(); });
    expect(close.finish).toHaveBeenCalledTimes(2);
    expect(document.body.hasAttribute("inert")).toBe(false);
  });

  it("keeps a late Aurora crash report inert until a blocked close restores interaction", async () => {
    close.enabled = true;
    const report = (open: boolean) => <LeaveGuardProvider>
      <Dialog open={open} title="Aurora crash report" onOpenChange={() => {}} />
    </LeaveGuardProvider>;
    await render(report(false));
    await act(async () => { close.listen.mock.calls.at(-1)![0](); });
    expect(document.body.hasAttribute("inert")).toBe(true);

    // The diagnosis can arrive while native shutdown is still stopping servers.
    await render(report(true));
    const late = dialog()!;
    expect(late.hasAttribute("inert")).toBe(true);
    await act(async () => { close.blocked(); });
    expect(late.open).toBe(true);
    expect(late.hasAttribute("inert")).toBe(false);
  });

  it("replays an early Aurora close only after native registration is acknowledged", async () => {
    close.enabled = true;
    close.finish.mockClear();
    close.ready.mockResolvedValueOnce(undefined);
    await render(createElement(LeaveGuardProvider, null, createElement(Harness, { initialDirty: false })));
    await act(async () => { close.listen.mock.calls.at(-1)![0](); });
    expect(close.finish).not.toHaveBeenCalled();
    await act(async () => { close.ack({ payload: true }); });
    expect(close.finish).toHaveBeenCalledOnce();
    expect(document.body.hasAttribute("inert")).toBe(true);
  });

  it("retries a stalled Aurora readiness message without duplicating listeners", async () => {
    close.enabled = true;
    close.listen.mockClear();
    close.ready.mockClear().mockImplementationOnce(() => new Promise<void>(() => {}));
    vi.useFakeTimers();
    try {
      await render(createElement(LeaveGuardProvider, null, createElement(Harness)));
      await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
      expect(close.ready).toHaveBeenCalledTimes(2);
      expect(close.listen).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
  });

  it("retries Aurora listener and readiness failures before handling an unsaved draft", async () => {
    close.enabled = true;
    close.finish.mockClear();
    close.ready.mockClear().mockRejectedValueOnce(new Error("delivery failed")).mockResolvedValueOnce(undefined);
    close.listen.mockRejectedValueOnce(new Error("listener failed"));
    vi.useFakeTimers();
    try {
      await render(createElement(LeaveGuardProvider, null, createElement(Harness)));
      await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
      expect(close.ready).toHaveBeenCalledTimes(3);
      await act(async () => { close.listen.mock.calls.at(-1)![0](); });
      expect(dialog()?.textContent).toContain("before closing the launcher");
      expect(close.finish).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("holds Aurora open on a native close until a running save has finished", async () => {
    close.enabled = true;
    close.listen.mockClear();
    close.finish.mockClear();
    const pending = deferred<LeaveGuardSaveResult>();
    await render(createElement(LeaveGuardProvider, null, createElement(OwnSaveHarness, {
      pendingSave: pending.promise, save: vi.fn(), discard: vi.fn(),
    })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="page-save"]')!);
    expect(close.listen).toHaveBeenCalled();
    expect(close.ready).toHaveBeenCalled();
    await act(async () => {
      close.listen.mock.calls.at(-1)![0]();
      close.listen.mock.calls.at(-1)![0]();
    });
    expect(close.finish).not.toHaveBeenCalled();
    await act(async () => pending.resolve({ ok: true }));
    expect(close.finish).toHaveBeenCalledTimes(1);
    expect(close.stage).toHaveBeenCalledWith("settings");
  });

  it("cancels a slow Aurora close without interrupting its save or closing on a late reply", async () => {
    close.enabled = true;
    close.finish.mockClear();
    const pending = deferred<LeaveGuardSaveResult>();
    await render(createElement(LeaveGuardProvider, null, createElement(OwnSaveHarness, {
      pendingSave: pending.promise, save: vi.fn(), discard: vi.fn(),
    })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="page-save"]')!);
    vi.useFakeTimers();
    try {
      await act(async () => { close.listen.mock.calls.at(-1)![0](); });
      await act(async () => { await vi.advanceTimersByTimeAsync(10_001); });
      await act(async () => pending.resolve({ ok: true }));
      expect(close.finish).not.toHaveBeenCalled();
      await act(async () => { close.listen.mock.calls.at(-1)![0](); });
      expect(close.finish).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps Aurora open when a close would discard an unsaved draft", async () => {
    close.enabled = true;
    close.finish.mockClear();
    await render(createElement(LeaveGuardProvider, null, createElement(Harness)));
    await act(async () => { close.listen.mock.calls.at(-1)![0](); });
    expect(dialog()?.textContent).toContain("before closing the launcher");
    expect(close.stage).toHaveBeenLastCalledWith("decision");
    await click(namedButton(dialog()!, "Stay"));
    expect(close.stage).toHaveBeenLastCalledWith("cancel");
    expect(close.finish).not.toHaveBeenCalled();
  });

  it("lets navigation proceed when no page is dirty", async () => {
    await render(createElement(LeaveGuardProvider, null, createElement(Harness, { initialDirty: false })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);

    expect(dialog()).toBeNull();
    expect(container.querySelector('[data-testid="library-page"]')).not.toBeNull();
  });

  it("asks with Save, Discard and Stay when the current page is dirty", async () => {
    await render(createElement(LeaveGuardProvider, null, createElement(Harness)));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);

    const prompt = dialog();
    expect(prompt).not.toBeNull();
    expect(prompt?.textContent).toContain("Unsaved changes");
    expect(prompt?.textContent).toContain("Save your changes before leaving this page");
    expect(namedButton(prompt!, "Save")).toBeTruthy();
    expect(namedButton(prompt!, "Discard")).toBeTruthy();
    expect(namedButton(prompt!, "Stay")).toBeTruthy();
    expect(container.querySelector('[data-testid="settings-page"]')).not.toBeNull();
  });

  it("saves first and only then navigates when Save succeeds", async () => {
    const save = vi.fn(async () => ({ ok: true }) as const);
    await render(createElement(LeaveGuardProvider, null, createElement(Harness, { save })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);
    await click(namedButton(dialog()!, "Save"));

    expect(save).toHaveBeenCalledTimes(1);
    expect(dialog()).toBeNull();
    expect(container.querySelector('[data-testid="library-page"]')).not.toBeNull();
  });

  it("stays and shows the save error when Save fails", async () => {
    const save = vi.fn(async () => ({ ok: false as const, message: "The settings file is read-only." }));
    await render(createElement(LeaveGuardProvider, null, createElement(Harness, { save })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);
    await click(namedButton(dialog()!, "Save"));

    expect(dialog()).not.toBeNull();
    expect(dialog()?.textContent).toContain("The settings file is read-only.");
    expect(container.querySelector('[data-testid="settings-page"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="library-page"]')).toBeNull();
  });

  it("treats a save handler that returns nothing as success", async () => {
    const save = vi.fn();
    await render(createElement(LeaveGuardProvider, null, createElement(Harness, { save: () => { save(); } })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);
    await click(namedButton(dialog()!, "Save"));

    expect(save).toHaveBeenCalledTimes(1);
    expect(dialog()).toBeNull();
    expect(container.querySelector('[data-testid="library-page"]')).not.toBeNull();
  });

  it("shows the generic error when the save handler rejects", async () => {
    const save = vi.fn(async () => { throw new Error("backend detail"); });
    await render(createElement(LeaveGuardProvider, null, createElement(Harness, { save })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);
    await click(namedButton(dialog()!, "Save"));

    expect(dialog()).not.toBeNull();
    expect(dialog()?.textContent).toContain("Your changes could not be saved.");
    expect(dialog()?.textContent).not.toContain("backend detail");
  });

  it("discards the draft and navigates", async () => {
    const discard = vi.fn();
    await render(createElement(LeaveGuardProvider, null, createElement(Harness, { discard })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);
    await click(namedButton(dialog()!, "Discard"));

    expect(discard).toHaveBeenCalledTimes(1);
    expect(dialog()).toBeNull();
    expect(container.querySelector('[data-testid="library-page"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="draft"]')?.textContent).toBe("saved");
  });

  it("closes the prompt, keeps the page and restores focus when the user stays", async () => {
    await render(createElement(LeaveGuardProvider, null, createElement(Harness)));
    const nav = container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!;
    nav.focus();
    await click(nav);
    await click(namedButton(dialog()!, "Stay"));

    expect(dialog()).toBeNull();
    expect(container.querySelector('[data-testid="settings-page"]')).not.toBeNull();
    expect(document.activeElement).toBe(nav);
  });

  it("sends keyboard shortcuts and the navigation bar through the guard", async () => {
    await render(createElement(LeaveGuardProvider, null, createElement(Harness)));

    await press({ key: "2", ctrlKey: true });
    expect(dialog()).not.toBeNull();
    expect(container.querySelector('[data-testid="settings-page"]')).not.toBeNull();

    await click(namedButton(dialog()!, "Stay"));
    expect(dialog()).toBeNull();

    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);
    expect(dialog()).not.toBeNull();
    await click(namedButton(dialog()!, "Discard"));

    expect(container.querySelector('[data-testid="library-page"]')).not.toBeNull();
  });

  it("waits out a save the page already started and leaves once it succeeds, without asking", async () => {
    const pending = deferred<LeaveGuardSaveResult>();
    const save = vi.fn(async () => ({ ok: true }) as const);
    const discard = vi.fn();
    await render(createElement(LeaveGuardProvider, null, createElement(OwnSaveHarness, { pendingSave: pending.promise, save, discard })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="page-save"]')!);
    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);

    expect(dialog()).toBeNull();
    expect(container.querySelector('[data-testid="library-page"]')).toBeNull();

    await act(async () => pending.resolve({ ok: true }));

    expect(dialog()).toBeNull();
    expect(container.querySelector('[data-testid="library-page"]')).not.toBeNull();
    expect(save).not.toHaveBeenCalled();
    expect(discard).not.toHaveBeenCalled();
  });

  it("shows the real failure of a save the page already started and offers Discard only afterwards", async () => {
    const pending = deferred<LeaveGuardSaveResult>();
    await render(createElement(LeaveGuardProvider, null, createElement(OwnSaveHarness, {
      pendingSave: pending.promise, save: async () => ({ ok: true }), discard: () => {},
    })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="page-save"]')!);
    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);

    await act(async () => pending.resolve({ ok: false, message: "The settings file is read-only." }));

    const prompt = dialog()!;
    expect(prompt).not.toBeNull();
    expect(prompt.textContent).toContain("The settings file is read-only.");
    expect(prompt.textContent).not.toContain("still being saved");
    expect(prompt.textContent).not.toContain("Your changes could not be saved.");
    expect(namedButton(prompt, "Discard").disabled).toBe(false);
    expect(container.querySelector('[data-testid="page-save"]')).not.toBeNull();
  });

  it("asks again when changes remain after the page's own save finished", async () => {
    const pending = deferred<LeaveGuardSaveResult>();
    await render(createElement(LeaveGuardProvider, null, createElement(OwnSaveHarness, {
      pendingSave: pending.promise, save: async () => ({ ok: true }), discard: () => {}, staysDirty: true,
    })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="page-save"]')!);
    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);
    await act(async () => pending.resolve({ ok: true }));

    const prompt = dialog()!;
    expect(prompt).not.toBeNull();
    expect(prompt.textContent).not.toContain("still being saved");
    expect(namedButton(prompt, "Discard").disabled).toBe(false);
    expect(namedButton(prompt, "Save").disabled).toBe(false);
    expect(container.querySelector('[data-testid="library-page"]')).toBeNull();
  });

  it("waits for a running save even when the page already reports its draft as clean", async () => {
    const pending = deferred<LeaveGuardSaveResult>();
    await render(createElement(LeaveGuardProvider, null, createElement(OwnSaveHarness, {
      pendingSave: pending.promise, save: async () => ({ ok: true }), discard: () => {}, cleanWhileSaving: true,
    })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="page-save"]')!);
    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);

    expect(dialog()).toBeNull();
    expect(container.querySelector('[data-testid="library-page"]')).toBeNull();

    await act(async () => pending.resolve({ ok: true }));

    expect(dialog()).toBeNull();
    expect(container.querySelector('[data-testid="library-page"]')).not.toBeNull();
  });

  it("keeps the page when the user stays on a prompt opened for typed text while the page's own save runs", async () => {
    const pending = deferred<LeaveGuardSaveResult>();
    await render(createElement(LeaveGuardProvider, null, createElement(OwnSaveWithTyped, {
      pendingSave: pending.promise, save: async () => ({ ok: true }), discard: () => {},
    })));
    await click(container.querySelector<HTMLButtonElement>('[data-testid="page-save"]')!);
    await click(container.querySelector<HTMLButtonElement>('[data-testid="nav-library"]')!);

    const prompt = dialog()!;
    expect(prompt).not.toBeNull();
    expect(prompt.textContent).toContain("Your changes are still being saved.");
    await click(namedButton(prompt, "Stay"));
    expect(dialog()).toBeNull();

    await act(async () => pending.resolve({ ok: true }));

    expect(dialog()).toBeNull();
    expect(container.querySelector('[data-testid="library-page"]')).toBeNull();
    expect(container.querySelector('[data-testid="page-save"]')).not.toBeNull();
  });

  it("shares one running save between callers and starts a new one after it settled", async () => {
    let shared: ReturnType<typeof useSharedSave<boolean>> | null = null;
    function Probe() {
      shared = useSharedSave<boolean>();
      return null;
    }
    await render(createElement(Probe));
    const first = deferred<boolean>();
    const task = vi.fn(() => first.promise);
    const one = shared!.run(task);
    const two = shared!.run(task);
    expect(two).toBe(one);
    expect(shared!.current()).toBe(one);
    expect(task).toHaveBeenCalledTimes(1);

    await act(async () => first.resolve(true));
    await expect(one).resolves.toBe(true);
    expect(shared!.current()).toBeNull();
    const next = vi.fn(async () => false);
    await expect(shared!.run(next)).resolves.toBe(false);
    expect(next).toHaveBeenCalledTimes(1);
  });

  it("guards the real AppShell navigation for shortcuts and the navigation bar", async () => {
    installShellLauncher();
    await render(createElement(AppShell));

    const main = container.querySelector<HTMLElement>("main")!;
    expect(main.dataset.currentPage).toBe("home");

    await press({ key: "5", ctrlKey: true });
    expect(main.dataset.currentPage).toBe("settings");
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 30)); });
    expect(container.querySelector('[data-test-page="settings"]')).not.toBeNull();

    await act(async () => namedButton(container, "Make dirty").click());
    await press({ key: "2", ctrlKey: true });
    expect(dialog()).not.toBeNull();
    expect(main.dataset.currentPage).toBe("settings");

    await click(namedButton(dialog()!, "Stay"));
    await act(async () => container.querySelector<HTMLButtonElement>('[data-nav="library"]')!.click());
    expect(dialog()).not.toBeNull();
    expect(main.dataset.currentPage).toBe("settings");

    await click(namedButton(dialog()!, "Discard"));
    expect(dialog()).toBeNull();
    expect(main.dataset.currentPage).toBe("library");
  });

  describe("scoped sections", () => {
    const switchButton = () => container.querySelector<HTMLButtonElement>('[data-testid="switch-section"]')!;
    const leaveButton = () => container.querySelector<HTMLButtonElement>('[data-testid="leave-page"]')!;
    const shown = (id: string) => container.querySelector(`[data-testid="${id}"]`) !== null;

    it("asks about only the section's own unsaved text on a switch, and Discard clears only that", async () => {
      const pageDiscard = vi.fn();
      const sectionDiscard = vi.fn();
      await render(createElement(LeaveGuardProvider, null, createElement(ScopedPage, { pageDiscard, sectionDiscard })));
      await click(switchButton());

      const prompt = dialog();
      expect(prompt?.textContent).toContain("Save your changes before switching to another section");
      expect(shown("section-a")).toBe(true);
      await click(namedButton(prompt!, "Discard"));

      expect(dialog()).toBeNull();
      expect(sectionDiscard).toHaveBeenCalledTimes(1);
      expect(pageDiscard).not.toHaveBeenCalled();
      expect(shown("section-b")).toBe(true);
    });

    it("saves only the section from a switch prompt and keeps the section when that save fails", async () => {
      const pageSave = vi.fn(async () => ({ ok: true }) as const);
      const sectionSave = vi.fn<SaveHandler>(async () => ({ ok: false, message: "Typed text could not be saved." }));
      await render(createElement(LeaveGuardProvider, null, createElement(ScopedPage, { pageSave, sectionSave })));
      await click(switchButton());
      await click(namedButton(dialog()!, "Save"));

      expect(sectionSave).toHaveBeenCalledTimes(1);
      expect(pageSave).not.toHaveBeenCalled();
      expect(dialog()?.textContent).toContain("Typed text could not be saved.");
      expect(shown("section-a")).toBe(true);

      sectionSave.mockImplementation(async () => ({ ok: true }));
      await click(namedButton(dialog()!, "Save"));
      expect(dialog()).toBeNull();
      expect(pageSave).not.toHaveBeenCalled();
      expect(shown("section-b")).toBe(true);
    });

    it("switches without asking while only the page draft is dirty", async () => {
      await render(createElement(LeaveGuardProvider, null, createElement(ScopedPage, { sectionTyped: false })));
      await click(switchButton());
      expect(dialog()).toBeNull();
      expect(shown("section-b")).toBe(true);
    });

    it("keeps guarding the whole page with the section's registrations", async () => {
      const pageSave = vi.fn(async () => ({ ok: true }) as const);
      const sectionSave = vi.fn(async () => ({ ok: true }) as const);
      await render(createElement(LeaveGuardProvider, null, createElement(ScopedPage, { pageSave, sectionSave })));
      await click(leaveButton());
      expect(dialog()?.textContent).toContain("Save your changes before leaving this page");
      await click(namedButton(dialog()!, "Save"));
      expect(pageSave).toHaveBeenCalledTimes(1);
      expect(sectionSave).toHaveBeenCalledTimes(1);
      expect(shown("left-page")).toBe(true);
    });

    it("checks the whole page after a section prompt that a page leave arrived during", async () => {
      const pageDiscard = vi.fn();
      await render(createElement(LeaveGuardProvider, null, createElement(ScopedPage, { pageDiscard })));
      await click(switchButton());
      expect(dialog()?.textContent).toContain("switching to another section");
      // A shortcut can still reach the shell while the section prompt is open.
      await click(leaveButton());
      await click(namedButton(dialog()!, "Discard"));

      expect(shown("section-b")).toBe(true);
      expect(shown("left-page")).toBe(false);
      expect(dialog()?.textContent).toContain("Save your changes before leaving this page");
      expect(pageDiscard).not.toHaveBeenCalled();
      await click(namedButton(dialog()!, "Stay"));
      expect(dialog()).toBeNull();
      expect(shown("left-page")).toBe(false);
    });
  });
});
