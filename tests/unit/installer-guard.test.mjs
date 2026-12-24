// SPDX-License-Identifier: GPL-3.0-only
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  closeSync,
  cpSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = fileURLToPath(new URL("../../", import.meta.url));
const guard = join(root, "scripts", "check-installer.mjs");
const installerFiles = ["installer.nsi", "utils.nsh", "VoxelightPages.nsh", "VoxelightPalette.nsh", "README.md"];
const installerAssets = [
  "sidebar.bmp",
  "header.bmp",
  "scene.bmp",
  "installer.ico",
  "uninstaller.ico",
];

function makeFixture() {
  const fixture = mkdtempSync(join(tmpdir(), "voxelight-installer-guard-"));
  const installerRoot = join(fixture, "src-tauri", "installer", "windows");
  mkdirSync(join(installerRoot, "languages"), { recursive: true });
  mkdirSync(join(installerRoot, "assets"), { recursive: true });
  mkdirSync(join(fixture, "scripts"), { recursive: true });
  cpSync(join(root, "src-tauri", "tauri.conf.json"), join(fixture, "src-tauri", "tauri.conf.json"));
  for (const file of installerFiles) {
    cpSync(join(root, "src-tauri", "installer", "windows", file), join(installerRoot, file));
  }
  for (const language of ["English", "SimpChinese"]) {
    cpSync(
      join(root, "src-tauri", "installer", "windows", "languages", `${language}.nsh`),
      join(installerRoot, "languages", `${language}.nsh`),
    );
  }
  // The template names the folders that these modules create.
  mkdirSync(join(fixture, "src-tauri", "src"), { recursive: true });
  for (const module of ["instance_backups.rs", "instance_profiles.rs", "instances.rs", "server_manager.rs", "state.rs"]) {
    cpSync(join(root, "src-tauri", "src", module), join(fixture, "src-tauri", "src", module));
  }
  for (const asset of installerAssets) {
    cpSync(
      join(root, "src-tauri", "installer", "windows", "assets", asset),
      join(installerRoot, "assets", asset),
    );
  }
  cpSync(join(root, "scripts", "generate-installer-assets.py"), join(fixture, "scripts", "generate-installer-assets.py"));
  for (const script of ["smoke-install.mjs", "verify-installer-ui.ps1", "build.ps1"]) {
    cpSync(join(root, "scripts", script), join(fixture, "scripts", script));
  }
  const setupFiles = [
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
    "src-tauri/src/install_runner.rs",
    "src-tauri/src/path_check.rs",
    "src-tauri/src/args.rs",
    "src-tauri/src/payload.rs",
    "src-tauri/src/webview2.rs",
    "src-tauri/src/process_scan.rs",
    "src-tauri/src/webview_profile.rs",
  ];
  for (const relative of setupFiles) {
    const dest = join(fixture, "setup", relative);
    mkdirSync(join(dest, ".."), { recursive: true });
    cpSync(join(root, "setup", relative), dest);
  }
  return fixture;
}

function check(fixture) {
  // The Windows sandbox blocks piped child stdio; capture through a file.
  const log = join(fixture, "check-installer.log");
  const descriptor = openSync(log, "w");
  try {
    const result = spawnSync(process.execPath, [guard, "--root", fixture], {
      stdio: ["ignore", descriptor, descriptor],
      windowsHide: true,
    });
    assert.equal(result.error, undefined, result.error?.message);
    return { status: result.status, output: readFileSync(log, "utf8") };
  } finally {
    closeSync(descriptor);
  }
}

function mutate(fixture, relative, transform) {
  const file = join(fixture, relative);
  // A Windows checkout may carry CRLF line endings.
  writeFileSync(file, transform(readFileSync(file, "utf8").replace(/\r\n/g, "\n")));
}

