import { readFileSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import { createLauncherI18n, resolveLocale, SUPPORTED_LOCALES } from "./index";
import { formatBytes, formatDate, formatNumber } from "./format";

function localeKeys(path: string): string[] {
  const value = JSON.parse(readFileSync(fileURLToPath(new URL(path, import.meta.url)), "utf8"));
  const keys: string[] = [];
  const visit = (node: unknown, prefix = "") => {
    if (typeof node !== "object" || node === null || Array.isArray(node)) {
      keys.push(prefix);
      return;
    }
    for (const [key, child] of Object.entries(node)) visit(child, prefix ? `${prefix}.${key}` : key);
  };
  visit(value);
  return keys.sort();
}

function localeEntries(path: string): Record<string, string> {
  const value = JSON.parse(readFileSync(fileURLToPath(new URL(path, import.meta.url)), "utf8"));
  const entries: Record<string, string> = {};
  const visit = (node: unknown, prefix = "") => {
    if (typeof node === "string") {
      entries[prefix] = node;
      return;
    }
    if (typeof node !== "object" || node === null || Array.isArray(node)) return;
    for (const [key, child] of Object.entries(node)) visit(child, prefix ? `${prefix}.${key}` : key);
  };
  visit(value);
  return entries;
}

function entriesFor(locale: string): Record<string, string> {
  const directory = `./locales/${locale}`;
  const namespaces = readdirSync(fileURLToPath(new URL(directory, import.meta.url))).filter((file) => file.endsWith(".json"));
  return Object.fromEntries(namespaces.flatMap((file) => Object.entries(localeEntries(`${directory}/${file}`))
    .map(([key, value]) => [`${file.slice(0, -5)}.${key}`, value] as const)));
}

function placeholders(value: string): string {
  return [...value.matchAll(/\{\{[^}]+\}\}/g)].map((match) => match[0]).sort().join("|");
}

const pluralBase = (key: string) => key.replace(/_(?:zero|one|two|few|many|other)$/, "");

