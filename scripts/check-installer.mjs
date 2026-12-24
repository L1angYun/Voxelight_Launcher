import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const rootArgument = process.argv.indexOf("--root");
const root = rootArgument >= 0
  ? path.resolve(process.argv[rootArgument + 1])
  : path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const installerRoot = path.join(root, "src-tauri", "installer", "windows");
const config = JSON.parse(fs.readFileSync(path.join(root, "src-tauri", "tauri.conf.json"), "utf8"));
const nsis = config.bundle.windows.nsis;
const requiredFiles = [
  "installer.nsi",
  "utils.nsh",
  "VoxelightPages.nsh",
  "VoxelightPalette.nsh",
  "README.md",
  "languages/English.nsh",
  "languages/SimpChinese.nsh",
  "assets/sidebar.bmp",
  "assets/header.bmp",
  "assets/scene.bmp",
  "assets/installer.ico",
  "assets/uninstaller.ico",
];
for (const relative of requiredFiles) {
  assert(fs.existsSync(path.join(installerRoot, relative)), `Missing custom installer file: ${relative}`);
}
for (const script of ["generate-installer-assets.py", "verify-installer-ui.ps1"]) {
  assert(fs.existsSync(path.join(root, "scripts", script)), `Missing installer verification script: ${script}`);
}

assert.equal(nsis.installMode, "currentUser", "NSIS must remain current-user");
assert.equal(nsis.template, "installer/windows/installer.nsi");
assert.equal(nsis.installerHooks, "installer/windows/VoxelightPages.nsh");
assert.deepEqual(nsis.languages, ["English", "SimpChinese"]);
// NSIS then takes the display language of Windows: Chinese on a Chinese system, English on any other.
assert.equal(nsis.displayLanguageSelector, false, "The classic installer must not ask for a language");
assert.deepEqual(nsis.customLanguageFiles, {
  English: "installer/windows/languages/English.nsh",
  SimpChinese: "installer/windows/languages/SimpChinese.nsh",
});
assert.equal(nsis.sidebarImage, "installer/windows/assets/sidebar.bmp");
assert.equal(nsis.headerImage, "installer/windows/assets/header.bmp");
assert.equal(nsis.installerIcon, "installer/windows/assets/installer.ico");
assert.equal(nsis.uninstallerIcon, "installer/windows/assets/uninstaller.ico");
assert.equal(nsis.uninstallerHeaderImage, "installer/windows/assets/header.bmp");

const template = fs.readFileSync(path.join(installerRoot, "installer.nsi"), "utf8");
const customPages = fs.readFileSync(path.join(installerRoot, "VoxelightPages.nsh"), "utf8");
for (const variable of [
  "compression",
  "manufacturer",
  "product_name",
  "version",
  "version_with_build",
  "homepage",
  "install_mode",
  "license",
  "installer_icon",
  "sidebar_image",
  "header_image",
  "uninstaller_icon",
  "uninstaller_header_image",
  "main_binary_name",
  "main_binary_path",
  "bundle_id",
  "copyright",
  "out_file",
  "arch",
  "additional_plugins_path",
  "allow_downgrades",
  "display_language_selector",
  "install_webview2_mode",
  "webview2_installer_args",
  "webview2_bootstrapper_path",
  "webview2_installer_path",
  "minimum_webview2_version",
  "uninstaller_sign_cmd",
  "estimated_size",
  "start_menu_folder",
]) {
  assert(template.includes(`{{${variable}}}`), `Missing Tauri template variable: ${variable}`);
}
for (const token of [
  "{{#each resources}}",
  "{{#each resources_dirs}}",
  "{{#each binaries}}",
  "{{#each resources_ancestors}}",
  "{{#each languages}}",
  "{{#each language_files}}",
  "{{#if installer_hooks}}",
]) assert(template.includes(token), `Missing Tauri resource/template expansion: ${token}`);

const pageOrder = [
  "Page custom PageWelcome",
  "!insertmacro MUI_PAGE_DIRECTORY",
  "Page custom PageOptions",
  "!insertmacro MUI_PAGE_INSTFILES",
  "Page custom PageFinish",
];
let previous = -1;
for (const token of pageOrder) {
  const index = template.indexOf(token);
  assert(index > previous, `Installer page order is not welcome → location → options → install → finish: ${token}`);
  previous = index;
}
assert(!template.includes("MUI_PAGE_LICENSE"), "The custom five-page flow must not add a separate license page");
assert(template.includes("PageReinstall"), "Upgrade/reinstall choice must remain available");
assert(template.includes("RequestExecutionLevel user"), "currentUser execution level is required");
assert.match(
  template,
  /!if "\$\{INSTALLMODE\}" == "perMachine"\s+RequestExecutionLevel admin\s+!endif/,
  "The upstream admin branch must remain conditional on perMachine mode",
);
assert.match(
  template,
  /!if "\$\{INSTALLMODE\}" == "currentUser"\s+RequestExecutionLevel user\s+!endif/,
  "The active currentUser branch must explicitly request a standard user token",
);
assert.equal(
  [...template.matchAll(/RequestExecutionLevel admin/g)].length,
  1,
  "No additional administrator execution level may be introduced",
);
assert(template.includes("${GetOptions} $CMDLINE \"/P\""), "Passive /P handling must remain");
assert(template.includes("${GetOptions} $CMDLINE \"/UPDATE\""), "Upgrade /UPDATE handling must remain");
assert(
  !template.includes('!include "VoxelightPages.nsh"'),
  "The custom page include must use Tauri's absolute installerHooks path, not a target-relative sibling",
);
assert(template.includes("MUI_PAGE_INSTFILES"), "Real file-copy progress must use the native install page");
assert(template.includes("MUI_DIRECTORYPAGE_TEXT_TOP"), "Location copy must use the MUI2 directory-page macro");
assert(template.includes("DetailPrint \"$(installPreparing)\""), "Install phase must have a real start message");
assert(template.includes("DetailPrint \"$(installCompleted)\""), "Install phase must have a real completion message");
assert(!/Sleep\s+\d+|FakeProgress|SetProgress/i.test(template), "No fabricated progress is allowed");
assert(customPages.includes("NSD_SetFocus"), "Native controls must receive keyboard focus");
assert(customPages.includes("NSD_CreateCheckBox"), "Options must use native checkboxes");
assert(
  /Function CreateOrUpdateStartMenuShortcut[\s\S]*?\$\{OrIf\} \$NoShortcutMode = 1[\s\S]*?FunctionEnd/.test(template),
  "Start menu option must control only the Start menu shortcut",
);
assert(
  /Function CreateOrUpdateDesktopShortcut[\s\S]*?\$\{OrIf\} \$NoDesktopShortcutMode = 1[\s\S]*?FunctionEnd/.test(template),
  "Desktop option must control only the desktop shortcut",
);
assert(
  !template.includes("MUI_FINISHPAGE_SHOWREADME"),
  "The finish page must not repeat the desktop shortcut option",
);
assert(template.includes("${If} $DeleteAppDataCheckboxState = 1"), "Data deletion must remain an explicit opt-in");
assert(
  !/StrCpy\s+\$Delete\w+CheckboxState\s+1(?:\s|$)/m.test(template),
  "Delete-data must not be assigned as the default",
);

function functionSource(source, name) {
  const marker = `Function ${name}`;
  const start = source.indexOf(marker);
  assert(start >= 0, `Missing installer function: ${name}`);
  const end = source.indexOf("FunctionEnd", start + marker.length);
  assert(end > start, `Unterminated installer function: ${name}`);
  return source.slice(start, end);
}

