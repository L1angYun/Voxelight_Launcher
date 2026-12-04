// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act, createElement, useState, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Badge } from "./Badge";
import { Button, IconButton } from "./Button";
import { Chip } from "./Chip";
import { ChoiceCard, ChoiceGroup } from "./ChoiceCard";
import { Dialog } from "./Dialog";
import { ErrorBanner, ErrorPanel } from "./ErrorSurface";
import { Field } from "./Field";
import { EmptyState, ToastRegion } from "./Feedback";
import { Kbd } from "./Kbd";
import { ListRow } from "./ListRow";
import { Notice } from "./Notice";
import { PageToolbar } from "./PageToolbar";
import { SearchField } from "./SearchField";
import { SectionHeading } from "./SectionHeading";
import { StatusMark } from "./StatusMark";
import { Rail, RailList, RailListItem, Workspace } from "./Workspace";

let root: Root;
let container: HTMLDivElement;

function render(node: ReactNode) {
  act(() => root.render(node));
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", {
    configurable: true,
    value: function () {
      this.open = true;
    },
  });
  Object.defineProperty(HTMLDialogElement.prototype, "close", {
    configurable: true,
    value: function () {
      this.open = false;
      this.dispatchEvent(new Event("close"));
    },
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("UI primitives", () => {
  it("keeps button hierarchy independent from semantic tone", () => {
    render(createElement(Button, { variant: "ghost", tone: "danger" }, "Delete"));
    const button = container.querySelector("button")!;
    expect(button.dataset.variant).toBe("ghost");
    expect(button.dataset.tone).toBe("danger");
    expect(button.querySelectorAll("button")).toHaveLength(0);
    render(createElement(IconButton, { label: "关闭", icon: "×" }));
    expect(container.querySelector("button")!.getAttribute("aria-label")).toBe("关闭");
  });

  it("does not invent an action for an empty state", () => {
    render(createElement(EmptyState, { title: "No instances" }));
    expect(container.querySelector("button")).toBeNull();
    expect(container.textContent).toContain("No instances");
  });

  it("supports panel and inline EmptyState variants with pixel corner tile on panel icons", () => {
    render(createElement(EmptyState, { title: "Empty panel", icon: createElement("span", null, "icon") }));
    const panel = container.querySelector<HTMLElement>(".vx-empty")!;
    expect(panel.dataset.variant).toBe("panel");
    expect(panel.classList.contains("vx-empty--panel")).toBe(true);
    expect(panel.querySelector(".vx-empty__icon.vx-icon-tile")).not.toBeNull();

    render(createElement(EmptyState, { title: "Empty inline", variant: "inline", icon: createElement("span", null, "icon") }));
    const inline = container.querySelector<HTMLElement>(".vx-empty")!;
    expect(inline.dataset.variant).toBe("inline");
    expect(inline.classList.contains("vx-empty--inline")).toBe(true);
    expect(inline.querySelector(".vx-icon-tile")).toBeNull();
  });

  it("connects field descriptions and errors to the control", () => {
    render(
      createElement(
        Field,
        { label: "Memory", description: "Maximum heap", error: "Too large" },
        createElement("input", { id: "memory", "aria-label": "Memory" }),
      ),
    );
    const input = container.querySelector("input")!;
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(input.getAttribute("aria-describedby")).toContain("field-description");
    expect(container.querySelector('[role="alert"]')!.textContent).toBe("Too large");
  });

  it("focuses the first dialog control, traps Tab, and restores the trigger on Escape", () => {
    const onChange = vi.fn();
    function Example() {
      const [open, setOpen] = useState(false);
      return createElement(
        "div",
        null,
        createElement("button", { id: "trigger", onClick: () => setOpen(true) }, "Open"),
        createElement(
          Dialog,
          {
            open,
            onOpenChange: (value: boolean) => {
              onChange(value);
              setOpen(value);
            },
            title: "Install",
            closeLabel: "关闭对话框",
          },
          createElement("input", { id: "instance-name", "aria-label": "Instance name" }),
        ),
      );
    }
    render(createElement(Example));
    const trigger = container.querySelector<HTMLButtonElement>("#trigger")!;
    trigger.focus();
    act(() => trigger.click());
    const dialog = container.querySelector("dialog")!;
    expect(dialog.open).toBe(true);
    expect(document.activeElement?.id).toBe("instance-name");
    const close = dialog.querySelector<HTMLButtonElement>("[data-dialog-close]")!;
    close.focus();
    act(() => {
      close.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    });
    expect(document.activeElement?.id).toBe("instance-name");
    act(() => {
      dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onChange).toHaveBeenCalledWith(false);
    expect(dialog.open).toBe(false);
    expect(document.activeElement?.id).toBe("trigger");
  });

  it("uses an alert for an error toast and renders semantic icons for all four kinds", () => {
    for (const kind of ["info", "success", "warning", "error"] as const) {
      render(createElement(ToastRegion, { message: `Toast ${kind}`, kind, onDismiss: vi.fn(), closeLabel: "关闭" }));
      const toast = container.querySelector<HTMLElement>(".vx-toast")!;
      expect(toast.dataset.kind).toBe(kind);
      expect(toast.classList.contains(`vx-toast--${kind}`)).toBe(true);
      expect(toast.getAttribute("role")).toBe(kind === "error" ? "alert" : "status");
      const icon = toast.querySelector(".vx-toast__icon");
      expect(icon).not.toBeNull();
      expect(icon?.getAttribute("width")).toBe("16");
      expect(icon?.getAttribute("height")).toBe("16");
    }
  });

  it("gates the dev-only primitive gallery behind import.meta.env.DEV and keeps it out of production navigation", () => {
    const mainSource = readFileSync("src/main.tsx", "utf8");
    const registrySource = readFileSync("src/app/registry.ts", "utf8");
    expect(mainSource).toContain("import.meta.env.DEV");
    expect(mainSource).toContain("/__dev/primitives");
    expect(registrySource).not.toContain("PrimitiveGallery");
    expect(registrySource).not.toContain("__dev/primitives");
  });

  it("maintains structural accessibility invariants across all DL-05 primitives", () => {
    render(
      <Workspace>
        <Rail label="Sections">
          <RailList label="Items">
            <RailListItem
              title="Item A"
              meta="10.0.0.1:25565"
              selected
              onSelect={() => {}}
              actions={<IconButton size="sm" label="More" icon={<span>...</span>} />}
            />
          </RailList>
        </Rail>
        <div>
          <PageToolbar
            label="Actions"
            search={<SearchField label="Search" value="test" onChange={() => {}} clearLabel="Clear" />}
            primary={<Button variant="primary">Add</Button>}
          />
          <SectionHeading title="Section" count={1} rule="below" />
          <ListRow
            title="Row 1"
            onClick={() => {}}
            actions={<IconButton size="sm" label="Row action" icon={<span>!</span>} />}
          />
          <ChoiceGroup label="Choices" value="a" onChange={() => {}}>
            <ChoiceCard value="a" title="Choice A" />
            <ChoiceCard value="b" title="Choice B" />
          </ChoiceGroup>
          <StatusMark state="ok" label="Healthy" />
          <Badge tone="success">Ready</Badge>
          <Chip label="Tag" onRemove={() => {}} removeLabel="Remove tag" />
          <Kbd>Ctrl</Kbd>
          <Notice tone="info" title="Info">Message</Notice>
          <ErrorBanner message="Failed" />
          <ErrorPanel title="Error" retryLabel="Retry" onRetry={() => {}} />
        </div>
      </Workspace>,
    );

    // No nested interactive buttons/controls inside buttons.
    for (const button of container.querySelectorAll("button")) {
      expect(button.querySelector("button, a, input, select, textarea")).toBeNull();
      const hasName = Boolean(
        button.getAttribute("aria-label")
        || button.getAttribute("aria-labelledby")
        || button.textContent?.trim(),
      );
      expect(hasName).toBe(true);
    }

    // Named landmarks / radiogroups / toolbars.
    const radiogroup = container.querySelector('[role="radiogroup"]');
    expect(radiogroup?.getAttribute("aria-label")).toBe("Choices");
    expect(container.querySelector('[role="toolbar"]')?.getAttribute("aria-label")).toBe("Actions");
    expect(container.querySelector('[role="listbox"]')?.getAttribute("aria-label")).toBe("Items");
  });
});