function withFixture(run) {
  const fixture = makeFixture();
  try {
    return run(fixture);
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
}

function expectGuardFailure(mutator, pattern) {
  withFixture((fixture) => {
    mutator(fixture);
    const result = check(fixture);
    assert.equal(result.status, 1, result.output);
    assert.match(result.output, pattern);
  });
}

const installer = "src-tauri/installer/windows/installer.nsi";
const utils = "src-tauri/installer/windows/utils.nsh";
const pages = "src-tauri/installer/windows/VoxelightPages.nsh";

test("installer guard accepts the checked-in template", () => {
  withFixture((fixture) => {
    const result = check(fixture);
    assert.equal(result.status, 0, result.output);
  });
});

test("installer guard keeps backups and servers out of the settings box", () => {
  for (const [from, to, pattern] of [
    ["${If} $DeleteBackupsCheckboxState = 1", "${If} $DeleteAppDataCheckboxState = 1", /BACKUPSFOLDER and PROFILESFOLDER must go only when its own box is ticked/],
    ["${If} $DeleteServersCheckboxState = 1", "${If} $DeleteAppDataCheckboxState = 1", /SERVERSFOLDER must go only when its own box is ticked/],
    ['${AndIf} $1 != "${PROFILESFOLDER}"', "", /Deleting the settings must keep PROFILESFOLDER/],
    ['${AndIf} $1 != "${SERVERSFOLDER}"', "", /Deleting the settings must keep SERVERSFOLDER/],
    ['"instance-backups"', '"backups"', /The backups folder has another name/],
    ["${AndIf} $1 != $2", "", /Kept backups must keep their icons/],
    ['${AndIfNot} ${FileExists} "${APPDATAFOLDER}\\$1\\state.json"', "", /must keep the folder of another launcher/],
  ]) {
    expectGuardFailure((fixture) => mutate(fixture, installer, (text) => {
      assert.ok(text.includes(from), from);
      return text.replace(from, () => to);
    }), pattern);
  }
});

test("installer guard rejects an unguarded remembered install folder", () => {
  withFixture((fixture) => {
    mutate(fixture, installer, (source) => {
      const start = source.indexOf("Function RestorePreviousInstallLocation");
      assert.ok(start >= 0);
      const end = source.indexOf("FunctionEnd", start);
      assert.ok(end > start);
      return `${source.slice(0, start)}Function RestorePreviousInstallLocation
  ReadRegStr $4 SHCTX "\${MANUPRODUCTKEY}" ""
  StrCmp $4 "" +2 0
    StrCpy $INSTDIR $4
FunctionEnd${source.slice(end + "FunctionEnd".length)}`;
    });
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /remembered install folder|launcher executable|executable check/i);
  });
});

test("installer guard rejects a built-in page without its UI font", () => {
  withFixture((fixture) => {
    mutate(fixture, installer, (source) =>
      source.replace('SetFont /LANG=${LANG_ENGLISH} "Segoe UI" 9\n', ""));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /Segoe UI|UI font/i);
  });
});

test("installer guard rejects a custom page without a font", () => {
  withFixture((fixture) => {
    mutate(fixture, installer, (source) =>
      source.replace("    Call VoxelightApplyDialogFonts\n    ${NSD_SetFocus} $R2", "    ${NSD_SetFocus} $R2"));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /PageReinstall.*font|font.*PageReinstall/i);
  });
});

test("installer guard rejects the NSIS branding line", () => {
  withFixture((fixture) => {
    mutate(fixture, installer, (source) =>
      source.replace('BrandingText "Voxelight Launcher"', 'BrandingText "${COPYRIGHT}"'));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /branding/i);
  });
});

test("installer guard rejects smoke cleanup that does not remove the target", () => {
  withFixture((fixture) => {
    mutate(fixture, "scripts/smoke-install.mjs", (source) =>
      source.replace("    await removeSmokeTarget();\n", ""));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /temporary target folder/i);
  });
});

test("installer guard rejects UI verification that does not delete a missing remembered key", () => {
  withFixture((fixture) => {
    mutate(fixture, "scripts/verify-installer-ui.ps1", (source) =>
      source.replace(
        "[Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($installerRegistryPath, $false)",
        "",
      ));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /remembered install key it did not find/i);
  });
});

test("installer guard rejects Setup when passthrough, WebView2 fallback, minimal capabilities, or no-network rules break", () => {
  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/src/main.rs", (source) =>
      source.replace("StartupAction::Passthrough", "StartupAction::Disabled"));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /passthrough/i);
  });

  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/src/main.rs", (source) =>
      source.replace("StartupAction::WebView2Fallback", "StartupAction::NoFallback"));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /WebView2/i);
  });

  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/capabilities/default.json", (source) =>
      source.replace('"setup-commands"', '"setup-commands", "opener:allow-open-url"'));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /minimal|capability/i);
  });

  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/Cargo.toml", (source) =>
      `${source}\nreqwest = "0.12"\n`);
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /network|reqwest/i);
  });

  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/tauri.conf.json", (source) =>
      source.replace("connect-src ipc: http://ipc.localhost;", "connect-src ipc: http://ipc.localhost https://example.invalid;"));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /CSP|HTTP\/HTTPS|connect-src/i);
  });
});

