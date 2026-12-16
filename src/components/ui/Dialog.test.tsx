// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse, type AtRule, type Node, type Rule } from "postcss";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { Dialog } from "./Dialog";
import { modalPresence } from "../../app/modalPresence";
import { Segmented } from "./Segmented";

vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => ({ effects: "lite", reducedMotion: true }) }));
let root: Root, container: HTMLDivElement;
const originalShowModal = Object.getOwnPropertyDescriptor(HTMLDialogElement.prototype, "showModal");
const originalClose = Object.getOwnPropertyDescriptor(HTMLDialogElement.prototype, "close");
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value: function () { this.open = true; } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value: function () { this.open = false; } });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount()); container.remove(); vi.restoreAllMocks(); vi.unstubAllGlobals();
  if (originalShowModal) Object.defineProperty(HTMLDialogElement.prototype, "showModal", originalShowModal);
  else Reflect.deleteProperty(HTMLDialogElement.prototype, "showModal");
  if (originalClose) Object.defineProperty(HTMLDialogElement.prototype, "close", originalClose);
  else Reflect.deleteProperty(HTMLDialogElement.prototype, "close");
});

it("tabs out of an arrow-focused manual tab in DOM order and returns to the selected tab", async () => {
  const change = vi.fn(), i18n = createLauncherI18n("en-US", "en-US"); await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>
    <Dialog open onOpenChange={() => {}} title="Sign in">
      <Segmented semantic="tabs" activation="manual" label="Method" value="first" onChange={change}
        options={[{ value: "first", label: "First" }, { value: "last", label: "Last" }]} />
      <button id="panel-action">Panel action</button>
    </Dialog>
  </I18nextProvider>));
  const [first, last] = [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
  const panel = container.querySelector<HTMLButtonElement>("#panel-action")!;
  await act(async () => { first.focus(); first.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true })); });
  expect(document.activeElement).toBe(last);
  expect(first.tabIndex).toBe(0); expect(last.tabIndex).toBe(-1);
  await act(async () => last.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })));
  expect(document.activeElement).toBe(panel);
  await act(async () => panel.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true })));
  expect(document.activeElement).toBe(first);
  expect(change).not.toHaveBeenCalled();
});

it("puts header actions in the header row between the title block and the close button", async () => {
  const i18n = createLauncherI18n("en-US", "en-US"); await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>
    <Dialog open onOpenChange={() => {}} title="Create" headerActions={<button id="mode">Mode</button>}>
      <p>Body</p>
    </Dialog>
  </I18nextProvider>));
  const header = container.querySelector(".vx-dialog__header")!;
  const children = [...header.children];
  expect(children).toHaveLength(3);
  expect(children[1].className).toBe("vx-dialog__header-actions");
  expect(children[1].querySelector("#mode")).not.toBeNull();
  expect(children[2].hasAttribute("data-dialog-close")).toBe(true);
});

it("moves focus out of a closing dialog at once, before the queued close event", async () => {
  const i18n = createLauncherI18n("en-US", "en-US"); await i18n.initPromise;
  const opener = document.createElement("button"); opener.id = "opener"; document.body.append(opener);
  const view = (open: boolean) => <I18nextProvider i18n={i18n}>
    <Dialog open={open} onOpenChange={() => {}} title="Search"><input id="query" /></Dialog>
  </I18nextProvider>;
  for (const from of ["opener", "body"]) {
    if (from === "opener") opener.focus(); else opener.blur();
    await act(async () => root.render(view(true)));
    expect(document.activeElement?.id).toBe("query");
    await act(async () => root.render(view(false)));
    // The mocked close queues no close event, as a busy browser: a key pressed now
    // must not land in the closed dialog's field.
    expect(container.querySelector("dialog")!.contains(document.activeElement)).toBe(false);
    expect(document.activeElement).toBe(from === "opener" ? opener : document.body);
  }
  opener.remove();
});
async function renderDialog(children: React.ReactNode, footer?: React.ReactNode) {
  const i18n = createLauncherI18n("en-US", "en-US"); await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>
    <Dialog open onOpenChange={() => {}} title="Keyboard shortcuts" footer={footer}>{children}</Dialog>
  </I18nextProvider>));
  return container.querySelector<HTMLDialogElement>("dialog")!;
}

