import { readFileSync } from "node:fs";
import { parse, type Rule } from "postcss";
import { describe, expect, it } from "vitest";

const css = readFileSync("src/features/multiplayer/multiplayer.css", "utf8");
const sheet = parse(css);
const workspaceCss = readFileSync("src/components/ui/workspace.css", "utf8");
const listboxCss = readFileSync("src/components/ui/AnchoredListbox.css", "utf8");
const serverListSource = readFileSync("src/features/multiplayer/ServerList.tsx", "utf8");

/** The unconditional declarations for `selector` in one of its rule's selector lists. */
function declarations(selector: string): Map<string, string> {
  const found = new Map<string, string>();
  sheet.walkRules((rule: Rule) => {
    const parent = rule.parent?.type === "atrule" ? (rule.parent as { name?: string }).name : undefined;
    if (parent === "media" || parent === "container") return;
    if (!rule.selectors.map(item => item.replace(/\s+/g, " ").trim()).includes(selector)) return;
    rule.walkDecls(declaration => { found.set(declaration.prop, declaration.value); });
  });
  return found;
}

/** Declarations for a selector under a matching @container or @media block. */
function conditionalDeclarations(selector: string, name: "container" | "media", fragment: RegExp): Map<string, string> {
  const found = new Map<string, string>();
  sheet.walkAtRules(name, atRule => {
    if (!fragment.test(atRule.params)) return;
    atRule.walkRules(rule => {
      if (!rule.selectors.map(item => item.replace(/\s+/g, " ").trim()).includes(selector)) return;
      rule.walkDecls(declaration => { found.set(declaration.prop, declaration.value); });
    });
  });
  return found;
}