test("installer guard rejects Setup without loader hardening, window fallback, or the running-launcher guard", () => {
  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/build.rs", (source) =>
      source.replaceAll("/DEPENDENTLOADFLAG:0x800", ""));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /DEPENDENTLOADFLAG/);
  });

  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/src/main.rs", (source) =>
      source.replaceAll("SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)", "let _ = 0"));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /SetDefaultDllDirectories/);
  });

  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/src/lib.rs", (source) =>
      source.replaceAll("app.run_return(", "app.run("));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /run_return|fallback/i);
  });

  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/src/install_runner.rs", (source) =>
      source.replaceAll("ensure_launcher_closed", "removed_launcher_check"));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /running|launcherRunning/i);
  });

  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/src/path_check.rs", (source) =>
      source.replaceAll("GetFinalPathNameByHandleW", "GetFinalPathNameByHandleA"));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /real path/i);
  });

  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/src/payload.rs", (source) =>
      source.replaceAll("should_show_startup_error", "show_startup_error"));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /startup error dialog|\/S/i);
  });

  withFixture((fixture) => {
    mutate(fixture, "scripts/build.ps1", (source) =>
      source.replaceAll("--fresh-nsis", "--any-nsis"));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /written by this build/i);
  });

  withFixture((fixture) => {
    mutate(fixture, "scripts/build.ps1", (source) =>
      source.replaceAll("$started.ToString('o') $logPath", "$started.ToString('o')"));
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /written by this build/i);
  });
});

test("installer guard rejects a release Setup built without its embedded UI", () => {
  withFixture((fixture) => {
    mutate(fixture, "scripts/build.ps1", (source) => {
      assert.ok(source.includes("'--features', 'custom-protocol', "));
      return source.replace("'--features', 'custom-protocol', ", "");
    });
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /build\.ps1 must build the release Voxelight Setup with --features custom-protocol/);
  });

  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/Cargo.toml", (source) => {
      assert.ok(source.includes('custom-protocol = ["tauri/custom-protocol"]'));
      return source.replace('custom-protocol = ["tauri/custom-protocol"]', "custom-protocol = []");
    });
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /custom-protocol feature to tauri\/custom-protocol/);
  });

  withFixture((fixture) => {
    mutate(fixture, "setup/src-tauri/build.rs", (source) => {
      assert.ok(source.includes("    require_custom_protocol_for_release();\n"));
      return source.replace("    require_custom_protocol_for_release();\n", "");
    });
    const result = check(fixture);
    assert.equal(result.status, 1);
    assert.match(result.output, /refuse a release build without the custom-protocol feature/);
  });
});

function mutateFunction(fixture, relative, name, transform) {
  mutate(fixture, relative, (source) => {
    const start = source.indexOf(`Function ${name}`);
    assert.ok(start >= 0, `missing fixture function ${name}`);
    const end = source.indexOf("FunctionEnd", start);
    assert.ok(end > start, `unterminated fixture function ${name}`);
    return `${source.slice(0, start)}${transform(source.slice(start, end))}${source.slice(end)}`;
  });
}

function replaceOnce(source, needle, replacement) {
  const index = source.indexOf(needle);
  assert.ok(index >= 0, `missing fixture target: ${needle}`);
  return `${source.slice(0, index)}${replacement}${source.slice(index + needle.length)}`;
}

function replaceOccurrence(source, needle, replacement, occurrence) {
  let index = -1;
  for (let found = 0; found < occurrence; found += 1) {
    index = source.indexOf(needle, index + 1);
    assert.ok(index >= 0, `missing fixture target ${occurrence}: ${needle}`);
  }
  return `${source.slice(0, index)}${replacement}${source.slice(index + needle.length)}`;
}