function macroSource(source, name) {
  const marker = `!macro ${name}`;
  const start = source.indexOf(marker);
  assert(start >= 0, `Missing installer macro: ${name}`);
  const bodyStart = start + marker.length;
  const end = source.indexOf("!macroend", bodyStart);
  assert(end > bodyStart, `Unterminated installer macro: ${name}`);
  return source.slice(bodyStart, end);
}

function themeFrameKind(line) {
  const match = /^\$\{If\}\s+\$VoxelightTheme\s+(=|<>)\s+\$\{(VX_THEME_(?:LIGHT|DARK|SYSTEM))\}$/.exec(line.trim());
  if (!match) return null;
  const [, operator, theme] = match;
  if (theme === "VX_THEME_LIGHT" && operator === "=") return "light";
  if (theme === "VX_THEME_DARK" && operator === "=") return "dark";
  if (theme === "VX_THEME_SYSTEM" && operator === "=") return "system";
  if (theme === "VX_THEME_SYSTEM" && operator === "<>") return "non-system";
  return "unsafe";
}

// Walks the LogicLib theme conditionals in source order and records the nearest
// enclosing $VoxelightTheme block for every line. Compile-time !if branches and
// one-line ${IfThen} constructs are not theme blocks.
function themeContexts(source) {
  const lines = source.replace(/\r\n/g, "\n").split("\n");
  const stack = [];
  const contexts = [];
  for (const [index, line] of lines.entries()) {
    const trimmed = line.trim();
    if (trimmed.startsWith("${EndIf}")) {
      assert(stack.length > 0, `Unbalanced \${EndIf} in installer page source at line ${index + 1}`);
      stack.pop();
    } else if (trimmed.startsWith("${ElseIf}")) {
      assert(stack.length > 0, `Unbalanced \${ElseIf} in installer page source at line ${index + 1}`);
      const kind = themeFrameKind(trimmed.replace(/^\$\{ElseIf\}/, "${If}"));
      stack[stack.length - 1] = kind ?? "other";
    } else if (trimmed.startsWith("${Else}")) {
      assert(stack.length > 0, `Unbalanced \${Else} in installer page source at line ${index + 1}`);
      stack[stack.length - 1] = stack[stack.length - 1] === "other" ? "other" : "unsafe";
    } else if (trimmed.startsWith("${If}") || trimmed.startsWith("${IfNot}")) {
      stack.push(themeFrameKind(trimmed) ?? "other");
    }
    const enclosing = [...stack].reverse().find((kind) => kind !== "other");
    contexts.push(enclosing ?? null);
  }
  assert.equal(stack.length, 0, "Unbalanced \${If} in installer page source");
  return { lines, contexts };
}

const restorePreviousInstallLocation = functionSource(template, "RestorePreviousInstallLocation");
assert(
  restorePreviousInstallLocation.includes('ReadRegStr $4 SHCTX "${MANUPRODUCTKEY}" ""'),
  "RestorePreviousInstallLocation must still read the remembered install folder",
);
const rememberedExecutableCheck = '${FileExists} "$4\\${MAINBINARYNAME}.exe"';
const rememberedExecutableIndex = restorePreviousInstallLocation.indexOf(rememberedExecutableCheck);
const rememberedDirectoryCopyIndex = restorePreviousInstallLocation.indexOf("StrCpy $INSTDIR $4");
const rememberedGuardEndIndex = restorePreviousInstallLocation.indexOf(
  "${EndIf}",
  rememberedExecutableIndex,
);
assert(
  rememberedExecutableIndex >= 0,
  "RestorePreviousInstallLocation must require the launcher executable in the remembered folder",
);
assert(
  rememberedDirectoryCopyIndex > rememberedExecutableIndex &&
    rememberedDirectoryCopyIndex < rememberedGuardEndIndex,
  "The remembered install folder may only replace InstallDir inside the executable check",
);
// Every other read of the remembered folder must be followed by the same
// executable check, falling back to the chosen InstallDir when it is stale.
for (const match of template.matchAll(/ReadRegStr\s+\$4\s+SHCTX\s+"\$\{MANUPRODUCTKEY\}"\s+""/g)) {
  if (restorePreviousInstallLocation.includes(match[0]) && template.indexOf(restorePreviousInstallLocation) <= match.index
    && match.index < template.indexOf(restorePreviousInstallLocation) + restorePreviousInstallLocation.length) continue;
  const following = template.slice(match.index, match.index + 260);
  assert(
    /\$\{IfNot\}\s+\$\{FileExists\}\s+"\$4\\\$\{MAINBINARYNAME\}\.exe"\s+StrCpy\s+\$4\s+"\$INSTDIR"\s+\$\{EndIf\}/.test(following),
    "A remembered install folder read outside RestorePreviousInstallLocation must be checked for the launcher executable",
  );
}

// Setup installs silently, so no language is stored, and the macro would then open
// its English language box before the uninstaller.
const uninstallerInit = functionSource(template, "un.onInit").replace(/;[^\r\n]*/g, "").replace(/\s+/g, " ");
assert(
  !uninstallerInit.includes("MUI_UNGETLANGUAGE") && !uninstallerInit.includes("LANGDLL_DISPLAY") &&
    uninstallerInit.includes('"${MUI_LANGDLL_REGISTRY_VALUENAME}" ${If} $0 != "" StrCpy $LANGUAGE $0 ${EndIf}'),
  "The uninstaller must not ask for a language: it takes the stored one, or the language of Windows",
);

const languageReserveIndex = template.indexOf("!insertmacro MUI_RESERVEFILE_LANGDLL");
const installerInitIndex = template.indexOf("Function .onInit");
assert(languageReserveIndex >= 0 && installerInitIndex > languageReserveIndex, "Language setup order changed");
for (const [language, font] of [
  ["LANG_ENGLISH", "Segoe UI"],
  ["LANG_SIMPCHINESE", "Microsoft YaHei UI"],
]) {
  const fontDeclaration = new RegExp(
    `^SetFont /LANG=\\$\\{${language}\\} "${font}" \\d+$`,
    "m",
  ).exec(template);
  assert(fontDeclaration, `Missing ${font} UI font for ${language} on the built-in installer pages`);
  const fontIndex = template.indexOf(fontDeclaration[0]);
  assert(
    fontIndex > languageReserveIndex && fontIndex < installerInitIndex,
    `The ${language} UI font must be set after the language files are loaded and before .onInit`,
  );
}

for (const [page, source] of [
  ["PageWelcome", customPages],
  ["PageReinstall", template],
  ["PageOptions", customPages],
  ["PageFinish", customPages],
]) {
  const body = functionSource(source, page);
  assert(
    /WM_SETFONT|\$Voxelight(?:Body|Semibold|Small|Display)Font|VoxelightApplyDialogFonts/.test(body),
    `Installer page ${page} must apply a UI font to its controls`,
  );
}
const guiInit = functionSource(customPages, "VoxelightGuiInit");
assert(
  guiInit.includes("SendMessage $mui.Header.Text ${WM_SETFONT}"),
  "The MUI header must use the Voxelight UI font",
);
assert(
  guiInit.includes("SendMessage $mui.Branding.Text ${WM_SETFONT} $VoxelightSmallFont 1"),
  "The branding line must use the small UI font",
);
assert(
  guiInit.includes('SendMessage $mui.Branding.Text ${WM_SETTEXT} 0 "STR:Voxelight Launcher"'),
  "The branding line must read Voxelight Launcher",
);
assert(
  template.includes('BrandingText "Voxelight Launcher"'),
  "The template branding text must be Voxelight Launcher, not the NSIS version line",
);
assert(
  !template.includes('BrandingText "${COPYRIGHT}"') && !template.includes("$(^Branding)"),
  "The NSIS branding text must not be kept",
);
assert(
  functionSource(customPages, "un.VoxelightGuiInit").includes('"STR:Voxelight Launcher"'),
  "The uninstaller branding line must read Voxelight Launcher",
);