describe("launcher i18n", () => {
  it("maps system and unsupported locales to supported languages", () => {
    expect(resolveLocale("system", "zh-SG")).toBe("zh-CN");
    expect(resolveLocale("system", "zh-Hans-CN")).toBe("zh-CN");
    expect(resolveLocale("system", "zh-TW")).toBe("zh-TW");
    expect(resolveLocale("system", "zh-HK")).toBe("zh-TW");
    expect(resolveLocale("system", "zh-Hant")).toBe("zh-TW");
    expect(resolveLocale("system", "ja-JP")).toBe("ja-JP");
    expect(resolveLocale("system", "ko-KR")).toBe("ko-KR");
    expect(resolveLocale("system", "ru-RU")).toBe("ru-RU");
    expect(resolveLocale("system", "es-MX")).toBe("es-ES");
    expect(resolveLocale("system", "fr-FR")).toBe("en-US");
    expect(resolveLocale("en-US", "zh-CN")).toBe("en-US");
    expect(resolveLocale("ja-JP", "zh-CN")).toBe("ja-JP");
  });

  it("loads bundled translations without a network request and falls back safely", async () => {
    const fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);
    const chinese = createLauncherI18n("system", "zh-CN");
    const english = createLauncherI18n("system", "fr-FR");
    const japanese = createLauncherI18n("system", "ja-JP");
    const traditional = createLauncherI18n("system", "zh-TW");
    await Promise.all([chinese.initPromise, english.initPromise, japanese.initPromise, traditional.initPromise]);
    expect(chinese.language).toBe("zh-CN");
    expect(english.language).toBe("en-US");
    expect(japanese.language).toBe("ja-JP");
    expect(traditional.language).toBe("zh-TW");
    expect(chinese.t("actions.launch")).toBe("启动游戏");
    expect(english.t("actions.launch")).toBe("Launch game");
    expect(japanese.t("actions.launch")).not.toBe("actions.launch");
    expect(traditional.t("actions.launch")).not.toBe("actions.launch");
    expect(english.t("missing.key")).not.toBe("missing.key");
    expect(fetchMock).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  it("keeps all supported locale key sets identical in common", () => {
    const reference = localeKeys("./locales/en-US/common.json");
    for (const locale of SUPPORTED_LOCALES) {
      expect(localeKeys(`./locales/${locale}/common.json`), locale).toEqual(reference);
    }
  });

  it("keeps placeholders intact in every locale and plural variant", () => {
    const english = entriesFor("en-US");
    const englishByBase = new Map<string, string>();
    for (const [key, value] of Object.entries(english)) {
      const base = pluralBase(key);
      const previous = englishByBase.get(base);
      if (previous === undefined || (!placeholders(previous) && placeholders(value))) englishByBase.set(base, value);
    }
    for (const locale of SUPPORTED_LOCALES) {
      const translated = entriesFor(locale);
      for (const [key, value] of Object.entries(translated)) {
        const englishValue = english[key] ?? englishByBase.get(pluralBase(key));
        expect(englishValue, `${locale}/${key}`).toBeDefined();
        const referencePlaceholders = placeholders(englishValue!);
        // English sometimes hardcodes the singular ("Clear 1 unfinished download?");
        // a locale may still name the count there, so only exact sets are compared.
        if (!referencePlaceholders) continue;
        expect(placeholders(value), `${locale}/${key}`).toBe(referencePlaceholders);
      }
    }
  });

  it("names the conflicting file and explains missing export dependencies in every locale", () => {
    for (const locale of SUPPORTED_LOCALES) {
      const shell = localeEntries(`./locales/${locale}/shell.json`);
      expect(shell["errors.instance.conversionConflict"], locale).toContain("{{file}}");
      expect(shell["errors.instance.exportDependenciesUnknown"], locale).toBeTruthy();
    }
  });

  it("distinguishes removing Aurora from deleting its folder in Russian", () => {
    const library = localeEntries("./locales/ru-RU/library.json");
    expect(library.remove).not.toBe(library["workspace.deleteInstance"]);
  });

  it("names the Aurora backup target early in Spanish history", () => {
    const downloads = localeEntries("./locales/es-ES/downloads.json");
    for (const [key, target] of [["backup", "instancia"], ["world-backup", "mundo"]]) {
      expect(String(downloads["tasks.kind." + key]).slice(0, 20)).toContain(target);
    }
  });

  it("keeps the accessible names of look-alike controls distinct", () => {
    for (const locale of SUPPORTED_LOCALES) {
      const shell = localeEntries(`./locales/${locale}/shell.json`);
      const common = localeEntries(`./locales/${locale}/common.json`);
      const settings = localeEntries(`./locales/${locale}/settings.json`);
      expect(shell["topbar.search"], locale).toBeTruthy();
      expect(shell["topbar.search"], locale).not.toBe(common["actions.search"]);
      expect(shell["window.close"], locale).not.toBe(common["actions.close"]);
      expect(shell["topbar.downloadsIdle"], locale).not.toBe(common["navigation.downloads"]);
      expect(shell["instanceSwitcher.listLabel"], locale).not.toBe(shell["topbar.currentInstance"]);
      expect(settings["instanceSettings"], locale).not.toBe(common["navigation.settings"]);
    }
  });

  it.each([
    ["en-US", "exit code"],
    ["es-ES", "código de salida"],
    ["ja-JP", "終了コード"],
    ["ko-KR", "종료 코드"],
    ["ru-RU", "код выхода"],
    ["zh-CN", "退出码"],
    ["zh-TW", "結束碼"],
  ])("names a game's exit code with one term on Home, in notifications and for Lumen in %s", (locale, term) => {
    const home = localeEntries(`./locales/${locale}/home.json`);
    const shell = localeEntries(`./locales/${locale}/shell.json`);
    for (const text of [home.crashed, home.exited, shell["notifications.game.crashed"], shell["notifications.game.exited"]]) {
      expect.soft(text).toContain(`${term} {{code}}`);
    }
    expect.soft(home.crashPrompt).toContain(term);
  });

  it("names the crash card's close control apart from a notification's in every locale", () => {
    for (const locale of SUPPORTED_LOCALES) {
      const home = localeEntries(`./locales/${locale}/home.json`);
      const common = localeEntries(`./locales/${locale}/common.json`);
      expect(home.dismissCrash, locale).toBeTruthy();
      expect(home.dismissCrash, locale).not.toBe(common["a11y.dismissNotification"]);
    }
  });

  it("adds the singular and Russian plural forms the new count copy needs", () => {
    const spanish = entriesFor("es-ES");
    for (const base of [
      "discover.alsoDeps",
      "discover.installCount",
      "downloads.activeCount",
      "downloads.attentionCount",
      "shell.tour.oobe.environment.javaFound",
    ]) {
      expect(spanish[`${base}_one`], base).toBeTruthy();
    }
    const russian = entriesFor("ru-RU");
    for (const base of [
      "discover.alsoDeps",
      "discover.installCount",
      "downloads.activeCount",
      "downloads.attentionCount",
      "downloads.historyCount",
      "shell.topbar.downloadsActive",
      "shell.topbar.downloadsAttention",
      "shell.assistant.toolCount",
      "shell.tour.oobe.environment.javaFound",
      "library.workspace.updateAvailable",
      "library.workspace.inheritanceCount",
    ]) {
      for (const suffix of ["one", "few", "many", "other"]) {
        expect(russian[`${base}_${suffix}`], `${base}_${suffix}`).toBeTruthy();
      }
    }
  });

  it.each([
    ["en-US", "can override", "preview", "saved automatically"],
    ["es-ES", "puede", "vista previa", "automáticamente"],
    ["ja-JP", "上書きできます", "プレビュー", "自動的に保存"],
    ["ko-KR", "재정의할 수", "미리", "자동으로 저장"],
    ["ru-RU", "можно переопределить", "предпросмотр", "автоматически"],
    ["zh-CN", "可以", "预览", "自动保存"],
    ["zh-TW", "可以", "預覽", "自動儲存"],
  ])("describes optional instance overrides and automatic appearance saves in %s", (locale, optional, preview, autosave) => {
    const settings = localeEntries(`./locales/${locale}/settings.json`);
    expect.soft(settings["game.foldersInLibraryScope"]).toContain(optional);
    expect.soft(settings.appearanceDescription).toContain(preview);
    expect.soft(settings.appearanceDescription).toContain(autosave);
  });

  it("formats numbers, dates, and bytes with the requested locale", () => {
    expect(formatNumber(1234567, "en-US")).toBe("1,234,567");
    expect(formatDate("2026-10-26T00:00:00Z", "en-US")).toBe("Oct 26, 2026");
    expect(formatBytes(1024, "en-US")).toBe("1 KiB");
    expect(formatBytes(1024 * 1024, "zh-CN")).toBe("1 MiB");
  });
});