test("installer guard rejects install-files, registry and dark-checkbox regressions", () => {
  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) => {
      const marker = "!macro VoxelightStyleInstFilesBody";
      const start = source.indexOf(marker);
      assert.ok(start >= 0);
      const condition = "${If} $VoxelightTheme = ${VX_THEME_DARK}";
      const index = source.indexOf(condition, start);
      assert.ok(index > start);
      const at = index + condition.length;
      return `${source.slice(0, at)}\n    GetDlgItem $0 $HWNDPARENT 1004${source.slice(at)}`;
    });
  }, /must not look controls up/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(source, "!insertmacro MUI_INSTFILESPAGE_INTERFACE\n", ""));
  }, /install-files interface must be inserted/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(
        source,
        "SendMessage $mui.InstFilesPage.ProgressBar ${PBM_SETBARCOLOR}",
        "SendMessage $0 ${PBM_SETBARCOLOR}",
      ));
  }, /must send PBM_SETBARCOLOR to \$mui\.InstFilesPage\.ProgressBar/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(
        source,
        "    SetCtlColors $mui.InstFilesPage ${VX_DARK_TEXT_FG} ${VX_DARK_BG_BG}\n",
        "",
      ));
  }, /must paint the \$mui\.InstFilesPage dialog/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(source, "        ClearErrors\n        ReadRegDWORD", "        ReadRegDWORD"));
  }, /missing AppsUseLightTheme/i);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(
        source,
        "        ${IfNot} ${Errors}\n        ${AndIf} $0 = 0",
        "        ${If} 1 = 1",
      ));
  }, /missing AppsUseLightTheme/i);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) => {
      const marker = "!macro VoxelightPaintControl HANDLE ROLE";
      const start = source.indexOf(marker);
      assert.ok(start >= 0);
      const end = source.indexOf("!macroend", start);
      assert.ok(end > start);
      const body = source.slice(start, end);
      return `${source.slice(0, start)}${replaceOnce(
        body,
        "${If} $VoxelightTheme = ${VX_THEME_LIGHT}",
        "${If} $VoxelightTheme <> ${VX_THEME_DARK}",
      )}${source.slice(end)}`;
    });
  }, /outside a light\/dark \(non-system\) block/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(
        source,
        "      System::Call 'UXTHEME::SetWindowTheme(p${HANDLE},w\" \",w\" \")'\n",
        "",
      ));
  }, /must call SetWindowTheme in the dark branch/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) => {
      const marker = "!macro VoxelightPaintControl HANDLE ROLE";
      const start = source.indexOf(marker);
      assert.ok(start >= 0);
      const end = source.indexOf("!macroend", start);
      assert.ok(end > start);
      const needle = "${If} $VoxelightTheme = ${VX_THEME_LIGHT}";
      const body = replaceOnce(
        source.slice(start, end),
        needle,
        `${needle}\n    System::Call 'UXTHEME::SetWindowTheme(p\${HANDLE},w" ",w" ")'`,
      );
      return `${source.slice(0, start)}${body}${source.slice(end)}`;
    });
  }, /may only call SetWindowTheme inside the dark branch/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(
        source,
        "!insertmacro VoxelightPaintControl $VoxelightRun CHECKBOX",
        "!insertmacro VoxelightPaintControl $VoxelightRun TEXT",
      ));
  }, /checkbox VoxelightRun must use the CHECKBOX paint role/);
});

test("installer guard rejects high-contrast branch and reset regressions", () => {
  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) => {
      const condition = "${If} $VoxelightTheme = ${VX_THEME_SYSTEM}";
      const index = source.indexOf(condition);
      assert.ok(index >= 0);
      const at = index + condition.length;
      return `${source.slice(0, at)}
    System::Call 'dwmapi::DwmSetWindowAttribute(p $HWNDPARENT, i 20, *i 1, i 4) i .r0'${source.slice(at)}`;
    });
  }, /High contrast must not call DwmSetWindowAttribute/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      source.replaceAll("DwmSetWindowAttribute", "DwmDisabled"));
  }, /dark branch must keep DwmSetWindowAttribute/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(source, "    SetCtlColors $mui.Header.Text SYSCLR:8 SYSCLR:15\n", ""));
  }, /High contrast must reset \$mui\.Header\.Text/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(
        source,
        'SetCtlColors $mui.Header.Background "" SYSCLR:15',
        'SetCtlColors $mui.Header.Background "" ${VX_LIGHT_BG_BG}',
      ));
  }, /only SYSCLR: or "" colours/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(source, "    SendMessage $mui.Header.Image ${STM_SETIMAGE} 0 0\n", ""));
  }, /STM_SETIMAGE 0 0/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(
        source,
        "  Call VoxelightResolveTheme\n  Call VoxelightApplyFrame\n",
        "  Call VoxelightApplyFrame\n  Call VoxelightResolveTheme\n",
      ));
  }, /VoxelightGuiInit must resolve the theme before applying the frame/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(
        source,
        "  Call un.VoxelightResolveTheme\n  Call un.VoxelightApplyFrame\n",
        "  Call un.VoxelightApplyFrame\n  Call un.VoxelightResolveTheme\n",
      ));
  }, /un\.VoxelightGuiInit must resolve the theme before applying the frame/);

  expectGuardFailure((fixture) => {
    mutateFunction(fixture, pages, "PageWelcome", (body) =>
      replaceOnce(
        body,
        "${If} $VoxelightTheme <> ${VX_THEME_SYSTEM}",
        "${If} 1 = 1",
      ));
  }, /PageWelcome must not show the baked scene bitmap in high-contrast mode/);

  expectGuardFailure((fixture) => {
    mutateFunction(fixture, pages, "PageWelcome", (body) =>
      replaceOccurrence(
        body,
        "${If} $VoxelightTheme <> ${VX_THEME_SYSTEM}",
        "${If} 1 = 1",
        2,
      ));
  }, /PageWelcome must not draw the accent line in high-contrast mode/);

  expectGuardFailure((fixture) => {
    mutateFunction(fixture, pages, "VoxelightGuiInit", (body) =>
      replaceOnce(
        body,
        "${If} $VoxelightTheme <> ${VX_THEME_SYSTEM}",
        "${If} 1 = 1",
      ));
  }, /must not extract the baked scene bitmap/);
});