// ---------------------------------------------------------------------------
// Palette, high contrast and the dormant dark skeleton (R9 WP-12 / spec §6)
// ---------------------------------------------------------------------------
const palette = fs.readFileSync(path.join(installerRoot, "VoxelightPalette.nsh"), "utf8");
function paletteDefine(name) {
  const match = new RegExp(`^!define\\s+${name}\\s+(?:"([^"]+)"|(0x[0-9A-Fa-f]+))\\s*$`, "m").exec(palette);
  assert(match, `Missing palette define: ${name}`);
  return match[1] ?? match[2];
}
for (const [name, value] of [
  ["VX_LIGHT_BG_BG", "F3F1EB"],
  ["VX_LIGHT_TEXT_FG", "202328"],
  ["VX_LIGHT_TEXT2_FG", "484C52"],
  ["VX_ACCENT", "0078D4"],
  ["VX_DARK_BG_BG", "141516"],
  ["VX_DARK_TEXT_FG", "EEEDE9"],
  ["VX_DARK_TEXT2_FG", "B3B2AF"],
  ["VX_DARK_TEXT3_FG", "8F8F8B"],
  ["VX_DARK_FIELD_BG", "1C1D1F"],
  ["VX_DARK_TRACK_BG", "242527"],
  ["VX_DARK_HAIRLINE_BG", "2E2E2E"],
]) {
  assert.equal(paletteDefine(name), value, `Palette ${name} drifted from the R9 spec`);
}
assert(
  customPages.includes('!include "${__FILEDIR__}\\VoxelightPalette.nsh"'),
  "VoxelightPages.nsh must include the palette through its own absolute directory",
);
assert(
  /^!define MUI_BGCOLOR\s+"\$\{VX_LIGHT_BG_BG\}"$/m.test(customPages) &&
    /^!define MUI_TEXTCOLOR\s+"\$\{VX_LIGHT_TEXT_FG\}"$/m.test(customPages),
  "MUI's compile-time page colours must come from the palette with plain !define",
);
assert(
  !/^!define\s+(?:\/ifndef\s+)?MUI_(?:BG|TEXT)COLOR\b/m.test(template),
  "installer.nsi must not define MUI_BGCOLOR / MUI_TEXTCOLOR; the hooks file owns them",
);

// High contrast must reset every MUI header colour to native colours, clear the
// baked header image, and leave DwmSetWindowAttribute to the dark branch.
const frameBody = macroSource(customPages, "VoxelightApplyFrameBody");
const darkBranchMarker = "${ElseIf} $VoxelightTheme = ${VX_THEME_DARK}";
const darkBranchIndex = frameBody.indexOf(darkBranchMarker);
assert(darkBranchIndex >= 0, "VoxelightApplyFrameBody must keep its dark ${ElseIf} branch");
const systemBranch = frameBody.slice(0, darkBranchIndex);
const darkBranch = frameBody.slice(darkBranchIndex + darkBranchMarker.length);
assert(
  /^\s*\$\{If\}\s+\$VoxelightTheme\s+=\s+\$\{VX_THEME_SYSTEM\}/.test(systemBranch),
  "VoxelightApplyFrameBody must start with the high-contrast branch",
);
for (const target of ["$mui.Header.Text", "$mui.Header.SubText", "$mui.Header.Background", "$mui.Header.Image", "$mui.Branding.Text"]) {
  const line = systemBranch
    .split(/\r?\n/)
    .map((candidate) => candidate.trim())
    .find((candidate) => candidate.startsWith(`SetCtlColors ${target} `));
  assert(line, `High contrast must reset ${target}`);
  const colourArguments = line.slice(`SetCtlColors ${target} `.length).trim().split(/\s+/);
  assert.equal(colourArguments.length, 2, `High contrast must reset ${target} with a text and a background colour`);
  for (const colourArgument of colourArguments) {
    assert(
      /^(?:""|SYSCLR:\d+)$/.test(colourArgument),
      `High contrast must reset ${target} with only SYSCLR: or "" colours, not ${colourArgument}`,
    );
  }
}
assert(
  /(?:^|\n)\s*SendMessage\s+\$mui\.Header\.Image\s+\$\{STM_SETIMAGE\}\s+0\s+0\s*(?:\n|$)/.test(systemBranch),
  "High contrast must clear the baked header image with STM_SETIMAGE 0 0",
);
assert(
  !systemBranch.includes("DwmSetWindowAttribute"),
  "High contrast must not call DwmSetWindowAttribute",
);
assert(
  darkBranch.includes("DwmSetWindowAttribute"),
  "The dark branch must keep DwmSetWindowAttribute",
);

// High contrast must not extract or display the baked artwork, and must not
// draw the accent line on the custom pages.
const guiInitTheme = themeContexts(guiInit);
const sceneExtractionIndex = guiInitTheme.lines.findIndex((line) => line.includes("voxelight-scene.bmp"));
assert(sceneExtractionIndex >= 0, "VoxelightGuiInit must extract the scene bitmap for non-high-contrast themes");
assert.equal(
  guiInitTheme.contexts[sceneExtractionIndex],
  "non-system",
  "High-contrast mode must not extract the baked scene bitmap",
);
for (const page of ["PageWelcome", "PageFinish"]) {
  const body = functionSource(customPages, page);
  const pageThemeContexts = themeContexts(body);
  for (const [needle, message] of [
    ["voxelight-scene.bmp", `${page} must not show the baked scene bitmap in high-contrast mode`],
    ["${VX_ACCENT}", `${page} must not draw the accent line in high-contrast mode`],
  ]) {
    const index = pageThemeContexts.lines.findIndex((line) => line.includes(needle));
    assert(index >= 0, `${page} is missing ${needle}`);
    assert.equal(pageThemeContexts.contexts[index], "non-system", message);
  }
}

const paletteSources = {
  "VoxelightPages.nsh": customPages,
  "VoxelightPalette.nsh": palette,
  "installer.nsi": template,
};
const allowedSetCtlColorsArgument = /^(?:""|transparent|\/BRANDING|SYSCLR:\d+|\$\{VX_[A-Z0-9_]+\})$/;
const colourMessages = new Set([
  "PBM_SETBARCOLOR",
  "PBM_SETBKCOLOR",
  "LVM_SETBKCOLOR",
  "LVM_SETTEXTCOLOR",
  "LVM_SETTEXTBKCOLOR",
]);
for (const [name, source] of Object.entries(paletteSources)) {
  assert(
    !/(?:#?b4f17a|#?538900)/i.test(source),
    `${name} must not use the retired brand green (#b4f17a / 538900)`,
  );
  if (name === "VoxelightPalette.nsh") continue;
  for (const [index, line] of source.replace(/\r\n/g, "\n").split("\n").entries()) {
    if (line.trimStart().startsWith(";")) continue;
    if (line.includes("SetCtlColors")) {
      const parts = line.replace(/;.*$/, "").trim().split(/\s+/);
      assert.equal(parts[0], "SetCtlColors", `${name}:${index + 1} has a malformed SetCtlColors call`);
      assert(parts.length >= 2, `${name}:${index + 1} SetCtlColors has no control handle`);
      for (const argument of parts.slice(2)) {
        assert(
          allowedSetCtlColorsArgument.test(argument),
          `${name}:${index + 1} SetCtlColors must use a palette colour ("" | transparent | /BRANDING | SYSCLR:n | \${VX_*}), not ${argument}`,
        );
      }
    }
    if (line.includes("SendMessage")) {
      const usedMessages = [...line.matchAll(/\$\{([A-Z0-9_]+)\}/g)].map((match) => match[1]);
      if (usedMessages.some((message) => colourMessages.has(message))) {
        const withoutMacros = line.replace(/\$\{[^}]+\}/g, "");
        assert(
          !/(?:0x)?[0-9A-Fa-f]{6,8}/.test(withoutMacros),
          `${name}:${index + 1} must not inline a COLORREF in a colour SendMessage`,
        );
      }
    }
  }
}