it("starts a dialog without input controls on its heading, then tabs to the close button", async () => {
  const action = vi.fn();
  const dialog = await renderDialog(<p>Ctrl + 1 opens Play.</p>,
    <button id="show-tour" onClick={action}>Show the welcome setup</button>);
  const heading = dialog.querySelector<HTMLElement>(".vx-dialog__header h2")!;
  expect(document.activeElement).toBe(heading);
  expect(document.activeElement).not.toBe(dialog.querySelector("[data-dialog-close]"));
  expect(document.activeElement).not.toBe(dialog.querySelector("#show-tour"));
  expect(heading.getAttribute("tabindex")).toBe("-1");
  await act(async () => heading.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })));
  expect(document.activeElement).toBe(dialog.querySelector("[data-dialog-close]"));
  expect(action).not.toHaveBeenCalled();
});

it("tabs through disclosures and scrolling regions in both directions", async () => {
  const dialog = await renderDialog(<>
    <input id="name" />
    <details><summary id="more">More</summary></details>
    <div id="log" role="log" tabIndex={0}>Lines</div>
  </>, <button id="done">Done</button>);
  const order = ["name", "more", "log", "done"];
  const press = (shiftKey = false) => act(async () => document.activeElement!
    .dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey, bubbles: true, cancelable: true })));
  expect(document.activeElement?.id).toBe("name");
  const seen = [document.activeElement!.id];
  for (let i = 0; i < 3; i += 1) { await press(); seen.push(document.activeElement!.id); }
  expect(seen).toEqual(order);
  await press();
  expect(document.activeElement).toBe(dialog.querySelector("[data-dialog-close]"));
  await press(true); await press(true); await press(true);
  expect(document.activeElement?.id).toBe("more");
});

it("lets an explicit autofocus win over the close button and over a field", async () => {
  let dialog = await renderDialog(<p>Remove it?</p>, <>
    <button id="cancel" data-dialog-autofocus="true">Cancel</button><button id="accept">Remove</button>
  </>);
  expect(document.activeElement).toBe(dialog.querySelector("#cancel"));
  await act(async () => root.render(<></>));
  dialog = await renderDialog(<><input id="name" aria-label="Name" /><textarea id="notes" aria-label="Notes" data-dialog-autofocus="" /></>);
  expect(document.activeElement).toBe(dialog.querySelector("#notes"));
});

it("still starts on the first input control ahead of body buttons", async () => {
  const dialog = await renderDialog(<><button id="browse">Browse</button><input id="path" aria-label="Path" /></>);
  expect(document.activeElement).toBe(dialog.querySelector("#path"));
});

async function renderDescribed(description: string) {
  const i18n = createLauncherI18n("en-US", "en-US"); await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>
    <Dialog open onOpenChange={() => {}} title="Change loader" description={description} />
  </I18nextProvider>));
  const dialog = container.querySelector<HTMLDialogElement>("dialog")!;
  return { dialog, paragraphs: [...dialog.querySelectorAll<HTMLParagraphElement>(".vx-dialog__header p")] };
}

it("shows a description with blank lines as separate paragraphs that all describe the dialog", async () => {
  const { dialog, paragraphs } = await renderDescribed("Backup failed.\r\n\r\nChange the loader anyway?\n \n\nWorlds can lose modded blocks.");
  expect(paragraphs.map(paragraph => paragraph.textContent)).toEqual(["Backup failed.", "Change the loader anyway?", "Worlds can lose modded blocks."]);
  expect(dialog.getAttribute("aria-describedby")!.split(" ")).toEqual(paragraphs.map(paragraph => paragraph.id));
  expect(new Set(paragraphs.map(paragraph => paragraph.id)).size).toBe(3);
});

it("keeps a one-paragraph description as a single described paragraph", async () => {
  const { dialog, paragraphs } = await renderDescribed("Remove this server from the list?");
  expect(paragraphs.map(paragraph => paragraph.textContent)).toEqual(["Remove this server from the list?"]);
  expect(dialog.getAttribute("aria-describedby")).toBe(paragraphs[0].id);
  await act(async () => root.render(<></>));
  const empty = await renderDescribed("");
  expect(empty.paragraphs).toEqual([]);
  expect(empty.dialog.hasAttribute("aria-describedby")).toBe(false);
});

function insideOverrides(rule: Rule): boolean {
  for (let parent: Node["parent"] = rule.parent; parent; parent = parent.parent) {
    if (parent.type === "atrule" && (parent as AtRule).name === "layer" && (parent as AtRule).params.trim() === "overrides") return true;
  }
  return false;
}