test("installer guard requires a successful process check and an interactive prompt before shutdown", () => {
  for (const check of ['${If} $R0 == ""', "${If} $0 != 0", "RSTRTMGR::RmGetList", "${ElseIf} $0 != 0"]) {
    expectGuardFailure((fixture) => {
      mutate(fixture, utils, (source) => replaceOnce(source, check, "Skipped"));
    }, /process check/);
  }
  for (const condition of ["${IfNot} ${Silent}", "${AndIf} $PassiveMode != 1", "MessageBox MB_OKCANCEL $R2"]) {
    expectGuardFailure((fixture) => {
      mutate(fixture, utils, (source) => replaceOnce(source, condition, ""));
    }, /interactive prompt/);
  }
  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) => replaceOnce(source, '!include "${__FILEDIR__}\\utils.nsh"', ""));
  }, /checked-in utils.nsh/);
});

test("installer guard keeps unattended runs away from a running launcher and copies it last", () => {
  for (const occurrence of [1, 2]) {
    expectGuardFailure((fixture) => {
      mutate(fixture, installer, (source) =>
        replaceOccurrence(source, "  !insertmacro CheckIfAppIsRunning ", "  ; ", occurrence));
    }, /must check for a running launcher/);
  }

  expectGuardFailure((fixture) => {
    mutate(fixture, installer, (source) => {
      const copy = '  File "${MAINBINARYSRCPATH}"\n';
      return replaceOnce(replaceOnce(source, copy, ""), "  ; Copy resources\n", `${copy}  ; Copy resources\n`);
    });
  }, /main executable after every other file/);

  expectGuardFailure((fixture) => {
    mutate(fixture, installer, (source) => replaceOnce(source, "AllowSkipFiles off\n", ""));
  }, /AllowSkipFiles off/);
});

test("installer guard keeps the icon refresh after an update", () => {
  expectGuardFailure((fixture) => {
    mutate(fixture, installer, (source) => replaceOnce(source, "  !insertmacro UPDATEFILEASSOC\n", ""));
  }, /must refresh the icons/);
});

test("installer guard keeps the classic installer from asking for a language", () => {
  expectGuardFailure((fixture) => {
    mutate(fixture, "src-tauri/tauri.conf.json", (source) => {
      const config = JSON.parse(source);
      config.bundle.windows.nsis.displayLanguageSelector = true;
      return JSON.stringify(config, null, 2);
    });
  }, /must not ask for a language/);
});

test("installer guard keeps the uninstaller from asking for a language", () => {
  expectGuardFailure((fixture) => {
    mutate(fixture, installer, (source) =>
      replaceOnce(source, "Function un.onInit\n", "Function un.onInit\n  !insertmacro MUI_UNGETLANGUAGE\n"));
  }, /must not ask for a language/);
  expectGuardFailure((fixture) => {
    mutate(fixture, installer, (source) => replaceOnce(source, "    StrCpy $LANGUAGE $0\n", ""));
  }, /must not ask for a language/);
});

test("installer guard rejects inline colour and MUI colour-default regressions", () => {
  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) => `${source}\nSetCtlColors $R1 0x63635D 0xF3F1EB\n`);
  }, /SetCtlColors must use a palette colour/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      `${source}\nSendMessage $0 \${PBM_SETBARCOLOR} 0 0x00D47800\n`);
  }, /inline a COLORREF in a colour SendMessage/);

  expectGuardFailure((fixture) => {
    mutate(fixture, pages, (source) =>
      replaceOnce(
        source,
        '!define MUI_BGCOLOR   "${VX_LIGHT_BG_BG}"',
        '!define /ifndef MUI_BGCOLOR   "${VX_LIGHT_BG_BG}"',
      ));
  }, /plain !define/);

  expectGuardFailure((fixture) => {
    mutate(fixture, installer, (source) =>
      replaceOnce(
        source,
        "!include MUI2.nsh\n",
        '!include MUI2.nsh\n!define MUI_BGCOLOR "FFFFFF"\n',
      ));
  }, /installer\.nsi must not define MUI_BGCOLOR/);
});