// Every SetCtlColors that paints a palette colour must be inside a light, dark
// or explicitly non-system block. High contrast may only reach native colours.
const pageTheme = themeContexts(customPages);
for (const [index, line] of pageTheme.lines.entries()) {
  if (!line.includes("SetCtlColors") || !line.includes("${VX_")) continue;
  const context = pageTheme.contexts[index];
  assert(
    context === "light" || context === "dark" || context === "non-system",
    `VoxelightPages.nsh:${index + 1} paints a \${VX_*} colour outside a light/dark (non-system) block`,
  );
}

// The custom page checkboxes need their Windows theme disabled in dark mode,
// or the themed control ignores SetCtlColors. High contrast must never do this.
const paintControl = macroSource(customPages, "VoxelightPaintControl");
assert(
  paintControl.includes('UXTHEME::SetWindowTheme(p${HANDLE},w" ",w" ")'),
  "Dark custom-page checkboxes must call SetWindowTheme in the dark branch",
);
for (const [index, line] of pageTheme.lines.entries()) {
  if (!line.includes("SetWindowTheme")) continue;
  assert.equal(
    pageTheme.contexts[index],
    "dark",
    `VoxelightPages.nsh:${index + 1} may only call SetWindowTheme inside the dark branch`,
  );
}
for (const control of ["VoxelightRun", "DesktopShortcutCheckboxHandle", "StartMenuShortcutCheckboxHandle"]) {
  assert(
    new RegExp(`!insertmacro VoxelightPaintControl \\$${control} CHECKBOX`).test(customPages),
    `Custom-page checkbox ${control} must use the CHECKBOX paint role`,
  );
}

// The install-files pages resolve their controls on the inner #32770 page.
const instFilesInterfaceIndex = customPages.indexOf("!insertmacro MUI_INSTFILESPAGE_INTERFACE");
const styleInstFilesStart = customPages.indexOf("!macro VoxelightStyleInstFilesBody");
assert(instFilesInterfaceIndex >= 0, "MUI's install-files interface must be inserted for the custom SHOW functions");
assert(
  styleInstFilesStart > instFilesInterfaceIndex,
  "MUI's install-files interface must be inserted before the custom SHOW functions use its variables",
);
const styleInstFiles = macroSource(customPages, "VoxelightStyleInstFilesBody");
assert(
  !/\bGetDlgItem\b/.test(styleInstFiles),
  "The dark install-files styling must not look controls up on $HWNDPARENT",
);
assert(
  styleInstFiles.includes("$mui.InstFilesPage.ProgressBar") &&
    styleInstFiles.includes("$mui.InstFilesPage.Log"),
  "The dark install-files styling must use MUI's $mui.InstFilesPage controls",
);
assert(
  /SetCtlColors\s+\$mui\.InstFilesPage\s+\$\{VX_DARK_TEXT_FG\}\s+\$\{VX_DARK_BG_BG\}/.test(styleInstFiles),
  "The dark install-files styling must paint the $mui.InstFilesPage dialog",
);
for (const [message, control] of [
  ["PBM_SETBARCOLOR", "ProgressBar"],
  ["PBM_SETBKCOLOR", "ProgressBar"],
  ["LVM_SETBKCOLOR", "Log"],
  ["LVM_SETTEXTCOLOR", "Log"],
  ["LVM_SETTEXTBKCOLOR", "Log"],
]) {
  assert(
    new RegExp(`SendMessage\\s+\\$mui\\.InstFilesPage\\.${control}\\s+\\$\\{${message}\\}`).test(styleInstFiles),
    `The dark install-files styling must send ${message} to $mui.InstFilesPage.${control}`,
  );
}

// A missing AppsUseLightTheme value means light, not dark.
const resolveTheme = macroSource(customPages, "VoxelightResolveThemeBody");
assert(
  /\$\{If\}\s+\$\{AtLeastBuild\}\s+17763[\s\S]*?ClearErrors\s+ReadRegDWORD\s+\$0\s+HKCU\s+"\$\{VX_PERSONALIZE_KEY\}"\s+"AppsUseLightTheme"\s+\$\{IfNot\}\s+\$\{Errors\}\s+\$\{AndIf\}\s+\$0\s+=\s+0\s+StrCpy\s+\$VoxelightTheme\s+\$\{VX_THEME_DARK\}/.test(resolveTheme),
  "A missing AppsUseLightTheme value must stay light: ClearErrors, IfNot Errors, then $0 = 0",
);

// Theme resolution must happen before the frame is applied in both GUI inits.
for (const [name, resolveCall, applyCall] of [
  ["VoxelightGuiInit", "Call VoxelightResolveTheme", "Call VoxelightApplyFrame"],
  ["un.VoxelightGuiInit", "Call un.VoxelightResolveTheme", "Call un.VoxelightApplyFrame"],
]) {
  const body = functionSource(customPages, name);
  const resolveIndex = body.indexOf(resolveCall);
  const applyIndex = body.indexOf(applyCall);
  assert(resolveIndex >= 0, `${name} must call ${resolveCall}`);
  assert(applyIndex >= 0, `${name} must call ${applyCall}`);
  assert(resolveIndex < applyIndex, `${name} must resolve the theme before applying the frame`);
}

assert(
  !customPages.includes("VoxelightStyleStandardPage"),
  "The unused VoxelightStyleStandardPage function must stay deleted",
);
assert(
  customPages.includes("!define VOXELIGHT_THEME_FOLLOW_SYSTEM 0"),
  "The dark skeleton must stay disabled by default",
);
assert(
  customPages.includes("${IsHighContrastModeActive}"),
  "The theme resolver must keep NSIS's high-contrast check",
);
for (const token of ["SYSCLR:8", "SYSCLR:15", "${STM_SETIMAGE}"]) {
  assert(customPages.includes(token), `High-contrast handling is missing ${token}`);
}
const unGuiInitRegistration = "!define MUI_CUSTOMFUNCTION_UNGUIINIT un.VoxelightGuiInit";
assert(
  customPages.includes(unGuiInitRegistration),
  "The uninstaller GUI init must be registered",
);
assert(
  customPages.includes("${AtLeastBuild} 17763") &&
    customPages.includes("AppsUseLightTheme") &&
    customPages.includes("${AtLeastBuild} 18986") &&
    customPages.includes("i 20, *i 1, i 4") &&
    customPages.includes("i 19, *i 1, i 4"),
  "The dormant dark skeleton must keep the Windows 10 theme/build rules",
);
assert(
  template.includes("!define MUI_PAGE_CUSTOMFUNCTION_SHOW VoxelightInstFilesShow") &&
    template.includes("!define MUI_PAGE_CUSTOMFUNCTION_SHOW un.VoxelightInstFilesShow") &&
    template.includes("Call un.VoxelightPageShow"),
  "The standard install/uninstall pages must keep their basic dark-skeleton colours",
);