it("fades the backdrop by opacity and never animates or overrides its blur outside the overrides layer", () => {
  // The dialog rules moved from global.css and surfaces.css into overlays.css
  // (DL-01). The blur belongs to the resting scrim alone: no open-state rule
  // and no transition may touch it outside the overrides layer.
  const backdropFilters: string[] = [];
  const transitions: string[] = [];
  for (const file of ["src/design/overlays.css", "src/design/surfaces.css", "src/design/global.css"]) {
    parse(readFileSync(file, "utf8")).walkRules((rule) => {
      const paintsBackdrop = rule.selectors.some(selector => selector.includes("::backdrop"));
      rule.walkDecls((declaration) => {
        if (declaration.prop === "backdrop-filter" && paintsBackdrop && !insideOverrides(rule)) {
          backdropFilters.push(`${file}: ${rule.selector} { ${declaration.prop}: ${declaration.value} }`);
        }
        if (declaration.prop === "transition" && declaration.value.includes("backdrop-filter")) {
          transitions.push(declaration.value);
        }
      });
    });
  }
  expect(backdropFilters).toEqual(["src/design/overlays.css: .vx-dialog::backdrop { backdrop-filter: blur(12px) }"]);
  expect(transitions).toEqual([]);
});

it("renders the error as one danger announcement before the footer", async () => {
  const i18n = createLauncherI18n("en-US", "en-US"); await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>
    <Dialog open title="Create instance" onOpenChange={() => {}} error="Choose a different name" footer={<button>Retry</button>}>
      <label>Name <input /></label>
    </Dialog>
  </I18nextProvider>));
  const [notice] = container.querySelectorAll('[role="alert"]');
  expect(container.querySelectorAll('[role="alert"]')).toHaveLength(1);
  expect(notice.textContent).toBe("Choose a different name");
  expect(notice.getAttribute("data-tone")).toBe("danger");
  // It opens in its own collapse between the body and the footer, so the footer glides down.
  expect(notice.closest(".vx-collapse")!.previousElementSibling).toBe(container.querySelector(".vx-dialog__body"));
  expect(notice.closest(".vx-collapse")!.nextElementSibling).toBe(container.querySelector(".vx-dialog__footer"));
});

it("lets the body follow its content, unless the dialog keeps a fixed size", async () => {
  // Closed: the body is there either way, and no modal presence outlives the test.
  await act(async () => root.render(<Dialog open={false} title="Install" onOpenChange={() => {}}><p>Body</p></Dialog>));
  const body = container.querySelector(".vx-dialog__body")!;
  expect(body.classList.contains("vx-size-glide")).toBe(true);
  expect(body.querySelector(".vx-dialog__flow > p")?.textContent).toBe("Body");
  await act(async () => root.render(<Dialog open={false} glide={false} title="Lumen" onOpenChange={() => {}}><p>Body</p></Dialog>));
  expect(container.querySelector(".vx-dialog__body")!.classList.contains("vx-size-glide")).toBe(false);
  expect(container.querySelector(".vx-dialog__body > p")?.textContent).toBe("Body");
});

it("dismisses on a backdrop pointerdown as fast as Escape, never on a press inside", async () => {
  const change = vi.fn();
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>
    <Dialog open onOpenChange={change} title="Command palette"><button id="inside">Inside</button></Dialog>
  </I18nextProvider>));
  const dialog = container.querySelector<HTMLDialogElement>("dialog")!;
  dialog.getBoundingClientRect = () => new DOMRect(200, 100, 400, 300);
  await act(async () => {
    dialog.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, clientX: 300, clientY: 200 }));
  });
  expect(change).not.toHaveBeenCalled();
  await act(async () => {
    dialog.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, clientX: 40, clientY: 40 }));
  });
  expect(change).toHaveBeenCalledTimes(1);
  expect(change).toHaveBeenCalledWith(false);
});

it("keeps modal presence through exit and cancels a stale exit when reopened", async () => {
  vi.useFakeTimers();
  const i18n = createLauncherI18n("en-US", "en-US");
  const subscribe = vi.fn();
  const unsubscribe = modalPresence.subscribe(subscribe);
  try {
    const render = async (first: boolean, second: boolean) => {
      await act(async () => root.render(<I18nextProvider i18n={i18n}>
        <Dialog open={first} title="First" onOpenChange={() => {}} />
        <Dialog open={second} title="Second" onOpenChange={() => {}} />
      </I18nextProvider>));
    };
    await render(true, true);
    expect(modalPresence.getSnapshot()).toBe(2);
    await render(false, true);
    await vi.advanceTimersByTimeAsync(79);
    expect(modalPresence.getSnapshot()).toBe(2);
    await render(true, false);
    await vi.advanceTimersByTimeAsync(80);
    expect(modalPresence.getSnapshot()).toBe(1);
    await render(false, false);
    expect(modalPresence.getSnapshot()).toBe(1);
    await vi.advanceTimersByTimeAsync(80);
    expect(modalPresence.getSnapshot()).toBe(0);
    expect(subscribe).toHaveBeenCalledTimes(4);
  } finally {
    unsubscribe();
    vi.useRealTimers();
  }
});
