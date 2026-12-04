// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChoiceCard, ChoiceGroup } from "./ChoiceCard";

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

function render(node: React.ReactNode) {
  return act(async () => {
    root.render(node);
  });
}

describe("ChoiceGroup and ChoiceCard", () => {
  it("exposes an accessible radiogroup name and roving tabIndex", async () => {
    await render(
      <>
        <h2 id="group-heading">Memory mode</h2>
        <ChoiceGroup labelledBy="group-heading" value="auto" onChange={() => {}} orientation="grid">
          <ChoiceCard value="auto" title="Automatic" description="Managed per instance" />
          <ChoiceCard value="fixed" title="Fixed" disabled />
          <ChoiceCard value="custom" title="Custom" badge={<span>Advanced</span>} />
        </ChoiceGroup>
      </>,
    );

    const group = container.querySelector<HTMLElement>('[role="radiogroup"]')!;
    expect(group.getAttribute("aria-labelledby")).toBe("group-heading");
    expect(group.dataset.orientation).toBe("grid");

    const radios = [...container.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
    expect(radios).toHaveLength(3);
    expect(radios.map((el) => el.tabIndex)).toEqual([0, -1, -1]);
    expect(radios.map((el) => el.getAttribute("aria-checked"))).toEqual(["true", "false", "false"]);
  });

  it("falls back roving tabIndex to the first enabled card when selected card is disabled", async () => {
    await render(
      <ChoiceGroup label="Launch mode" value="locked" onChange={() => {}}>
        <ChoiceCard value="locked" title="Locked" disabled />
        <ChoiceCard value="standard" title="Standard" />
        <ChoiceCard value="safe" title="Safe" />
      </ChoiceGroup>,
    );

    const radios = [...container.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
    expect(radios.map((el) => el.tabIndex)).toEqual([-1, 0, -1]);
  });

  it("navigates with Arrow keys, Home, and End while skipping disabled options and wrapping", async () => {
    const onChange = vi.fn();
    function Harness() {
      const [value, setValue] = useState("a");
      return (
        <ChoiceGroup
          label="Loader"
          value={value}
          onChange={(next) => {
            onChange(next);
            setValue(next);
          }}
        >
          <ChoiceCard value="a" title="Vanilla" />
          <ChoiceCard value="b" title="Disabled loader" disabled />
          <ChoiceCard value="c" title="Fabric" />
          <ChoiceCard value="d" title="NeoForge" />
        </ChoiceGroup>
      );
    }

    await render(<Harness />);
    const radios = [...container.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
    radios[0].focus();

    await act(async () => {
      radios[0].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(radios[2]);
    expect(onChange).toHaveBeenLastCalledWith("c");

    await act(async () => {
      radios[2].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(radios[3]);
    expect(onChange).toHaveBeenLastCalledWith("d");

    await act(async () => {
      radios[3].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(radios[0]);
    expect(onChange).toHaveBeenLastCalledWith("a");

    await act(async () => {
      radios[0].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(radios[3]);
    expect(onChange).toHaveBeenLastCalledWith("d");

    await act(async () => {
      radios[3].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(radios[2]);
    expect(onChange).toHaveBeenLastCalledWith("c");

    await act(async () => {
      radios[2].dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(radios[0]);
    expect(onChange).toHaveBeenLastCalledWith("a");

    await act(async () => {
      radios[0].dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(radios[3]);
    expect(onChange).toHaveBeenLastCalledWith("d");
  });

  it("selects on Space and Enter without submitting an enclosing form", async () => {
    const onSubmit = vi.fn((event: React.FormEvent) => event.preventDefault());
    const onChange = vi.fn();

    function Harness() {
      const [value, setValue] = useState("one");
      return (
        <form onSubmit={onSubmit}>
          <ChoiceGroup
            label="Profile"
            value={value}
            onChange={(next) => {
              onChange(next);
              setValue(next);
            }}
          >
            <ChoiceCard value="one" title="One" />
            <ChoiceCard value="two" title="Two" />
            <ChoiceCard value="three" title="Three" />
          </ChoiceGroup>
        </form>
      );
    }

    await render(<Harness />);
    const radios = [...container.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
    expect(radios.every((el) => el.type === "button")).toBe(true);

    await act(async () => {
      radios[1].dispatchEvent(new KeyboardEvent("keydown", { key: " ", bubbles: true, cancelable: true }));
    });
    expect(onChange).toHaveBeenLastCalledWith("two");
    expect(onSubmit).not.toHaveBeenCalled();

    await act(async () => {
      radios[2].dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(onChange).toHaveBeenLastCalledWith("three");
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("renders a Check icon and selected LatticeFrame on the chosen card only", async () => {
    await render(
      <ChoiceGroup label="Theme" value="dark" onChange={() => {}}>
        <ChoiceCard value="dark" title="Dark" />
        <ChoiceCard value="light" title="Light" />
      </ChoiceGroup>,
    );

    const radios = [...container.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
    expect(radios[0].querySelector(".vx-lattice-frame")?.getAttribute("data-selected")).toBe("true");
    expect(radios[0].querySelector(".vx-choice-card__check svg")).not.toBeNull();
    expect(radios[1].querySelector(".vx-lattice-frame")?.getAttribute("data-selected")).toBe("false");
    expect(radios[1].querySelector(".vx-choice-card__check")).toBeNull();
  });
});