const assetsScript = fs.readFileSync(path.join(root, "scripts", "generate-installer-assets.py"), "utf8");
assert(
  assetsScript.includes("VoxelightPalette.nsh"),
  "scripts/generate-installer-assets.py must point at the palette",
);
assert(
  !/used by the uninstaller's pages/i.test(assetsScript) &&
    /never display it|never shows/i.test(assetsScript),
  "The sidebar.bmp comment must describe Tauri's unused sidebarImage",
);

const english = fs.readFileSync(path.join(installerRoot, "languages", "English.nsh"), "utf8");
const chinese = fs.readFileSync(path.join(installerRoot, "languages", "SimpChinese.nsh"), "utf8");
const langKeys = (source) => new Set([...source.matchAll(/^LangString\s+(\w+)\s+/gm)].map((match) => match[1]));
// Backups and server worlds exist nowhere else: deleting the settings must leave them, and
// each goes only when its own box is ticked. The launcher has nothing in the roaming folder.
{
  const code = template.replace(/^\s*;.*$/gm, "");
  const recursive = [...code.matchAll(/RmDir\s+\/r\s+"([^"]+)"/gi)].map((match) => match[1])
    .filter((folder) => /APPDATA/i.test(folder));
  assert.deepEqual(recursive, [
    "${APPDATAFOLDER}\\$1", "${APPDATAFOLDER}\\${BACKUPSFOLDER}",
    "${APPDATAFOLDER}\\${PROFILESFOLDER}", "${APPDATAFOLDER}\\${SERVERSFOLDER}",
  ], "The uninstaller must not delete the whole data folder at once");
  const confirm = functionSource(template, "un.ConfirmShow");
  const field = confirm.indexOf("GetDlgItem $9 $1 1000");
  assert(
    field >= 0 && confirm.indexOf("*$8(i, i, i, i .r5)") > field && !/StrCpy\s+\$5\s+\d/.test(confirm),
    "The boxes must start below the folder field, wherever the font puts it",
  );
  const removal = code.slice(code.indexOf("Section Uninstall")).replace(/\s+/g, " ");
  for (const [state, folders] of [["DeleteBackups", ["BACKUPSFOLDER", "PROFILESFOLDER"]], ["DeleteServers", ["SERVERSFOLDER"]]]) {
    for (const folder of folders) {
      assert(
        functionSource(template, "un.DeleteAppData").includes('${AndIf} $1 != "${' + folder + '}"'),
        `Deleting the settings must keep ${folder}`,
      );
    }
    const removed = folders.map((folder) => 'RmDir /r "${APPDATAFOLDER}\\${' + folder + '}"').join(" ");
    assert(
      removal.includes("${If} $" + state + "CheckboxState = 1 " + removed + " ${EndIf}"),
      `${folders.join(" and ")} must go only when its own box is ticked`,
    );
  }
  assert(
    removal.includes("${If} $UpdateMode <> 1 SetShellVarContext current ${If} $DeleteBackupsCheckboxState = 1"),
    "An update must delete no backups or servers",
  );
  // The settings go after the backups, so the icons stay exactly as long as a backup names them.
  const settings = functionSource(template, "un.DeleteAppData").replace(/\s+/g, " ");
  assert(
    removal.includes("${If} $DeleteAppDataCheckboxState = 1 Call un.DeleteAppData ${EndIf} ${If} $DeleteServersCheckboxState = 1") &&
      settings.includes('${If} ${FileExists} "${APPDATAFOLDER}\\${BACKUPSFOLDER}\\*.*" ${OrIf} ${FileExists} "${APPDATAFOLDER}\\${PROFILESFOLDER}\\*.*" StrCpy $2 "${ICONSFOLDER}" ${EndIf}') &&
      settings.includes("${AndIf} $1 != $2 "),
    "Kept backups must keep their icons",
  );
  assert(
    settings.includes('${AndIfNot} ${FileExists} "${APPDATAFOLDER}\\$1\\state.json"'),
    "Deleting the settings must keep the folder of another launcher",
  );
  const rust = (name) => fs.readFileSync(path.join(root, "src-tauri", "src", name), "utf8");
  assert(template.includes('!define BACKUPSFOLDER "instance-backups"') &&
    rust("instance_backups.rs").includes('data_dir.join("instance-backups")'), "The backups folder has another name");
  assert(template.includes('!define PROFILESFOLDER "profile-backups"') &&
    rust("instance_profiles.rs").includes('PROFILE_BACKUP_FOLDER: &str = "profile-backups"'), "The version profile backups have another name");
  assert(template.includes('!define SERVERSFOLDER "servers"') &&
    rust("server_manager.rs").includes('safe_join(&state.data_dir, "servers")'), "The servers folder has another name");
  assert(template.includes('!define ICONSFOLDER "instance-icons"') &&
    rust("instances.rs").includes('data_dir.join("instance-icons")'), "The icons folder has another name");
  assert(rust("state.rs").includes('STATE_FILE: &str = "state.json"'), "The settings file has another name");
}
const englishKeys = langKeys(english);
const chineseKeys = langKeys(chinese);
for (const key of [
  "welcomeTitle",
  "welcomeDescription",
  "optionsTitle",
  "optionsDescription",
  "desktopShortcut",
  "startMenuShortcut",
  "locationDescription",
  "installPreparing",
  "installCompleted",
  "finishTitle",
  "finishDescription",
  "dataRetention",
  "createDesktop",
  "alreadyInstalled",
  "chooseHowToInstall",
  "uninstallApp",
  "deleteAppData",
  "deleteBackups",
  "deleteServers",
]) {
  assert(englishKeys.has(key), `Missing English installer text: ${key}`);
  assert(chineseKeys.has(key), `Missing SimpChinese installer text: ${key}`);
}
assert.deepEqual(englishKeys, chineseKeys, "Installer language files must cover the same message IDs");
for (const [language, source] of [["English", english], ["SimpChinese", chinese]]) {
  for (const [id, value] of source.matchAll(/^LangString\s+(\w+)\s+.*"([^"]*)"$/gm)) {
    if (id !== "choowHowToInstall") assert(value.trim(), `${language} has an empty installer message: ${id}`);
  }
}

const bmp = (file, width, height) => {
  const bytes = fs.readFileSync(file);
  assert.equal(bytes.toString("ascii", 0, 2), "BM", `${path.basename(file)} is not a valid BMP`);
  assert.equal(bytes.readUInt32LE(18), width, `${path.basename(file)} has wrong width`);
  assert.equal(bytes.readUInt32LE(22), height, `${path.basename(file)} has wrong height`);
};
bmp(path.join(installerRoot, "assets", "sidebar.bmp"), 164, 314);
bmp(path.join(installerRoot, "assets", "header.bmp"), 150, 57);
for (const name of ["installer.ico", "uninstaller.ico"]) {
  const bytes = fs.readFileSync(path.join(installerRoot, "assets", name));
  assert.equal(bytes.readUInt16LE(0), 0, `${name} is not an ICO file`);
  assert.equal(bytes.readUInt16LE(2), 1, `${name} is not an ICO file`);
  assert(bytes.readUInt16LE(4) >= 4, `${name} must contain multiple icon sizes`);
}

