// SPDX-License-Identifier: GPL-3.0-only
import { readFileSync } from "node:fs";
import { parse } from "postcss";
import { expect, it } from "vitest";

// These scopes correspond to the compact window and translated labels measured at 1024 x 700.
function value(file: string, selector: string, property: string, condition?: string) {
  const sheet = parse(readFileSync(`src/${file}.css`, "utf8"));
  let result: string | undefined;
  sheet.walkRules(rule => {
    if (!rule.selectors.includes(selector)) return;
    if (condition && (rule.parent?.type !== "atrule" || rule.parent.params !== condition)) return;
    rule.walkDecls(property, declaration => { result = declaration.value; });
  });
  return result;
}

it("preserves Aurora's Russian Settings hit area beside the instance selector", () => {
  expect(value("app/shell", ".vx-floating-nav__item:lang(ru)", "padding-inline", "vx-chrome (width < 1000px)")).toBe("var(--space-1)");
});

it("gives Aurora Content search room before collapsing the file columns", () => {
  const file = "features/library/instance-detail";
  expect(value(file, ".vx-content-kinds", "display", "(max-width: 1199px)")).toBe("none");
  expect(value(file, ".vx-content-kinds-select", "display", "(max-width: 1199px)")).toBe("block");
  expect(value(file, ".vx-content-source", "display", "(max-width: 899px)")).toBe("none");
});

it("keeps Quick Play on one line beside a long Aurora name", () => {
  const file = "features/home/quick-play";
  expect(value(file, ".vx-quick-play header strong", "flex")).toBe("none");
  expect(value(file, ".vx-quick-play header strong", "white-space")).toBe("nowrap");
});

it("leaves room for the Aurora Filters heading in short English windows", () => {
  expect(value("features/discover/discover", ".vx-discover-types:lang(en) > button", "min-height", "(height < 720px)")).toBe("var(--control-sm)");
});

it("fits the Spanish Aurora version sort label in its grid track", () => {
  const file = "features/library/create-instance";
  expect(value(file, ".vx-create-version-tools:lang(es)", "--create-sort-width")).toBe("var(--field-width-md)");
  expect(value(file, ".vx-create-version-tools", "grid-template-columns")).toContain("var(--create-sort-width)");
  expect(value(file, ".vx-create-sort", "inline-size")).toBe("var(--create-sort-width)");
});

it("fits the Japanese Aurora sort label in the compact Library", () => {
  expect(value("features/library/library-grid", ".vx-library-page:lang(ja)", "--vx-library-select-w", "(max-width: 1179px)")).toBe("148px");
});

it("reserves space for Spanish Aurora task types in both history layouts", () => {
  expect(value("features/downloads/downloads", ".vx-downloads-page:lang(es)", "--downloads-kind-column")).toBe("136px");
});

it.each([
  ["features/assistant/assistant", '.vx-threads__tab[aria-selected="true"]', "var(--text-primary)"],
  ["features/accounts/accounts", '.vx-account-login-step[data-state="current"] .vx-account-login-step__index', "var(--text-primary)"],
  ["app/tour", ".vx-tour__card a", "var(--accent-ink-on-glass)"],
  ["app/tour", ':root[data-theme="dark"] .vx-tour__card a', "var(--text-secondary)"],
  ["features/discover/discover", ':root[data-theme="light"] .vx-project-card__downloads', "var(--text-secondary)"],
  ["design/controls", ".vx-settings-page .vx-learn-more", "var(--accent-ink-on-glass)"],
  ["features/home/quick-play", ':root[data-theme="light"] .vx-quick-play__trigger[aria-expanded="true"]', "var(--text-primary)"],
  ["features/discover/discover", ':root[data-theme="light"] .vx-project-card__identity > span', "var(--text-secondary)"],
])("uses higher contrast text on Aurora's %s surface", (file, selector, ink) => {
  expect(value(file, selector, "color")).toBe(ink);
});
