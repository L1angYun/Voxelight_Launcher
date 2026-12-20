import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { contrast, DEFAULT_ACCENT } from "./accent";

const root = "src-tauri/installer/windows";
const palette = readFileSync(`${root}/VoxelightPalette.nsh`, "utf8");
const pages = readFileSync(`${root}/VoxelightPages.nsh`, "utf8");
const installer = readFileSync(`${root}/installer.nsi`, "utf8");
const tokens = readFileSync("src/design/tokens.css", "utf8");

function define(name: string) {
  const match = new RegExp(`^!define\\s+${name}\\s+(?:"([^"]+)"|(0x[0-9A-Fa-f]+))\\s*$`, "m").exec(palette);
  if (!match) throw new Error(`Missing installer palette define: ${name}`);
  return (match[1] ?? match[2]).toUpperCase();
}

function token(scope: string, name: string) {
  const start = tokens.indexOf(scope);
  if (start < 0) throw new Error(`Missing token scope: ${scope}`);
  const end = tokens.indexOf("\n}", start);
  if (end < 0) throw new Error(`Unterminated token scope: ${scope}`);
  const match = new RegExp(`--${name}:\\s*(#[0-9a-fA-F]{6})`).exec(tokens.slice(start, end));
  if (!match) throw new Error(`Missing token: ${name}`);
  return match[1].toUpperCase();
}

const light = (name: string) => token('[data-theme="light"] {', name);
const dark = (name: string) => token(":root {", name);

function macroBody(source: string, name: string) {
  const marker = `!macro ${name}`;
  const start = source.indexOf(marker);
  if (start < 0) throw new Error(`Missing installer macro: ${name}`);
  const bodyStart = start + marker.length;
  const end = source.indexOf("!macroend", bodyStart);
  if (end < 0) throw new Error(`Unterminated installer macro: ${name}`);
  return source.slice(bodyStart, end);
}

function functionBody(source: string, name: string) {
  const marker = `Function ${name}`;
  const start = source.indexOf(marker);
  if (start < 0) throw new Error(`Missing installer function: ${name}`);
  const end = source.indexOf("FunctionEnd", start + marker.length);
  if (end < 0) throw new Error(`Unterminated installer function: ${name}`);
  return source.slice(start, end);
}

type ThemeBlock = "light" | "dark" | "system" | "non-system" | "unsafe" | "other";

function themeFrameKind(line: string): ThemeBlock | null {
  const match = /^\$\{If\}\s+\$VoxelightTheme\s+(=|<>)\s+\$\{(VX_THEME_(?:LIGHT|DARK|SYSTEM))\}$/.exec(line.trim());
  if (!match) return null;
  const [, operator, theme] = match;
  if (theme === "VX_THEME_LIGHT" && operator === "=") return "light";
  if (theme === "VX_THEME_DARK" && operator === "=") return "dark";
  if (theme === "VX_THEME_SYSTEM" && operator === "=") return "system";
  if (theme === "VX_THEME_SYSTEM" && operator === "<>") return "non-system";
  return "unsafe";
}

// Mirrors scripts/check-installer.mjs: the nearest enclosing $VoxelightTheme
// block for every line, so a palette SetCtlColors inside high contrast fails.
function themeContexts(source: string) {
  const lines = source.replace(/\r\n/g, "\n").split("\n");
  const stack: ThemeBlock[] = [];
  const contexts: ThemeBlock[] = [];
  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed.startsWith("${EndIf}")) {
      if (stack.length === 0) throw new Error("Unbalanced installer theme conditionals");
      stack.pop();
    } else if (trimmed.startsWith("${ElseIf}")) {
      if (stack.length === 0) throw new Error("Unbalanced installer theme conditionals");
      stack[stack.length - 1] = themeFrameKind(trimmed.replace(/^\$\{ElseIf\}/, "${If}")) ?? "other";
    } else if (trimmed.startsWith("${Else}")) {
      if (stack.length === 0) throw new Error("Unbalanced installer theme conditionals");
      stack[stack.length - 1] = stack[stack.length - 1] === "other" ? "other" : "unsafe";
    } else if (trimmed.startsWith("${If}") || trimmed.startsWith("${IfNot}")) {
      stack.push(themeFrameKind(trimmed) ?? "other");
    }
    const enclosing = [...stack]
      .reverse()
      .find((kind): kind is Exclude<ThemeBlock, "other"> => kind !== "other");
    contexts.push(enclosing ?? "other");
  }
  if (stack.length !== 0) throw new Error("Unbalanced installer theme conditionals");
  return { lines, contexts };
}

