// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { Button } from "../components/ui/Button";

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => { await act(async () => root.unmount()); container.remove(); });

const show = (loading: boolean) => act(async () => root.render(<><Button loading={loading}>Save</Button><input /></>));
const button = () => container.querySelector("button")!;
/** jsdom keeps a disabled control focused and will not blur it; the browser drops it to the page. */
const dropFocus = () => {
  button().disabled = false;
  button().blur();
  button().disabled = true;
};

describe("useHeldFocus", () => {
  it("gives the focus back when the action has run", async () => {
    await show(false);
    button().focus();
    await show(true);
    dropFocus();
    expect(document.activeElement).toBe(document.body);
    await show(false);
    expect(document.activeElement).toBe(button());
  });

  it("leaves the focus where the user took it", async () => {
    await show(false);
    button().focus();
    await show(true);
    dropFocus();
    container.querySelector("input")!.focus();
    await show(false);
    expect(document.activeElement).toBe(container.querySelector("input"));

    button().focus();
    await show(true);
    dropFocus();
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    await show(false);
    expect(document.activeElement).toBe(document.body);
  });

  it("does not take the focus for a control that never had it, or one that left", async () => {
    await show(true);
    await show(false);
    expect(document.activeElement).toBe(document.body);
    button().focus();
    await show(true);
    await act(async () => root.render(<p>Saved</p>));
    expect(document.activeElement).toBe(document.body);
  });
});
