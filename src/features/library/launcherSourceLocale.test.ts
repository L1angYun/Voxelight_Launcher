import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { createLauncherI18n } from "../../i18n";

const locales = ["en-US", "zh-CN", "zh-TW", "ja-JP", "ko-KR", "ru-RU", "es-ES"] as const;

function readLocale(locale: (typeof locales)[number], namespace: string): Record<string, unknown> {
  return JSON.parse(readFileSync(
    fileURLToPath(new URL(`../../i18n/locales/${locale}/${namespace}.json`, import.meta.url)),
    "utf8",
  ));
}

function strings(value: unknown, output: string[] = []): string[] {
  if (typeof value === "string") output.push(value);
  else if (value && typeof value === "object") {
    for (const child of Object.values(value as Record<string, unknown>)) strings(child, output);
  }
  return output;
}

describe("launcher source translations", () => {
  it("uses 實例 throughout the new zh-TW strings", () => {
    const library = readLocale("zh-TW", "library").launcherSources as Record<string, unknown>;
    expect(strings(library).some((text) => text.includes("實例"))).toBe(true);
    expect(strings(library).join("\n")).not.toContain("執行個體");
    const settings = readLocale("zh-TW", "settings") as Record<string, unknown>;
    const newSettings = [settings.game, (settings.notice as Record<string, unknown>).launcherImported];
    expect(strings(newSettings).join("\n")).not.toContain("執行個體");
    const shell = readLocale("zh-TW", "shell") as { errors: Record<string, string> };
    const launcherErrors = Object.entries(shell.errors)
      .filter(([key]) => key.startsWith("launcherSource."))
      .map(([, text]) => text)
      .join("\n");
    expect(launcherErrors).not.toContain("執行個體");
    const downloads = readLocale("zh-TW", "downloads") as { tasks: { kind: Record<string, string>; stage: Record<string, string> } };
    expect(JSON.stringify(downloads.tasks)).not.toContain("執行個體");
    expect(downloads.tasks.stage["launcher-copy"]).toContain("實例");
  });

  it("uses the established es-ES word iniciador for a launcher", () => {
    const library = readLocale("es-ES", "library").launcherSources as Record<string, unknown>;
    const text = strings(library).join("\n");
    expect(text).toContain("iniciador");
    expect(text).not.toMatch(/lanzador/i);
    const settings = readLocale("es-ES", "settings") as Record<string, unknown>;
    expect(strings([settings.game, (settings.notice as Record<string, unknown>).launcherImported]).join("\n"))
      .not.toMatch(/lanzador/i);
    const shell = readLocale("es-ES", "shell") as { errors: Record<string, string> };
    expect(Object.entries(shell.errors)
      .filter(([key]) => key.startsWith("launcherSource."))
      .map(([, text]) => text)
      .join("\n")).not.toMatch(/lanzador/i);
    const downloads = readLocale("es-ES", "downloads") as { tasks: { kind: Record<string, string>; stage: Record<string, string> } };
    expect(JSON.stringify(downloads.tasks)).not.toMatch(/lanzador/i);
    expect(downloads.tasks.kind["launcher-import"]).toContain("iniciador");
  });

  it("provides plural forms for every counted launcher-source string", () => {
    const required: Record<(typeof locales)[number], string[]> = {
      "en-US": ["_one", "_other"],
      "es-ES": ["_one", "_other"],
      "ru-RU": ["_one", "_few", "_many", "_other"],
      "zh-CN": ["_other"],
      "zh-TW": ["_other"],
      "ja-JP": ["_other"],
      "ko-KR": ["_other"],
    };
    for (const locale of locales) {
      const sources = readLocale(locale, "library").launcherSources as Record<string, string>;
      for (const key of ["versionFolders", "gameFolderExplain", "importedFiles"]) {
        for (const suffix of required[locale]) {
          expect(sources[`${key}${suffix}`], `${locale} ${key}${suffix}`).toBeTruthy();
        }
      }
    }
  });

  it("renders singular and plural import summaries", async () => {
    for (const locale of ["en-US", "es-ES", "ru-RU", "zh-CN"] as const) {
      const i18n = createLauncherI18n(locale, locale);
      await i18n.initPromise;
      const one = i18n.t("library:launcherSources.importedFiles", { count: 1, size: "2 KB" });
      const many = i18n.t("library:launcherSources.importedFiles", { count: 2, size: "2 KB" });
      expect(one, `${locale} one`).not.toBe(many);
      if (locale === "en-US") {
        expect(one).toContain("Copied 1 file");
        expect(one).not.toContain("1 files");
      }
      if (locale === "es-ES") {
        expect(one).toContain("Se copió 1 archivo");
        expect(one).not.toContain("1 archivos");
      }
    }
  });
});