describe("classic installer palette", () => {
  it("matches the light design tokens the pages paint", () => {
    expect(`#${define("VX_LIGHT_BG_BG").toLowerCase()}`).toBe(light("world-ink").toLowerCase());
    expect(`#${define("VX_LIGHT_TEXT_FG").toLowerCase()}`).toBe(light("text-primary").toLowerCase());
    expect(`#${define("VX_LIGHT_TEXT2_FG").toLowerCase()}`).toBe(light("text-secondary").toLowerCase());
  });

  it("uses the Windows fallback accent instead of the retired brand green", () => {
    expect(DEFAULT_ACCENT).toBe("#0078d4");
    const platform = readFileSync("setup/src-tauri/src/platform.rs", "utf8");
    expect(platform.match(/accent_color:\s*"(#[0-9a-f]{6})"/i)?.[1].toLowerCase()).toBe(DEFAULT_ACCENT);
    expect(`#${define("VX_ACCENT").toLowerCase()}`).toBe(DEFAULT_ACCENT);
    expect(`#${define("VX_ACCENT").toLowerCase()}`).toBe(light("accent-indicator").toLowerCase());
    for (const [file, source] of Object.entries({
      "VoxelightPalette.nsh": palette,
      "VoxelightPages.nsh": pages,
      "installer.nsi": installer,
    })) {
      expect(source, `${file} still carries a retired brand green`).not.toMatch(/(?:#?b4f17a|#?538900)/i);
    }
  });

  it("keeps the dormant dark skeleton from the R9 spec", () => {
    // These values are intentionally not derived from the launcher's dark
    // tokens: the skeleton is disabled and the spec fixes its installer
    // palette until that separate change is enabled.
    expect(define("VX_DARK_BG_BG")).toBe("141516");
    expect(define("VX_DARK_TEXT_FG")).toBe("EEEDE9");
    expect(define("VX_DARK_TEXT2_FG")).toBe("B3B2AF");
    expect(define("VX_DARK_TEXT3_FG")).toBe("8F8F8B");
    expect(define("VX_DARK_FIELD_BG")).toBe("1C1D1F");
    expect(define("VX_DARK_TRACK_BG")).toBe("242527");
    expect(define("VX_DARK_HAIRLINE_BG")).toBe("2E2E2E");
  });

  it("keeps every text and accent colour readable", () => {
    for (const [foreground, background] of [
      [define("VX_LIGHT_TEXT_FG"), define("VX_LIGHT_BG_BG")],
      [define("VX_LIGHT_TEXT2_FG"), define("VX_LIGHT_BG_BG")],
      [define("VX_DARK_TEXT_FG"), define("VX_DARK_BG_BG")],
      [define("VX_DARK_TEXT2_FG"), define("VX_DARK_BG_BG")],
      [define("VX_DARK_TEXT3_FG"), define("VX_DARK_BG_BG")],
      [define("VX_DARK_TEXT_FG"), define("VX_DARK_FIELD_BG")],
    ]) {
      expect(contrast(`#${foreground.toLowerCase()}`, `#${background.toLowerCase()}`)).toBeGreaterThanOrEqual(4.5);
    }
    for (const [accent, background] of [
      [define("VX_ACCENT"), define("VX_LIGHT_BG_BG")],
      [define("VX_ACCENT"), define("VX_DARK_BG_BG")],
    ]) {
      expect(contrast(`#${accent.toLowerCase()}`, `#${background.toLowerCase()}`)).toBeGreaterThanOrEqual(3);
    }
  });

  it("mirrors every colour as a COLORREF", () => {
    for (const [colour, colorref] of [
      ["VX_LIGHT_BG_BG", "VX_LIGHT_BG_CR"],
      ["VX_LIGHT_TEXT_FG", "VX_LIGHT_TEXT_CR"],
      ["VX_LIGHT_TEXT2_FG", "VX_LIGHT_TEXT2_CR"],
      ["VX_ACCENT", "VX_ACCENT_CR"],
      ["VX_DARK_BG_BG", "VX_DARK_BG_CR"],
      ["VX_DARK_TEXT_FG", "VX_DARK_TEXT_CR"],
      ["VX_DARK_TEXT2_FG", "VX_DARK_TEXT2_CR"],
      ["VX_DARK_TEXT3_FG", "VX_DARK_TEXT3_CR"],
      ["VX_DARK_FIELD_BG", "VX_DARK_FIELD_CR"],
      ["VX_DARK_TRACK_BG", "VX_DARK_TRACK_CR"],
      ["VX_DARK_HAIRLINE_BG", "VX_DARK_HAIRLINE_CR"],
    ]) {
      const rgb = define(colour);
      const swapped = `0x00${rgb.slice(4, 6)}${rgb.slice(2, 4)}${rgb.slice(0, 2)}`;
      expect(define(colorref).toLowerCase()).toBe(swapped.toLowerCase());
    }
  });

  it("keeps installer page code free of inline colours", () => {
    expect(pages).toContain('!include "${__FILEDIR__}\\VoxelightPalette.nsh"');
    expect(pages).not.toContain("VoxelightStyleStandardPage");
    // Plain defines turn a second MUI colour definition into a compile error.
    expect(pages).toMatch(/^!define MUI_BGCOLOR\s+"\$\{VX_LIGHT_BG_BG\}"$/m);
    expect(pages).toMatch(/^!define MUI_TEXTCOLOR\s+"\$\{VX_LIGHT_TEXT_FG\}"$/m);
    expect(installer).not.toMatch(/^!define\s+(?:\/ifndef\s+)?MUI_(?:BG|TEXT)COLOR\b/m);

    const allowedSetCtlColorsArgument = /^(?:""|transparent|\/BRANDING|SYSCLR:\d+|\$\{VX_[A-Z0-9_]+\})$/;
    const colourMessages = new Set([
      "PBM_SETBARCOLOR",
      "PBM_SETBKCOLOR",
      "LVM_SETBKCOLOR",
      "LVM_SETTEXTCOLOR",
      "LVM_SETTEXTBKCOLOR",
    ]);
    for (const [file, source] of Object.entries({
      "VoxelightPages.nsh": pages,
      "installer.nsi": installer,
    })) {
      for (const [index, line] of source.replace(/\r\n/g, "\n").split("\n").entries()) {
        if (line.trimStart().startsWith(";")) continue;
        if (line.includes("SetCtlColors")) {
          const parts = line.replace(/;.*$/, "").trim().split(/\s+/);
          expect(parts[0], `${file}:${index + 1} malformed SetCtlColors`).toBe("SetCtlColors");
          for (const argument of parts.slice(2)) {
            expect(
              argument,
              `${file}:${index + 1} inlines a colour (${argument})`,
            ).toMatch(allowedSetCtlColorsArgument);
          }
        }
        if (line.includes("SendMessage")) {
          const usedMessages = [...line.matchAll(/\$\{([A-Z0-9_]+)\}/g)].map((match) => match[1]);
          if (usedMessages.some((message) => colourMessages.has(message))) {
            expect(
              line.replace(/\$\{[^}]+\}/g, ""),
              `${file}:${index + 1} inlines a COLORREF in a colour SendMessage`,
            ).not.toMatch(/(?:0x)?[0-9A-Fa-f]{6,8}/);
          }
        }
      }
    }
  });

  it("targets the real install-files controls in the dark skeleton", () => {
    const interfaceIndex = pages.indexOf("!insertmacro MUI_INSTFILESPAGE_INTERFACE");
    const macroIndex = pages.indexOf("!macro VoxelightStyleInstFilesBody");
    expect(interfaceIndex).toBeGreaterThanOrEqual(0);
    expect(interfaceIndex).toBeLessThan(macroIndex);
    const body = macroBody(pages, "VoxelightStyleInstFilesBody");
    expect(body).not.toMatch(/\bGetDlgItem\b/);
    expect(body).toContain("$mui.InstFilesPage.ProgressBar");
    expect(body).toContain("$mui.InstFilesPage.Log");
    expect(body).toMatch(
      /SetCtlColors\s+\$mui\.InstFilesPage\s+\$\{VX_DARK_TEXT_FG\}\s+\$\{VX_DARK_BG_BG\}/,
    );
    for (const [message, control] of [
      ["PBM_SETBARCOLOR", "ProgressBar"],
      ["PBM_SETBKCOLOR", "ProgressBar"],
      ["LVM_SETBKCOLOR", "Log"],
      ["LVM_SETTEXTCOLOR", "Log"],
      ["LVM_SETTEXTBKCOLOR", "Log"],
    ]) {
      expect(body).toMatch(
        new RegExp(`SendMessage\\s+\\$mui\\.InstFilesPage\\.${control}\\s+\\$\\{${message}\\}`),
      );
    }
  });

  it("treats a missing AppsUseLightTheme value as light", () => {
    const body = macroBody(pages, "VoxelightResolveThemeBody");
    expect(body).toMatch(
      /\$\{If\}\s+\$\{AtLeastBuild\}\s+17763[\s\S]*?ClearErrors\s+ReadRegDWORD\s+\$0\s+HKCU\s+"\$\{VX_PERSONALIZE_KEY\}"\s+"AppsUseLightTheme"\s+\$\{IfNot\}\s+\$\{Errors\}\s+\$\{AndIf\}\s+\$0\s+=\s+0\s+StrCpy\s+\$VoxelightTheme\s+\$\{VX_THEME_DARK\}/,
    );
  });

  it("keeps the dark custom-page checkbox workaround out of high contrast", () => {
    const body = macroBody(pages, "VoxelightPaintControl");
    expect(body).toContain('UXTHEME::SetWindowTheme(p${HANDLE},w" ",w" ")');
    const { lines, contexts } = themeContexts(pages);
    for (const [index, line] of lines.entries()) {
      if (!line.includes("SetWindowTheme")) continue;
      expect(contexts[index], `VoxelightPages.nsh:${index + 1} SetWindowTheme`).toBe("dark");
    }
    for (const control of ["VoxelightRun", "DesktopShortcutCheckboxHandle", "StartMenuShortcutCheckboxHandle"]) {
      expect(pages).toMatch(
        new RegExp(`!insertmacro VoxelightPaintControl \\$${control} CHECKBOX`),
      );
    }
  });

  it("keeps every palette SetCtlColors inside a light/dark (non-system) block", () => {
    const { lines, contexts } = themeContexts(pages);
    for (const [index, line] of lines.entries()) {
      if (!line.includes("SetCtlColors") || !line.includes("${VX_")) continue;
      expect(
        ["light", "dark", "non-system"],
        `VoxelightPages.nsh:${index + 1} paints a palette colour in high contrast`,
      ).toContain(contexts[index]);
    }
  });

  it("resets the MUI header with native colours in high contrast", () => {
    const body = macroBody(pages, "VoxelightApplyFrameBody");
    const marker = "${ElseIf} $VoxelightTheme = ${VX_THEME_DARK}";
    const split = body.indexOf(marker);
    expect(split, "VoxelightApplyFrameBody must keep its dark ${ElseIf} branch").toBeGreaterThanOrEqual(0);
    const systemBranch = body.slice(0, split);
    expect(systemBranch).toMatch(/^\s*\$\{If\}\s+\$VoxelightTheme\s+=\s+\$\{VX_THEME_SYSTEM\}/);
    for (const target of [
      "$mui.Header.Text",
      "$mui.Header.SubText",
      "$mui.Header.Background",
      "$mui.Header.Image",
      "$mui.Branding.Text",
    ]) {
      const line = systemBranch
        .split(/\r?\n/)
        .map((candidate) => candidate.trim())
        .find((candidate) => candidate.startsWith(`SetCtlColors ${target} `));
      expect(line, `High contrast must reset ${target}`).toBeDefined();
      const colourArguments = line!.slice(`SetCtlColors ${target} `.length).trim().split(/\s+/);
      expect(colourArguments).toHaveLength(2);
      for (const colourArgument of colourArguments) {
        expect(colourArgument).toMatch(/^(?:""|SYSCLR:\d+)$/);
      }
    }
    expect(systemBranch).toMatch(
      /(?:^|\n)\s*SendMessage\s+\$mui\.Header\.Image\s+\$\{STM_SETIMAGE\}\s+0\s+0\s*(?:\n|$)/,
    );
    expect(systemBranch).not.toContain("DwmSetWindowAttribute");
    expect(body.slice(split + marker.length)).toContain("DwmSetWindowAttribute");
  });

  it("resolves the theme before applying the frame in both GUI inits", () => {
    for (const [name, resolveCall, applyCall] of [
      ["VoxelightGuiInit", "Call VoxelightResolveTheme", "Call VoxelightApplyFrame"],
      ["un.VoxelightGuiInit", "Call un.VoxelightResolveTheme", "Call un.VoxelightApplyFrame"],
    ] as const) {
      const body = functionBody(pages, name);
      const resolveIndex = body.indexOf(resolveCall);
      const applyIndex = body.indexOf(applyCall);
      expect(resolveIndex, `${name} must call ${resolveCall}`).toBeGreaterThanOrEqual(0);
      expect(applyIndex, `${name} must call ${applyCall}`).toBeGreaterThanOrEqual(0);
      expect(resolveIndex).toBeLessThan(applyIndex);
    }
  });

  it("keeps high contrast and the dormant dark skeleton wired", () => {
    expect(pages).toContain("${IsHighContrastModeActive}");
    expect(pages).toContain("${STM_SETIMAGE}");
    expect(pages).toContain("SYSCLR:8");
    expect(pages).toContain("SYSCLR:15");
    expect(pages).toContain("!define VOXELIGHT_THEME_FOLLOW_SYSTEM 0");
    expect(pages).toContain("${AtLeastBuild} 17763");
    expect(pages).toContain("AppsUseLightTheme");
    expect(pages).toContain("${AtLeastBuild} 18986");
    expect(pages).toContain("DwmSetWindowAttribute");
    expect(installer).toContain("!define MUI_PAGE_CUSTOMFUNCTION_SHOW VoxelightInstFilesShow");
    expect(installer).toContain("!define MUI_PAGE_CUSTOMFUNCTION_SHOW un.VoxelightInstFilesShow");

    const guiInit = functionBody(pages, "VoxelightGuiInit");
    const guiInitTheme = themeContexts(guiInit);
    const sceneExtractionIndex = guiInitTheme.lines.findIndex((line) => line.includes("voxelight-scene.bmp"));
    expect(sceneExtractionIndex).toBeGreaterThanOrEqual(0);
    expect(guiInitTheme.contexts[sceneExtractionIndex]).toBe("non-system");
    for (const page of ["PageWelcome", "PageFinish"]) {
      const body = functionBody(pages, page);
      const pageThemeContexts = themeContexts(body);
      for (const [needle, message] of [
        ["voxelight-scene.bmp", `${page} must not show the baked scene bitmap in high-contrast mode`],
        ["${VX_ACCENT}", `${page} must not draw the accent line in high-contrast mode`],
      ]) {
        const index = pageThemeContexts.lines.findIndex((line) => line.includes(needle));
        expect(index, `${page} is missing ${needle}`).toBeGreaterThanOrEqual(0);
        expect(pageThemeContexts.contexts[index], message).toBe("non-system");
      }
    }
  });

  it("ships the palette with the source and runs its guard in npm run check", () => {
    const packageJson = JSON.parse(readFileSync("package.json", "utf8"));
    expect(packageJson.scripts.check).toContain("node scripts/check-installer.mjs");
    expect(readFileSync("scripts/package-source.py", "utf8")).toContain(
      "src-tauri/installer/windows/VoxelightPalette.nsh",
    );
    const assets = readFileSync("scripts/generate-installer-assets.py", "utf8");
    expect(assets).toContain("VoxelightPalette.nsh");
    expect(assets).not.toMatch(/used by the uninstaller's pages/i);
  });

  it("records the Apache-2.0 section 4(b) changes", () => {
    const readme = readFileSync(`${root}/README.md`, "utf8").replace(/\s+/g, " ");
    for (const text of [
      "VoxelightPalette.nsh",
      "#0078d4",
      "high-contrast",
      "VOXELIGHT_THEME_FOLLOW_SYSTEM",
      "Apache License 2.0 section 4(b)",
    ]) {
      expect(readme).toContain(text);
    }
  });
});
