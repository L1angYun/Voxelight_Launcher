import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = join(dirname(fileURLToPath(import.meta.url)), "../../..");
const tools = readFileSync(join(root, "src-tauri/src/assistant/tools.rs"), "utf8");
const locales = ["en-US", "zh-CN", "zh-TW", "ja-JP", "ko-KR", "ru-RU", "es-ES"];

describe("Lumen tool descriptions", () => {
  it("describe every tool that asks for approval, in every language", () => {
    const controlled = [...tools.matchAll(/name: "([a-z_]+)",\s*description: "(?:[^"\\]|\\.)*",\s*tier: ToolTier::Controlled/g)].map((match) => match[1]);
    expect(controlled).toContain("update_instance_resource");
    for (const locale of locales) {
      const shell = JSON.parse(readFileSync(join(root, `src/i18n/locales/${locale}/shell.json`), "utf8"));
      const described = Object.keys(shell.assistant.toolDescriptions);
      expect(controlled.filter((name) => !described.includes(name)), locale).toEqual([]);
    }
  });
});