const smoke = fs.readFileSync(path.join(root, "scripts", "smoke-install.mjs"), "utf8");
assert.match(smoke, /repeat|upgrade|reinstall/i, "Smoke test must cover repeated installation");
assert.match(smoke, /owned-install-fixture\.txt/, "Repeated installation must preserve the owned fixture");
assert.match(smoke, /dataNamesAfter/, "Real user data must be checked after install/uninstall");
assert.match(
  smoke,
  /const rememberedBefore = readRememberedInstallLocationState\(\);/,
  "Smoke test must record the remembered install location before installing",
);
assert.match(
  smoke,
  /restoreRememberedInstallLocationState\(rememberedBefore\);/,
  "Smoke test must restore the remembered install location after uninstalling",
);
assert.match(
  smoke,
  /await removeSmokeTarget\(\);/,
  "Smoke test must remove the temporary target folder",
);
assert.match(
  smoke,
  /\$key\.GetValueNames\(\)/,
  "Smoke test must record every value in the remembered install key",
);
assert.match(
  smoke,
  /\$key\.SetValue\(/,
  "Smoke test must restore the remembered install key values",
);
assert.match(
  smoke,
  /DeleteSubKeyTree/,
  "Smoke test must delete a remembered install key it did not find",
);
assert.match(
  smoke,
  /rememberedBefore\.exists/,
  "Smoke report must record whether the remembered install key existed",
);
assert.match(
  smoke,
  /rememberedLocationPointsAtTarget: false/,
  "Smoke report must state that the remembered location no longer points at the temporary target",
);
assert.match(
  smoke,
  /post-uninstall cleanup restored the remembered install location and removed the temporary target/,
  "Smoke report must include a cleanup check",
);
const verify = fs.readFileSync(path.join(root, "scripts", "verify-installer-ui.ps1"), "utf8");
for (const token of ["English", "SimpChinese", "Cancel", "keyboard", "screenshot", "protected", "UIAutomationClient"]) {
  assert(verify.includes(token), `Installer UI verification lacks ${token}`);
}
for (const [token, message] of [
  ["Get-InstallerRegistryState", "must record the remembered install key before installing"],
  ["$key.GetValueNames()", "must snapshot every remembered install key value"],
  ["$key.SetValue(", "must restore the remembered install key values"],
  ["[bool]$registryBefore.exists", "must record whether the remembered install key existed"],
  ["Get-RememberedInstallLocation", "must inspect the remembered install location after uninstalling"],
  ["DeleteSubKeyTree($installerRegistryPath", "must delete a remembered install key it did not find"],
  ["rememberedLocationPointsAtTarget", "must report whether the remembered location still points at the temporary target"],
  ["post-uninstall cleanup restored the remembered install location and removed the temporary target", "must report the cleanup result"],
]) {
  assert(verify.includes(token), `Installer UI verification ${message}`);
}

// ---------------------------------------------------------------------------
// Voxelight Setup (front-end wrapper around the silent NSIS payload)
// ---------------------------------------------------------------------------
const setupRoot = path.join(root, "setup");
const setupTauriRoot = path.join(setupRoot, "src-tauri");
const requiredSetupFiles = [
  "index.html",
  "src/App.tsx",
  "src/setupApi.ts",
  "src-tauri/Cargo.toml",
  "src-tauri/tauri.conf.json",
  "src-tauri/app.manifest",
  "src-tauri/build.rs",
  "src-tauri/capabilities/default.json",
  "src-tauri/permissions/setup.toml",
  "src-tauri/src/main.rs",
  "src-tauri/src/lib.rs",
  "src-tauri/src/args.rs",
  "src-tauri/src/install_runner.rs",
  "src-tauri/src/path_check.rs",
  "src-tauri/src/payload.rs",
  "src-tauri/src/webview2.rs",
  "src-tauri/src/process_scan.rs",
  "src-tauri/src/webview_profile.rs",
];
for (const relative of requiredSetupFiles) {
  assert(fs.existsSync(path.join(setupRoot, relative)), `Missing Voxelight Setup file: setup/${relative}`);
}

// 1. Passthrough & payload verification checks
const setupMain = fs.readFileSync(path.join(setupTauriRoot, "src", "main.rs"), "utf8");
const setupLib = fs.readFileSync(path.join(setupTauriRoot, "src", "lib.rs"), "utf8");
const setupArgs = fs.readFileSync(path.join(setupTauriRoot, "src", "args.rs"), "utf8");
const setupPayload = fs.readFileSync(path.join(setupTauriRoot, "src", "payload.rs"), "utf8");
const setupBuildRs = fs.readFileSync(path.join(setupTauriRoot, "build.rs"), "utf8");
const setupInstallRunner = fs.readFileSync(path.join(setupTauriRoot, "src", "install_runner.rs"), "utf8");
const setupPathCheck = fs.readFileSync(path.join(setupTauriRoot, "src", "path_check.rs"), "utf8");
const setupProcessScan = fs.readFileSync(path.join(setupTauriRoot, "src", "process_scan.rs"), "utf8");
const setupWebviewProfile = fs.readFileSync(path.join(setupTauriRoot, "src", "webview_profile.rs"), "utf8");
assert(setupMain.includes("decide_startup_action"), "Voxelight Setup must decide startup mode before creating any window");
const passthroughIndex = setupMain.indexOf("StartupAction::Passthrough");
const webviewFallbackIndex = setupMain.indexOf("StartupAction::WebView2Fallback");
const launchUiIndex = setupMain.indexOf("run_ui()");
assert(
  passthroughIndex >= 0 && passthroughIndex < launchUiIndex,
  "Voxelight Setup must handle NSIS CLI passthrough before creating any window",
);
assert(
  /StartupAction::Passthrough\([^)]*\)\s*=>\s*\{[\s\S]*?run_embedded_payload\([\s\S]*?std::process::exit\(/.test(setupMain),
  "Voxelight Setup passthrough must execute the embedded payload and return its exit code",
);
assert(setupArgs.includes("pub fn should_passthrough"), "Voxelight Setup must detect NSIS CLI flags for passthrough");
assert(setupArgs.includes("raw_arg"), "Voxelight Setup must pass /D= unquoted so NSIS handles spaces");
assert(setupPayload.includes("create_dir(&candidate)"), "Voxelight Setup must create its extraction folder exclusively");
assert(setupPayload.includes("create_new(true)"), "Voxelight Setup must create its extracted payload file exclusively");
assert(
  setupPayload.includes("digest_equals") && setupPayload.includes("PAYLOAD_SHA256"),
  "Voxelight Setup must verify the payload SHA-256 against the compiled-in digest before running",
);

// 2. WebView2 fallback checks
const setupWebview2 = fs.readFileSync(path.join(setupTauriRoot, "src", "webview2.rs"), "utf8");
assert(
  webviewFallbackIndex >= 0 && webviewFallbackIndex < launchUiIndex,
  "Voxelight Setup must check WebView2 availability and fall back before creating any window",
);
assert(
  /StartupAction::WebView2Fallback\s*=>\s*\{[\s\S]*?run_embedded_payload\(&\[\]\)[\s\S]*?std::process::exit\(/.test(setupMain),
  "Voxelight Setup WebView2 fallback must launch the embedded NSIS payload with its normal UI",
);
assert(
  setupWebview2.includes("{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"),
  "Voxelight Setup WebView2 detection must check the official Evergreen WebView2 client GUID",
);
assert(
  setupWebview2.includes("WOW6432Node") && setupWebview2.includes("HKEY_CURRENT_USER") && setupWebview2.includes("0.0.0.0"),
  "Voxelight Setup WebView2 detection must inspect machine and user hives and reject 0.0.0.0",
);

// 3. Minimal capabilities & non-elevation checks
const setupManifest = fs.readFileSync(path.join(setupTauriRoot, "app.manifest"), "utf8");
assert(setupManifest.includes('level="asInvoker"'), "Voxelight Setup manifest must run asInvoker");
assert(
  !/requireAdministrator|highestAvailable/i.test(setupManifest),
  "Voxelight Setup manifest must never request elevation",
);

const setupCapabilities = JSON.parse(
  fs.readFileSync(path.join(setupTauriRoot, "capabilities", "default.json"), "utf8"),
);
assert.deepEqual(setupCapabilities.windows, ["setup"], "Voxelight Setup capabilities must scope only to the setup window");
const expectedSetupPermissions = [
  "core:window:allow-start-dragging",
  "core:window:allow-minimize",
  "core:window:allow-close",
  "core:event:allow-listen",
  "core:event:allow-unlisten",
  "setup-commands",
];
assert.deepEqual(
  [...setupCapabilities.permissions].sort(),
  [...expectedSetupPermissions].sort(),
  "Voxelight Setup capabilities must remain strictly minimal",
);
for (const entry of setupCapabilities.permissions) {
  assert.equal(typeof entry, "string", "Voxelight Setup capabilities must not include broad object permission scopes");
  assert(
    !/^(?:core:default|opener:|shell:|fs:|http:|dialog:)/i.test(entry),
    `Disallowed broad capability in Voxelight Setup: ${entry}`,
  );
}

const setupPermissionsToml = fs.readFileSync(path.join(setupTauriRoot, "permissions", "setup.toml"), "utf8");
const allowedCommandsMatch = setupPermissionsToml.match(/commands\.allow\s*=\s*\[([\s\S]*?)\]/);
assert(allowedCommandsMatch, "Voxelight Setup permissions must declare commands.allow");
const allowedCommands = [...allowedCommandsMatch[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]).sort();
assert.deepEqual(
  allowedCommands,
  [
    "get_license_text",
    "get_setup_state",
    "launch_installed",
    "open_classic_installer",
    "pick_install_directory",
    "start_install",
    "validate_install_path",
  ],
  "Voxelight Setup command permission allowlist must stay minimal",
);

// 4. No network access, strict CSP, and no duplicated font binaries
const setupCargo = fs.readFileSync(path.join(setupTauriRoot, "Cargo.toml"), "utf8");
for (const forbiddenCrate of [
  "reqwest",
  "hyper",
  "ureq",
  "surf",
  "tauri-plugin-http",
  "tauri-plugin-opener",
  "tauri-plugin-shell",
]) {
  assert(
    !new RegExp(`^\\s*${forbiddenCrate}\\s*=`, "m").test(setupCargo),
    `Voxelight Setup must not depend on network or shell crate: ${forbiddenCrate}`,
  );
}

const setupTauriConf = JSON.parse(fs.readFileSync(path.join(setupTauriRoot, "tauri.conf.json"), "utf8"));
const setupCsp = setupTauriConf.app?.security?.csp ?? "";
assert(setupCsp.includes("default-src 'self'"), "Voxelight Setup CSP must restrict default-src to 'self'");
assert(
  setupCsp.includes("connect-src ipc: http://ipc.localhost;"),
  "Voxelight Setup CSP must restrict connect-src strictly to local Tauri IPC",
);
assert(!/https?:/i.test(setupCsp.replace("http://ipc.localhost", "")), "Voxelight Setup CSP must not allow external HTTP/HTTPS origins");
assert(setupCsp.includes("object-src 'none'") && setupCsp.includes("frame-src 'none'"), "Voxelight Setup CSP must block objects and frames");
const setupWindow = setupTauriConf.app?.windows?.[0];
assert(setupWindow && setupWindow.decorations === false && setupWindow.resizable === false, "Voxelight Setup window must be frameless and non-resizable");

function walkSetupFiles(dir, result = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (["target", "gen", "node_modules"].includes(entry.name)) continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walkSetupFiles(full, result);
    else result.push(full);
  }
  return result;
}
for (const file of walkSetupFiles(setupRoot)) {
  assert(!/\.(?:woff2?|ttf|otf)$/i.test(file), `Fonts must not be duplicated under setup/: ${path.relative(root, file)}`);
  if (file.startsWith(path.join(setupRoot, "src")) && /\.(?:ts|tsx)$/.test(file) && !/\.test\.tsx?$/.test(file)) {
    const content = fs.readFileSync(file, "utf8");
    assert(
      !/\b(?:fetch\s*\(|XMLHttpRequest|new\s+WebSocket|new\s+EventSource)\b/.test(content),
      `Voxelight Setup UI must not make network requests: ${path.relative(root, file)}`,
    );
  }
}

// 5. DLL search hardenings (Setup can be launched from Downloads)
for (const token of [
  "/DEPENDENTLOADFLAG:0x800",
  "/DELAYLOAD:dwmapi.dll",
  "/DELAYLOAD:WINHTTP.dll",
  "/DELAYLOAD:USERENV.dll",
  "/DELAYLOAD:RstrtMgr.DLL",
  "delayimp.lib",
]) {
  assert(
    setupBuildRs.includes(token),
    `Voxelight Setup build.rs must keep the loader hardening: ${token}`,
  );
}
const mainBody = setupMain.slice(setupMain.indexOf("fn main()"));
const dllHardeningIndex = mainBody.indexOf("SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)");
const firstArgumentIndex = mainBody.indexOf("std::env::args_os");
assert(
  dllHardeningIndex >= 0 && firstArgumentIndex > dllHardeningIndex,
  "Voxelight Setup main must call SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) before reading the command line",
);
assert(
  !/std::process::Command::new|std::fs::|tauri::Builder/.test(mainBody.slice(0, dllHardeningIndex)),
  "No DLL-loading or app startup code may run before SetDefaultDllDirectories",
);

// 6. Window failures must return control instead of panicking under panic=abort
assert(setupLib.includes("run_return("), "Voxelight Setup must use run_return so a window failure can reach the NSIS fallback");
assert(setupLib.includes("UiOutcome::WindowFailed"), "Voxelight Setup must report window creation failure to main");
assert(
  /UiOutcome::WindowFailed\(error\)\)\s*=>\s*\{[\s\S]*?fall_back_to_nsis/.test(setupMain),
  "Voxelight Setup main must run the NSIS UI after a window creation failure",
);
assert(
  setupLib.includes("app.handle().exit(0)"),
  "A failed window build must ask the event loop to exit instead of returning Err from Tauri's setup callback",
);
assert(
  setupLib.includes(".data_directory(webview_temp)"),
  "Voxelight Setup must always use its private WebView2 data folder",
);
assert(
  setupLib.includes("create_webview_profile") &&
    setupWebviewProfile.includes("WEBVIEW_PROFILE_PREFIX") &&
    setupWebviewProfile.includes("CLEANUP_ATTEMPTS"),
  "Voxelight Setup must create a private WebView2 profile and retry its cleanup",
);
assert(
  setupWebviewProfile.includes("cleanup_with_retries") &&
    setupLib.includes("cleanup_webview_profile"),
  "The temporary WebView2 profile must be removed after the webview processes exit",
);

// 7. Raw passthrough must keep the original command line and stay silent on failure
assert(
  setupArgs.includes("GetCommandLineW") && setupArgs.includes("raw_command_line_tail"),
  "Voxelight Setup must read the raw command line for passthrough",
);
assert(
  setupMain.includes("run_embedded_payload_raw") && setupPayload.includes("raw_arg"),
  "Voxelight Setup must forward the raw command-line tail with raw_arg",
);
assert(
  setupPayload.includes("should_show_startup_error") && setupPayload.includes('eq_ignore_ascii_case("/S")'),
  "Voxelight Setup must not show a startup error dialog when /S is present",
);
assert(
  setupPayload.includes("PAYLOAD_START_FAILURE_EXIT_CODE") && setupPayload.includes("PAYLOAD_START_FAILURE_EXIT_CODE: i32 = 2"),
  "Voxelight Setup must use a documented exit code distinct from NSIS user-cancelled 1",
);

// 7b. An unattended run never closes a running launcher, and the launcher's
// executable is the last file copied, so a failed update keeps the old one.
const utils = fs.readFileSync(path.join(installerRoot, "utils.nsh"), "utf8");
const appCheck = macroSource(utils, "CheckIfAppIsRunning").replace(/;[^\r\n]*/g, "").replace(/\s+/g, " ");
const refuse = "!insertmacro RestartManager_EndSession $R0 Abort $R1";
assert(
  appCheck.includes([
    "${If} $0 = ${ERROR_MORE_DATA}",
    "${IfNot} ${Silent}",
    "${AndIf} $PassiveMode != 1",
    "MessageBox MB_OKCANCEL $R2 IDOK kill_${UniqueID}",
    "${EndIf}",
    refuse,
    "kill_${UniqueID}:",
  ].join(" ")) &&
    appCheck.match(/kill_\$\{UniqueID\}/g)?.length === 2 &&
    appCheck.indexOf("RSTRTMGR::RmShutdown") > appCheck.indexOf("kill_${UniqueID}:"),
  "Only the interactive prompt may authorize launcher shutdown",
);
assert(
  appCheck.includes('RestartManager_StartSession $R0 ${If} $R0 == "" Abort $R1') &&
    appCheck.includes('RestartManager_RegisterFile $R0 "${executablePath}" ${If} $0 != 0 ' + refuse) &&
    appCheck.includes("RSTRTMGR::RmGetList") &&
    appCheck.includes("${ElseIf} $0 != 0 " + refuse),
  "A failed process check must stop installation",
);
assert(
  template.includes('!include "{{installer_hooks}}"') &&
    customPages.includes('!include "${__FILEDIR__}\\utils.nsh"') &&
    !template.includes('!include "utils.nsh"'),
  "The installer must use the checked-in utils.nsh",
);
for (const section of ["Section Install", "Section Uninstall"]) {
  const start = template.search(new RegExp(`^${section}\\s*$`, "m"));
  const body = start < 0 ? "" : template.slice(start, template.indexOf("\nSectionEnd", start));
  assert(body.includes("!insertmacro CheckIfAppIsRunning "), `${section} must check for a running launcher`);
  if (section === "Section Install") {
    const launcher = body.indexOf('File "${MAINBINARYSRCPATH}"');
    assert(
      launcher > body.indexOf("{{#each resources}}") && launcher > body.indexOf("{{#each binaries}}"),
      "Section Install must copy the main executable after every other file",
    );
    assert(
      body.indexOf("!insertmacro UPDATEFILEASSOC") > body.indexOf("Call CreateOrUpdateDesktopShortcut"),
      "Section Install must refresh the icons after the shortcuts: Windows keeps the old one for the same path",
    );
  }
}
assert(/^AllowSkipFiles off\s*$/m.test(template), "The installer must stop when a file cannot be written (AllowSkipFiles off)");

// 8. Setup checks for a running launcher before starting the silent payload.
assert(
  setupInstallRunner.includes("launcherRunning") && setupInstallRunner.includes("ensure_launcher_closed"),
  "Voxelight Setup must refuse a silent install while the target launcher is running",
);
assert(
  setupProcessScan.includes("QueryFullProcessImageNameW") && setupProcessScan.includes("any_launcher_running"),
  "The process scan must compare real process image paths with the target launcher path",
);
assert(
  setupProcessScan.includes("MAIN_BINARY_NAME"),
  "The process scan must use the launcher executable name",
);

// 9. Path validation uses real paths and rejects shared writable roots
assert(
  setupPathCheck.includes("GetFinalPathNameByHandleW"),
  "Path validation must resolve the deepest existing folder to its real path",
);
assert(
  setupPathCheck.includes("shared_writable_roots") &&
    setupPathCheck.includes("ProgramData") &&
    setupPathCheck.includes("Users\\Public") &&
    setupPathCheck.includes("is_drive_root"),
  "Path validation must reject ProgramData, Public and drive roots",
);

// Elevated Setup must not start the launcher with its own token
assert(
  setupLib.includes("launch_available(is_process_elevated())") &&
    setupLib.includes("launchBlockedElevated"),
  "Voxelight Setup must not launch the installed app from an elevated process",
);

// 10. Temp extraction only inspects the folder it created
assert(
  !setupPayload.includes("checked_ancestors(base_temp)"),
  "Temp extraction must not reject a redirected folder above %TEMP%",
);

// 11. Release tooling: Setup marker + fresh NSIS payload only
assert(
  /concat!\(\s*"VOXELIGHT_SETUP_HOST_V1:",\s*env!\("VOXELIGHT_LAUNCHER_VERSION"\),\s*"\\0"/.test(setupLib) &&
    setupMain.includes("black_box(voxelight_setup_lib::SETUP_BINARY_MARKER)"),
  "Voxelight Setup must retain its versioned release marker",
);
assert(
  setupPayload.includes("PAYLOAD_SHA256"),
  "Voxelight Setup must still verify the embedded payload hash",
);

const buildScript = fs.readFileSync(path.join(root, "scripts", "build.ps1"), "utf8");
assert(buildScript.includes("VOXELIGHT_SETUP_PAYLOAD"), "scripts/build.ps1 must embed the NSIS payload into Voxelight Setup");
assert(buildScript.includes("VoxelightLauncher-$version-x64-setup.exe"), "scripts/build.ps1 must output Voxelight Setup under the release asset name");
assert(buildScript.includes("_x64-nsis.exe"), "scripts/build.ps1 must preserve the raw NSIS installer artifact for smoke tests");
assert(
  /--fresh-nsis [^\r\n]*\$started\.ToString\('o'\) \$logPath/.test(buildScript),
  "scripts/build.ps1 must only embed an NSIS installer written by this build",
);

// 12. The release Setup embeds its UI. Without Tauri's custom-protocol feature
// the executable carries no pages and its window loads build.devUrl instead.
const setupFeatures = setupCargo.replace(/\r\n/g, "\n").match(/^\[features\]\n([\s\S]*?)(?=^\[|(?![\s\S]))/m);
assert(
  setupFeatures && /^custom-protocol\s*=\s*\[\s*"tauri\/custom-protocol"\s*\]/m.test(setupFeatures[1]),
  "Voxelight Setup Cargo.toml must map its custom-protocol feature to tauri/custom-protocol",
);
const setupCargoArgs = buildScript.match(/\$cargoArgs\s*=\s*@\(([^)]*)\)/);
assert(
  setupCargoArgs &&
    setupCargoArgs[1].includes("'--release'") &&
    setupCargoArgs[1].includes("$setupManifest") &&
    /'--features',\s*'(?:tauri\/)?custom-protocol'/.test(setupCargoArgs[1]),
  "scripts/build.ps1 must build the release Voxelight Setup with --features custom-protocol so its UI is embedded",
);
const setupBuildMain = setupBuildRs.slice(setupBuildRs.indexOf("fn main()"));
assert(
  /fn require_custom_protocol_for_release\(\)\s*\{[\s\S]*?profile == "release" && tauri_build::is_dev\(\)[\s\S]*?panic!/.test(setupBuildRs) &&
    setupBuildMain.includes("require_custom_protocol_for_release();"),
  "Voxelight Setup build.rs must refuse a release build without the custom-protocol feature",
);

console.log("Installer source checks passed: NSIS template, single-source palette, high-contrast header and branch split, install-files page handles, dark checkbox theming, dormant dark skeleton, Voxelight Setup passthrough, WebView2 fallback, loader hardening, private WebView2 profile, running-launcher guard, path checks, minimal capabilities, no network, no duplicated fonts, an embedded release Setup UI, and build integration.");
