// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import type { AssistantPermission, AssistantTurnRequest, AssistantTurnResponse } from "../../src/lib/assistantTypes";
import { installLauncherFixture } from "./fixtures";

type AuroraWindow = Window & {
  __TAURI_INTERNALS__: { invoke(name: string, args?: Record<string, unknown>): Promise<unknown> };
  __appearanceFixtures: {
    emit(name: string, payload: unknown): void;
    calls: { name: string; args?: { request?: AssistantTurnRequest } }[];
  };
};

async function start(page: Page, permission: AssistantPermission, tier: "full" | "fade" | "none", hint = "fixture-world") {
  const language = tier === "fade" ? "en-US" : "zh-CN";
  await page.setViewportSize({ width: 1050, height: 720 });
  await page.emulateMedia({ reducedMotion: tier === "none" ? "reduce" : "no-preference" });
  await installLauncherFixture(page, {
    firstInstanceName: "Aurora", language, effects: tier === "fade" ? "lite" : "full",
    theme: tier === "fade" ? "light" : "dark", assistant: { model: "Aurora", baseUrl: "http://localhost:5199/v1" },
  });
  // Keep the fixture's actual wake and follow-up session validation. Only this page
  // receives the synthetic diagnosis and an approval card for a proposed change.
  await page.addInitScript(({ permission, hint, language }) => {
    const api = (window as unknown as AuroraWindow).__TAURI_INTERNALS__;
    const invoke = api.invoke;
    api.invoke = async (name, args) => {
      const result = await invoke(name, args);
      if (name === "bootstrap") (result as { config: { assistantPermission: string } }).config.assistantPermission = permission;
      if (name === "get_assistant_status") (result as { permission: string }).permission = permission;
      if (name === "assistant_wake") {
        const reply = result as AssistantTurnResponse;
        reply.repairInstanceId = hint;
        reply.reply = language === "zh-CN"
          ? "Aurora 缺少一个必需的依赖，导致游戏启动时退出。补齐这个依赖即可。"
          : "Aurora is missing a required dependency. Installing it should resolve this crash.";
        reply.traces = [{ id: "check", name: "diagnose_instance", arguments: {}, tier: "readOnly", status: "executed", summary: "{}" }];
      }
      if (name === "assistant_chat" && permission === "controlled") {
        const reply = result as AssistantTurnResponse;
        reply.handle = "aurora-approval";
        reply.pendingApprovals = [{
          id: "proposal", name: "install_modrinth_resource", arguments: {}, reason: "controlled", description: "",
          details: [{ field: "instance", value: "Aurora", unresolved: false }], unresolved: false,
        }];
      }
      return result;
    };
  }, { permission, hint, language });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 15_000 });
  await expect(page.locator(".vx-topbar__lumen")).toBeVisible();
}

async function crash(page: Page) {
  await page.evaluate(() => {
    const { emit } = (window as unknown as AuroraWindow).__appearanceFixtures;
    emit("launcher://games", [{ gameId: "aurora-game", pid: 27, versionId: "1.21.1", instanceId: "fixture-world" }]);
    emit("launcher://game-exit", { gameId: "aurora-game", pid: 27, code: 1 });
  });
  const dialog = page.getByRole("dialog", { name: "Lumen" });
  await expect(dialog.getByTestId("lumen-wake-banner")).toContainText("Aurora");
  await expect(dialog.locator(".vx-assistant-message--assistant")).toContainText("Aurora");
  await expect(dialog.getByRole("textbox")).toBeEnabled();
  return dialog;
}

async function turns(page: Page) {
  return page.evaluate(() => (window as unknown as AuroraWindow).__appearanceFixtures.calls
    .filter(({ name }) => ["assistant_wake", "assistant_chat", "resume_assistant_turn"].includes(name))
    .map(({ name, args }) => ({ name, request: args?.request })));
}

for (const tier of ["full", "fade", "none"] as const) {
  test(`Aurora offers an editable repair without running it in ${tier} motion`, async ({ page }, info) => {
    await start(page, tier === "fade" ? "fullAccess" : "controlled", tier);
    const dialog = await crash(page);
    const input = dialog.locator("textarea");
    const repair = dialog.locator(".vx-assistant-message--assistant").getByRole("button", {
      name: tier === "fade" ? "Help me fix this" : "帮我修复", exact: true,
    });
    await expect(page.locator("html")).toHaveAttribute("data-motion-tier", tier);
    await expect(repair).toBeInViewport({ ratio: 1 });
    await expect(input).toBeFocused();
    await expect(input).toHaveValue("");
    await expect(dialog).not.toContainText("fixture-world");
    const before = await turns(page);
    expect(before).toHaveLength(1);
    expect(before[0].name).toBe("assistant_wake");
    await page.screenshot({ path: info.outputPath(`Aurora-${tier}.png`), animations: "disabled" });
    await repair.click();
    await expect(input).toBeFocused();
    await expect(input).toHaveValue(tier === "fade" ? /instance that crashed/ : /刚才崩溃的实例/);
    const draft = await input.inputValue();
    expect(draft).not.toContain("fixture-world");
    await expect(repair).toBeHidden();
    expect(await turns(page)).toEqual(before);
    if (tier === "full") await page.screenshot({ path: info.outputPath("Aurora-draft.png"), animations: "disabled" });
    const edited = draft + (tier === "fade" ? " Ask first." : " 请先问我。");
    await input.fill(edited);
    await input.press("Enter");
    await expect(dialog.locator(".vx-assistant-message--user .vx-assistant-message__body").last()).toHaveText(edited);
    if (tier !== "fade") {
      await expect(dialog.getByTestId("lumen-approval")).toBeVisible();
      await expect(dialog.getByRole("button", { name: "批准并执行", exact: true })).not.toBeFocused();
    }
    await expect(repair).toBeHidden();
    expect(await turns(page)).toEqual([...before, {
      name: "assistant_chat", request: { sessionId: expect.any(String), prompt: edited, afterWake: before[0].request!.sessionId },
    }]);
  });
}

for (const scenario of ["draft", "different instance", "read only"] as const) {
  test(`Aurora withholds repair for ${scenario}`, async ({ page }) => {
    await start(page, scenario === "read only" ? "readOnly" : "controlled", "none",
      scenario === "different instance" ? "another-instance" : "fixture-world");
    if (scenario === "draft") {
      await page.locator("[data-launch-primary]").focus();
      await page.keyboard.press("Control+Shift+K");
      await page.locator(".vx-assistant-composer textarea").fill("Aurora draft");
      await page.keyboard.press("Escape");
      await expect(page.getByRole("dialog", { name: "Lumen" })).toHaveCount(0);
    }
    const dialog = await crash(page);
    const current = dialog.locator(".vx-threads__slot:not([inert])");
    if (scenario === "draft") {
      // Diagnosis goes to a separate conversation when the composer has a draft.
      const tabs = dialog.getByRole("tab");
      await expect(tabs).toHaveCount(2);
      await expect(tabs.nth(1)).toHaveAttribute("aria-selected", "true");
      await expect(current.locator("textarea")).toHaveValue("");
      await expect(current.locator(".vx-assistant-repair button")).toBeVisible();
      await tabs.first().click();
    }
    await expect(current.locator(".vx-assistant-repair button")).toHaveCount(0);
    await expect(current.locator("textarea")).toHaveValue(scenario === "draft" ? "Aurora draft" : "");
    expect(await turns(page)).toHaveLength(1);
  });
}