describe("multiplayer stylesheet", () => {
  it("gives the page the radar, unchecked block, console and players geometry the layout specifies", () => {
    const page = declarations(".vx-multiplayer-page");
    // 64 + 32 = 96; 64 * 3 + 48 = 240; 64 + 32 = 96; 32 + 12 = 44; 48 + 32 = 80.
    expect(page.get("--mp-unchecked")).toBe("calc(var(--space-8) + var(--space-6))");
    expect(page.get("--mp-console")).toBe("calc(var(--space-8) * 3 + var(--space-7))");
    expect(page.get("--mp-console-empty")).toBe("calc(var(--space-8) + var(--space-6))");
    expect(page.get("--mp-path")).toBe("calc(var(--space-6) + var(--space-3))");
    expect(page.get("--mp-managed-head")).toBe("calc(var(--space-7) + var(--space-6))");
    expect(page.get("--mp-detail-head")).toBe("calc(var(--space-7) + var(--space-5))");
    expect(page.get("--mp-player-cell")).toBe("10px");
    expect(page.get("--mp-radar-idle")).toBe("calc(var(--space-6) + var(--space-3))");
    expect(page.get("--mp-radar-active")).toBe("calc(var(--space-8) + var(--space-6) + var(--space-2))");
    expect(page.get("--mp-form-max")).toBe("480px");
    expect(declarations('.vx-latency-radar[data-state="active"]').get("block-size")).toBe("var(--mp-radar-active)");
    expect(declarations('.vx-latency-radar[data-state="active"] .vx-latency-radar__header').get("display")).toBe("none");
    expect(declarations('.vx-latency-radar[data-state="active"] .vx-latency-radar__stage').get("block-size")).toBe("100%");
    expect(declarations(".vx-server-radar").get("margin-bottom")).toBe("var(--space-5)");
  });

  it("puts the radar above a 248 rail and never lets the rail or LAN rows grow past it", () => {
    expect(workspaceCss).toContain("grid-template-columns: var(--rail-w) minmax(0, 1fr)");
    const rail = declarations(".vx-server-inventory");
    expect(rail.get("display")).toBe("grid");
    expect(rail.get("gap")).toBe("var(--space-3)");
    expect(rail.get("min-width")).toBe("0");
    expect(rail.get("border")).toBe("1px solid var(--border-subtle)");
    expect(rail.get("border-radius")).toBe("var(--radius-lg)");
    expect(rail.get("background")).toBe("var(--surface-panel)");

    const lan = declarations(".vx-lan-row");
    expect(lan.get("display")).toBe("grid");
    // The LAN row now has the same leading icon slot as a rail row, so its
    // title starts on the same inset as the saved and managed rows.
    expect(lan.get("grid-template-columns")).toBe("var(--icon-md) minmax(0, 1fr)");
    expect(lan.get("column-gap")).toBe("var(--space-2)");
    expect(lan.get("min-height")).toBe("var(--row-lg)");
    // A LAN row is a list row like a saved row: same 12px curve and no resting
    // fill that would read as selected next to it.
    expect(lan.get("border-radius")).toBe("var(--radius-md)");
    expect(lan.get("background")).toBe("transparent");
    expect(declarations(".vx-lan-row:hover").get("background")).toBe("var(--fill-hover)");
    expect(declarations(".vx-lan-row:focus-within").get("background")).toBe("var(--fill-hover)");
    expect(declarations(".vx-lan-row__icon").get("display")).toBe("grid");
    expect(declarations(".vx-lan-row__icon").get("color")).toBe("var(--text-tertiary)");
    expect(declarations(".vx-lan-row__copy").get("min-width")).toBe("0");
    expect(declarations(".vx-lan-row__copy strong").get("text-overflow")).toBe("ellipsis");
    const lanTitle = declarations(".vx-lan-row__title");
    expect(lanTitle.get("display")).toBe("flex");
    expect(lanTitle.get("gap")).toBe("var(--space-2)");
    expect(declarations(".vx-lan-row__title .vx-button").get("flex")).toBe("none");
  });

  it("uses one section level for the sibling LAN and saved headings", () => {
    expect(declarations(".vx-lan-heading .vx-section-heading__title").has("font")).toBe(false);
    expect(declarations(".vx-saved-heading .vx-section-heading__title").has("font")).toBe(false);
    expect(declarations(".vx-lan-heading").get("margin-bottom")).toBe("0");
    expect(declarations(".vx-saved-heading").get("margin-bottom")).toBe("0");
    // A long localized title wraps in its own track and never pushes the scan
    // button onto a second band.
    const lanRow = declarations(".vx-lan-heading .vx-section-heading__row");
    expect(lanRow.get("display")).toBe("grid");
    expect(lanRow.get("grid-template-columns")).toBe("minmax(0, 1fr) auto");
    expect(lanRow.get("align-items")).toBe("start");
    expect(lanRow.get("column-gap")).toBe("var(--space-2)");
    expect(declarations(".vx-lan-heading .vx-section-heading__actions").get("margin-inline-start")).toBe("0");
    // (32 - 24) / 2 = 4: the first title line centres on the 32px scan button.
    expect(declarations(".vx-lan-heading .vx-section-heading__title-group").get("padding-block-start")).toBe("var(--space-1)");
  });

  it("puts saved latency at the end of the title line and gives the address its own line", () => {
    const title = declarations(".vx-server-rail .vx-rail-list__title");
    expect(title.get("display")).toBe("flex");
    expect(declarations(".vx-server-rail__latency").get("margin-inline-start")).toBe("auto");
    expect(declarations(".vx-server-rail__latency").get("font")).toBe("var(--type-meta)");
    expect(declarations(".vx-server-rail__address").get("display")).toBe("block");
    expect(declarations(".vx-server-rail .vx-rail-list__meta").has("display")).toBe(false);
    // 248 rail - 2 border - 16 rail inset - 16 row inset - 16 icon - 8 gap = 190,
    // enough for a 26-character host:port at the 12px mono step.
    expect(declarations(".vx-server-rail .vx-rail-list__button").get("padding-inline")).toBe("var(--space-2)");
    expect(declarations(".vx-server-rail .vx-rail-list__button").get("gap")).toBe("var(--space-2)");
    expect(declarations(".vx-server-rail .vx-rail-list__icon").get("inline-size")).toBe("var(--icon-md)");
    // The managed rail uses the same compact inset and icon box, so switching
    // tabs never shifts the row titles by 12px.
    expect(declarations(".vx-managed-rail .vx-rail-list__button").get("padding-inline")).toBe("var(--space-2)");
    expect(declarations(".vx-managed-rail .vx-rail-list__button").get("gap")).toBe("var(--space-2)");
    expect(declarations(".vx-managed-rail .vx-rail-list__icon").get("inline-size")).toBe("var(--icon-md)");
    expect(declarations(".vx-managed-rail .vx-rail-list__icon").get("block-size")).toBe("var(--icon-md)");
  });

  it("keeps the environment select compact and 260 wide without changing other selects", () => {
    const environment = declarations(".vx-multiplayer-environment .vx-select");
    expect(environment.get("flex")).toBe("none");
    expect(environment.get("inline-size")).toBe("calc(var(--rail-w) + var(--space-3))");
    expect(listboxCss).toContain(".vx-select[data-compact] { block-size: var(--control-md); }");
    expect(listboxCss).toContain(".vx-select[data-compact] .vx-select__text { display: flex;");
    expect(serverListSource).toContain("compact");
  });

  it("builds the detail head at 72, the unchecked block at 96 and a 20-cell 10x10 player grid", () => {
    expect(declarations(".vx-server-row__header").get("min-height")).toBe("var(--mp-detail-head)");
    expect(declarations(".vx-server-row__header").get("grid-template-columns")).toBe("var(--glyph-lg) minmax(0, 1fr) auto");
    expect(declarations(".vx-server-row__state").get("margin-top")).toBe("var(--space-1)");
    // The detail header keeps one visible status line, so the shape is never
    // the only carrier of state and the 18px line keeps the header at 72.
    expect(serverListSource).toContain('label={bandLabel(band)} hideLabel={false}');
    expect(declarations(".vx-server-unchecked").get("min-height")).toBe("var(--mp-unchecked)");
    expect(declarations(".vx-server-unchecked p").get("flex")).toBe("1 1 16em");
    expect(declarations(".vx-server-row__motd").get("-webkit-line-clamp")).toBe("2");
    expect(declarations(".vx-server-row__version").get("min-height")).toBe("var(--lh-body)");
    const grid = declarations(".vx-server-players__grid");
    expect(grid.get("grid-template-columns")).toBe("repeat(10, var(--mp-player-cell))");
    expect(grid.get("gap")).toBe("var(--space-half)");
    expect(declarations(".vx-server-players__grid > span").get("inline-size")).toBe("var(--mp-player-cell)");
    expect(declarations(".vx-server-players__body").get("display")).toBe("flex");
    expect(declarations(".vx-server-players__body").get("gap")).toBe("var(--space-2)");
    expect(declarations(".vx-server-players__head").has("justify-content")).toBe(false);
  });

  it("shares one latency classifier and one StatusMark mapping between the radar, the rail and the detail", () => {
    expect(serverListSource).toContain("classifyLatency(currentStatus?.online, currentStatus?.latencyMs)");
    expect(serverListSource).toContain("classifyLatency(ping?.online, ping?.latencyMs)");
    expect(serverListSource).toContain("latencyBandToStatus(band)");
    expect(serverListSource).toContain("latencyBandToStatus(itemBand)");
    expect(serverListSource).toContain("status.offline");
    expect(serverListSource).toContain("status.online");
    expect(serverListSource).toContain("status.unknown");
  });

  it("sizes the managed workbench head, path well and console wells", () => {
    const head = declarations(".vx-managed-workbench__head");
    expect(head.get("min-height")).toBe("var(--mp-managed-head)");
    expect(head.get("display")).toBe("grid");
    expect(head.get("grid-template-columns")).toBe("minmax(0, 1fr) auto auto");
    expect(declarations(".vx-managed-workbench__identity").get("grid-row")).toBe("1 / span 2");
    const eulaBlock = declarations(".vx-managed-eula-block");
    expect(eulaBlock.get("grid-column")).toBe("2 / span 2");
    expect(eulaBlock.get("grid-row")).toBe("1");
    // One left edge per column: the reason, the consent row and the Start
    // button all start where the actions row starts, not right-aligned.
    expect(eulaBlock.get("justify-self")).toBe("start");
    expect(eulaBlock.get("display")).toBe("grid");
    expect(eulaBlock.get("gap")).toBe("var(--space-1)");
    expect(declarations(".vx-managed-eula-block .vx-managed-start-reason").get("margin")).toBe("0");
    expect(declarations(".vx-managed-workbench__head .vx-managed-workbench__actions").get("grid-row")).toBe("2");
    expect(declarations(".vx-managed-workbench__actions").get("justify-self")).toBe("end");
    expect(declarations(".vx-managed-start-reason").get("font")).toBe("var(--type-meta)");
    expect(declarations(".vx-managed-start-reason").get("color")).toBe("var(--text-secondary)");
    // The compact header row (<=1179) keeps EULA leading and actions trailing
    // in row 2 instead of stacking them into three rows.
    expect(conditionalDeclarations(".vx-managed-workbench__head", "media", /max-width:\s*1179px/).get("grid-template-columns")).toBe("minmax(0, 1fr) auto");
    expect(conditionalDeclarations(".vx-managed-eula-block", "media", /max-width:\s*1179px/).get("grid-column")).toBe("1");
    expect(conditionalDeclarations(".vx-managed-eula-block", "media", /max-width:\s*1179px/).get("grid-row")).toBe("2");
    // An accepted-only block is one quiet line: centre it on the action row.
    expect(conditionalDeclarations(".vx-managed-eula-block:has(> .vx-managed-eula-accepted)", "media", /max-width:\s*1179px/).get("align-self")).toBe("center");
    expect(conditionalDeclarations(".vx-managed-workbench__head .vx-managed-workbench__actions", "media", /max-width:\s*1179px/).get("grid-column")).toBe("2");
    expect(conditionalDeclarations(".vx-managed-workbench__head .vx-managed-workbench__actions", "media", /max-width:\s*1179px/).get("grid-row")).toBe("2");
    const railHeading = declarations(".vx-managed-rail__heading .vx-section-heading__row");
    expect(railHeading.get("display")).toBe("grid");
    expect(railHeading.get("grid-template-columns")).toBe("minmax(0, 1fr) auto");
    const titleGroup = declarations(".vx-managed-rail__heading .vx-section-heading__title-group");
    expect(titleGroup.get("display")).toBe("block");
    // (32 - 24) / 2 = 4: the first title line centres on the 32px Add button.
    expect(titleGroup.get("padding-block-start")).toBe("var(--space-1)");
    expect(declarations(".vx-managed-rail__heading .vx-section-heading__title").get("display")).toBe("inline");
    expect(declarations(".vx-managed-rail__heading .vx-section-heading__count").get("display")).toBe("inline");
    expect(declarations(".vx-managed-rail__heading .vx-section-heading__count").get("margin-inline-start")).toBe("var(--space-2)");
    expect(declarations(".vx-managed-rail__heading .vx-section-heading__actions").get("flex")).toBe("none");
    expect(declarations(".vx-managed-rail__heading .vx-section-heading__actions").get("margin-inline-start")).toBe("0");
    expect(declarations(".vx-managed-path").get("block-size")).toBe("var(--mp-path)");
    const log = declarations(".vx-managed-log");
    expect(log.get("block-size")).toBe("var(--mp-console)");
    expect(log.get("font")).toBe("var(--type-code)");
    expect(declarations(".vx-managed-console__empty").get("block-size")).toBe("var(--mp-console-empty)");
    expect(declarations(".vx-managed-console__empty").get("display")).toBe("grid");
  });

  it("makes the EULA the current step and quiets it once accepted", () => {
    const eula = declarations(".vx-managed-eula");
    expect(eula.get("display")).toBe("flex");
    expect(eula.get("flex-wrap")).toBe("wrap");
    expect(eula.get("gap")).toBe("var(--space-2) var(--space-4)");
    expect(declarations(".vx-managed-overview").get("gap")).toBe("var(--space-3)");
    expect(eula.get("font")).toBe("var(--type-meta)");
    // The consent label is a control, not a caption, so it outranks ghost
    // actions in the stopped header's greyscale hierarchy.
    expect(declarations(".vx-managed-checkbox").get("font")).toBe("var(--type-control)");
    expect(declarations(".vx-managed-checkbox").get("color")).toBe("var(--text-primary)");
    const accepted = declarations(".vx-managed-eula-accepted");
    expect(accepted.get("font")).toBe("var(--type-meta)");
    expect(accepted.get("color")).toBe("var(--text-tertiary)");
    expect(declarations(".vx-managed-eula-accepted a").get("color")).toBe("var(--text-tertiary)");
    expect(declarations(".vx-managed-runtime__field input").get("inline-size")).toBe("var(--field-width-number)");
  });

  it("keeps both forms on one feature-local measure and puts the managed create form in the workbench column", () => {
    expect(declarations(".vx-server-form__fields").get("max-inline-size")).toBe("var(--mp-form-max)");
    expect(declarations(".vx-managed-create__fields").get("max-inline-size")).toBe("var(--mp-form-max)");
    expect(declarations(".vx-managed-create").has("margin-bottom")).toBe(false);
  });

  it("lays the network report out as three balanced wells above 980 and one column below it", () => {
    expect(declarations(".vx-network-grid").get("grid-template-columns"))
      .toBe("minmax(0, 1.1fr) minmax(0, 0.9fr) minmax(0, 1.1fr)");
    expect(conditionalDeclarations(".vx-network-grid", "container", /max-width:\s*980px/).get("grid-template-columns")).toBe("minmax(0, 1fr)");
    expect(conditionalDeclarations(".vx-network-grid", "media", /max-width:\s*980px/).get("grid-template-columns")).toBe("minmax(0, 1fr)");
    expect(declarations(".vx-network-well").get("display")).toBe("grid");
    expect(declarations(".vx-network-empty .vx-empty--panel").get("padding")).toBe("0");
    expect(declarations(".vx-network-privacy").get("font")).toBe("var(--type-meta)");
    expect(declarations(".vx-network-panel__titles h2").get("font")).toBe("var(--type-title)");
  });

  it("shows the NAT verdict once, centers its mark, and gives address values one body line", () => {
    expect(declarations(".vx-network-verdict").get("grid-template-columns")).toBe("minmax(0, 1fr)");
    expect(declarations(".vx-network-verdict .vx-notice__icon").get("display")).toBe("none");
    const row = declarations(".vx-network-verdict__row");
    expect(row.get("display")).toBe("flex");
    expect(row.get("align-items")).toBe("center");
    expect(declarations(".vx-network-kv dd.vx-mono").get("font")).toBe("var(--type-body)");
    expect(declarations(".vx-network-kv dd.vx-mono").get("font-family")).toBe("var(--font-mono)");
    expect(declarations(".vx-network-address-row strong").get("font")).toBe("var(--type-meta)");
    expect(declarations(".vx-network-address-row code").get("font")).toBe("var(--type-body)");
    expect(declarations(".vx-network-address-row code").get("font-family")).toBe("var(--font-mono)");
    expect(declarations(".vx-network-address-row__value").get("display")).toBe("flex");
    expect(declarations(".vx-network-address-row .vx-button").get("flex")).toBe("none");
    // One surface per container: the direct-address and advice rows are
    // hairlines, not filled rounded cards inside the well.
    expect(declarations(".vx-network-address-row").has("background")).toBe(false);
    expect(declarations(".vx-network-address-row").get("border-block-start")).toBe("var(--rule-dotted)");
    expect(declarations(".vx-network-advice li").has("background")).toBe(false);
    expect(declarations(".vx-network-advice li").get("border-block-start")).toBe("var(--rule-dotted)");
  });

  it("uses only current tokens: no ad-hoc mixes, raw type sizes or retired aliases", () => {
    expect(css).not.toMatch(/color-mix\(/);
    expect(css).not.toMatch(/(?:^|[;{\s])(?:font-size|line-height):/m);
    expect(css).not.toMatch(/var\(--(?:hairline|surface-hover|selection-fill|surface-solid|bg-base|bg-raised|text-(?:xs|sm|md|lg|xl))\)/);
    expect(css).not.toMatch(/@layer\s+(?!tokens|base|primitives|features|overrides)/);
    expect(css).not.toContain('data-motion="static"');
    // Spacing stays on the shared 2–4–8–12–16–24–32–48–64 scale.
    expect(css).not.toMatch(/(?:padding|margin)(?:-[\w-]+)?\s*:\s*[^;{}]*\d+px/);
    expect(css).not.toMatch(/(?:row-|column-)?gap\s*:\s*[^;{}]*\d+px/);
  });
});
