import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { openLayerPage } from "./helpers/navigation";

const device = {
  sessionId: "device-e2e-fixture",
  userCode: "E2E-CODE",
  verificationUri: "https://microsoft.com/devicelogin",
  expiresIn: 30,
  interval: 5,
  message: "Synthetic authorization",
};

function internals(page: Page) {
  return page.evaluate(() => (window as unknown as {
    __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] };
  }).__appearanceFixtures.calls);
}

function mockAccountCommands(page: Page) {
  return page.addInitScript((device) => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown>;
      };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = async (name, args) => {
      const record = (result: unknown) => {
        (window as unknown as {
          __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] };
        }).__appearanceFixtures.calls.push({ name, args });
        return result;
      };
      if (name === "begin_microsoft_login") return record(device);
      if (name === "cancel_auth_login" || name === "add_offline_account" || name === "select_authlib_profile") return record(null);
      if (name === "poll_microsoft_login") return record({ status: "pending", retryAfterSeconds: 5, account: null });
      if (name === "login_authlib") return record({
        status: "selectProfile",
        sessionId: "authlib-e2e",
        profiles: [{ id: "profile-one", name: "First" }, { id: "profile-two", name: "Second" }],
        account: null,
      });
      if (name === "choose_launcher_path" && args?.purpose === "skin") return record(["E:\\SyntheticFixture\\skin.png"]);
      if (["upload_account_skin", "reset_account_skin", "select_account_cape"].includes(name)) {
        const profile = await original("get_player_profile", { accountId: "fixture-classic" });
        return record(profile);
      }
      return original(name, args);
    };
  }, device);
}

async function openAccounts(page: Page) {
  await page.goto("/?next-ui");
  // Players is a layer page opened from the account chip in the bar. L-02 made
  // the chip a popover opener, so the page shortcut is the stable page entry.
  await openLayerPage(page, "accounts");
  await expect(page.getByRole("heading", { name: "角色", exact: true })).toBeVisible();
}

test("workshop stage is 560 at 1440 and 336 at 1050 with the foot in view and one solid primary per mode", async ({ page }) => {
  await installLauncherFixture(page);
  await page.setViewportSize({ width: 1440, height: 930 });
  await openAccounts(page);
  const stage = page.locator(".vx-appearance-preview");
  const foot = page.locator(".vx-appearance-preview__foot");
  const lighting = page.locator(".vx-appearance-lighting");
  await expect(stage).toHaveCSS("width", "560px");
  await expect(stage).toHaveCSS("height", "560px");
  expect(await foot.evaluate((element) => element.getBoundingClientRect().bottom)).toBeLessThanOrEqual(930);
  expect(await lighting.evaluate((element) => element.getBoundingClientRect().bottom)).toBeLessThanOrEqual(930);
  await expect(page.locator(".vx-accounts-workspace .vx-button--primary")).toHaveCount(1);
  await expect(page.getByRole("button", { name: "上传皮肤", exact: true })).toHaveClass(/vx-button--primary/);
  await expect(page.locator(".vx-accounts-main").getByText("CyanFixture", { exact: true })).toHaveCount(1);
  await expect(page.locator(".vx-skin-pedestal")).toHaveAttribute("data-rotating", "true");

  const tools = page.locator(".vx-appearance-stage-tools");
  await expect(tools).toBeVisible();
  const rotate = page.getByRole("button", { name: "自动旋转", exact: true });
  await expect(rotate).toHaveAttribute("aria-pressed", "true");
  await rotate.click();
  await expect(rotate).toHaveAttribute("aria-pressed", "false");
  await expect(rotate).toHaveClass(/vx-button/);

  await page.getByRole("button", { name: "本地预览", exact: true }).click();
  await expect(page.locator(".vx-accounts-workspace .vx-button--primary")).toHaveCount(1);
  await expect(page.getByRole("button", { name: "导入 PNG", exact: true }).first()).toHaveClass(/vx-button--primary/);
  await expect(tools).toBeVisible();

  await page.setViewportSize({ width: 1050, height: 720 });
  await expect(stage).toHaveCSS("width", "336px");
  await expect(stage).toHaveCSS("height", "336px");
  expect(await foot.evaluate((element) => element.getBoundingClientRect().bottom)).toBeLessThanOrEqual(720);
  expect(await lighting.evaluate((element) => element.getBoundingClientRect().bottom)).toBeLessThanOrEqual(720);
  const pedestal = await page.locator(".vx-skin-pedestal__svg").boundingBox();
  expect(Math.abs((pedestal?.width ?? 0) - 180)).toBeLessThanOrEqual(2);
});

test("the empty workshop keeps exactly one solid primary and a neutral stage", async ({ page }) => {
  await installLauncherFixture(page, { noAccount: true });
  await openAccounts(page);
  await expect(page.locator(".vx-accounts-workspace .vx-button--primary")).toHaveCount(1);
  const primary = page.locator(".vx-accounts-workspace .vx-button--primary");
  await expect(primary).toHaveText("添加账号");
  await expect(page.locator(".vx-accounts-main")).toContainText("未选择账号");
  await expect(page.locator(".vx-accounts-main")).toContainText("无需登录即可在本地预览皮肤。");
  await expect(page.locator(".vx-accounts-main .vx-accounts-mode")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "导入 PNG", exact: true }).first()).toHaveClass(/vx-button--secondary/);
});

test("Lite keeps the pedestal visible but static and freezes the character", async ({ page }) => {
  await installLauncherFixture(page, { effects: "lite" });
  await openAccounts(page);
  await expect(page.locator(".vx-skin-pedestal")).toBeVisible();
  await expect(page.locator(".vx-skin-pedestal")).toHaveAttribute("data-rotating", "false");
  await expect(page.locator(".vx-appearance-preview .vx-character-canvas")).toHaveAttribute("data-character-frozen", "true", { timeout: 10000 });
  await expect(page.getByRole("button", { name: "自动旋转", exact: true })).toBeDisabled();
  await expect(page.getByRole("button", { name: "重置视角", exact: true })).toBeDisabled();
});

test("high contrast keeps a single 1 px pedestal ellipse", async ({ page }) => {
  await page.emulateMedia({ contrast: "more" });
  await installLauncherFixture(page);
  await openAccounts(page);
  await expect(page.locator("html")).toHaveAttribute("data-high-contrast", "true");
  const pedestal = page.locator(".vx-skin-pedestal");
  await expect(pedestal).toBeVisible();
  const state = await pedestal.evaluate((element) => {
    const ring = element.querySelector<SVGElement>(".vx-skin-pedestal__ring")!;
    const glow = element.querySelector<SVGElement>(".vx-skin-pedestal__glow")!;
    const dots = element.querySelector<SVGElement>(".vx-skin-pedestal__dots")!;
    const style = getComputedStyle(ring);
    return { strokeWidth: style.strokeWidth, opacity: style.opacity, display: style.display,
      glow: getComputedStyle(glow).display, dots: getComputedStyle(dots).display };
  });
  expect(Number.parseFloat(state.strokeWidth)).toBe(1);
  expect(state.opacity).toBe("1");
  expect(state.display).not.toBe("none");
  expect(state.glow).toBe("none");
  expect(state.dots).toBe("none");
});

test("profile loading never claims the account has no capes", async ({ page }) => {
  await installLauncherFixture(page, { profileDelay: 6000 });
  await openAccounts(page);
  await expect(page.getByText("正在读取外观…", { exact: true })).toBeVisible();
  await expect(page.getByText("此账号没有可用披风。", { exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "上传皮肤", exact: true })).toBeDisabled();
  await expect(page.locator(".vx-cape-field")).toHaveAttribute("disabled", "");
});

test("every login action stays in the dialog footer", async ({ page }) => {
  await installLauncherFixture(page);
  await mockAccountCommands(page);
  await openAccounts(page);
  await page.getByRole("button", { name: "添加账号", exact: true }).click();
  const dialog = page.locator(".vx-login-dialog[open]");
  await expect(dialog.locator(".vx-dialog__footer .vx-button--primary")).toBeVisible();
  await expect(dialog.locator(".vx-dialog__body .vx-button--primary")).toHaveCount(0);

  await dialog.getByRole("tab", { name: "离线账号", exact: true }).click();
  await expect(dialog.locator(".vx-dialog__footer .vx-button--primary")).toHaveText("添加离线账号");
  await expect(dialog.locator(".vx-dialog__body .vx-button--primary")).toHaveCount(0);

  await dialog.getByRole("tab", { name: "外置登录", exact: true }).click();
  await expect(dialog.locator(".vx-dialog__footer .vx-button--primary")).toHaveText("使用外置登录");
  await expect(dialog.locator(".vx-dialog__body .vx-button--primary")).toHaveCount(0);

  await dialog.getByRole("tab", { name: "Microsoft", exact: true }).click();
  await dialog.getByRole("textbox", { name: "本项目的 Microsoft Client ID" }).fill("fixture-client-id");
  await dialog.getByRole("button", { name: "使用 Microsoft 登录", exact: true }).click();
  await expect(dialog.locator(".vx-dialog__footer .vx-button--primary")).toHaveText("打开 Microsoft 授权页面");
});

test("offline creation and account selection keep the existing IPC flow", async ({ page }) => {
  await installLauncherFixture(page);
  await mockAccountCommands(page);
  await openAccounts(page);
  // LAYOUT-beta5 §3.7 "Accounts rail" (line 346): account rows are RailList
  // listbox options; scope to the Players page shell, not the whole document.
  const accountsPage = page.locator(".vx-accounts-page");
  await accountsPage.getByRole("option", { name: "选择 AmberFixture", exact: true }).click();
  await page.getByRole("button", { name: "添加账号", exact: true }).click();
  await page.getByRole("tab", { name: "离线账号", exact: true }).click();
  await page.getByRole("textbox", { name: "角色名称", exact: true }).fill("Fixture_Player");
  await page.getByRole("button", { name: "添加离线账号", exact: true }).click();
  const calls = await internals(page);
  expect(calls.some((call) => call.name === "select_account" && call.args?.accountId === "fixture-slim")).toBe(true);
  expect(calls.some((call) => call.name === "add_offline_account" && call.args?.username === "Fixture_Player")).toBe(true);
});

/** Records each element's height on every animation frame, in real time, while `act` runs and `ms` pass. */
async function heightsThrough(page: Page, selectors: Record<string, string>, ms: number, act: () => Promise<void>) {
  await page.evaluate((selectors) => {
    const host = window as unknown as { __heights: Record<string, number[]>; __sampling: boolean };
    host.__heights = Object.fromEntries(Object.keys(selectors).map(key => [key, []]));
    host.__sampling = true;
    const sample = () => {
      if (!host.__sampling) return;
      for (const [key, selector] of Object.entries(selectors)) {
        host.__heights[key].push(document.querySelector(selector)?.getBoundingClientRect().height ?? -1);
      }
      requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);
  }, selectors);
  await act();
  await page.waitForTimeout(ms);
  return page.evaluate(() => {
    const host = window as unknown as { __heights: Record<string, number[]>; __sampling: boolean };
    host.__sampling = false;
    return host.__heights;
  });
}

/** A box that glides passes through heights between where it was and where it ends, on its way there. */
function expectGlide(heights: number[], label: string) {
  const start = heights[0], end = heights[heights.length - 1];
  const low = Math.min(start, end), high = Math.max(start, end);
  const between = heights.filter(value => value > low + 1 && value < high - 1);
  const rounded = heights.map(value => Math.round(value));
  expect.soft(high - low, `${label} changes size: ${rounded.join(" ")}`).toBeGreaterThan(20);
  expect.soft(between.length, `${label} passes through sizes on its way: ${rounded.join(" ")}`).toBeGreaterThanOrEqual(2);
  for (const [index, value] of heights.entries()) {
    if (index) expect.soft(Math.sign(end - start) * (value - heights[index - 1]), `${label} never turns back: ${rounded.join(" ")}`).toBeGreaterThan(-1);
  }
}

test("the login dialog and its error grow over several frames in real time instead of jumping", async ({ page }) => {
  await installLauncherFixture(page);
  await mockAccountCommands(page);
  await page.addInitScript(() => {
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> } }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = (name, args) => name === "add_offline_account"
      ? Promise.reject({ code: "auth.offlineAccountExists" })
      : original(name, args);
  });
  await openAccounts(page);
  await page.getByRole("button", { name: "添加账号", exact: true }).click();
  const dialog = page.locator(".vx-login-dialog[open]");
  const body = ".vx-login-dialog[open] .vx-dialog__body";
  await dialog.getByRole("tab", { name: "离线账号", exact: true }).click();
  await page.waitForTimeout(600);

  // Another method with more fields: the dialog's body glides to it.
  const methods = await heightsThrough(page, { body }, 700,
    () => dialog.getByRole("tab", { name: "外置登录", exact: true }).click());
  expectGlide(methods.body, "dialog body");

  await dialog.getByRole("tab", { name: "离线账号", exact: true }).click();
  await dialog.getByRole("textbox", { name: "角色名称", exact: true }).fill("Steve");
  await page.waitForTimeout(600);
  // The error's place in the dialog, before it opens.
  await page.evaluate(() => document.querySelector(".vx-login-dialog[open] .vx-dialog__flow > .vx-collapse")?.setAttribute("data-sampled", ""));
  const error = await heightsThrough(page, { body, error: ".vx-login-dialog[open] [data-sampled]" }, 700,
    () => dialog.getByRole("button", { name: "添加离线账号", exact: true }).click());
  await expect(dialog.locator("[data-sampled] .vx-account-login__error")).toHaveText(/此离线账号已存在/);
  expectGlide(error.error, "error");
  expectGlide(error.body, "dialog body around the error");
});

test("Microsoft device authorization can be cancelled without a successful account", async ({ page }) => {
  await installLauncherFixture(page);
  await mockAccountCommands(page);
  await openAccounts(page);
  await page.getByRole("button", { name: "添加账号", exact: true }).click();
  await page.getByRole("textbox", { name: "本项目的 Microsoft Client ID" }).fill("fixture-client-id");
  await page.getByRole("button", { name: "使用 Microsoft 登录", exact: true }).click();
  await expect(page.getByText("E2E-CODE", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "取消此次授权", exact: true }).click();
  const calls = await internals(page);
  expect(calls.some((call) => call.name === "cancel_auth_login" && call.args?.sessionId === device.sessionId)).toBe(true);
  expect(calls.some((call) => call.name === "poll_microsoft_login")).toBe(false);
});

test("Authlib profile selection uses the returned session and clears the password form", async ({ page }) => {
  await installLauncherFixture(page);
  await mockAccountCommands(page);
  await openAccounts(page);
  await page.getByRole("button", { name: "添加账号", exact: true }).click();
  await page.getByRole("tab", { name: "外置登录", exact: true }).click();
  await page.getByRole("textbox", { name: "外置登录服务 API 地址" }).fill("https://auth.example.invalid/api/");
  await page.getByRole("textbox", { name: "用户名或邮箱" }).fill("fixture-user");
  await page.getByLabel("密码", { exact: true }).fill("fixture-password");
  await page.getByRole("button", { name: "使用外置登录", exact: true }).click();
  await expect(page.getByRole("textbox", { name: "密码", exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: /Second/ }).click();
  const calls = await internals(page);
  expect(calls.some((call) => call.name === "select_authlib_profile" && call.args?.sessionId === "authlib-e2e" && call.args?.profileId === "profile-two")).toBe(true);
});

test("online skin, reset and cape changes happen only after explicit actions", async ({ page }) => {
  await installLauncherFixture(page);
  await mockAccountCommands(page);
  await openAccounts(page);
  await expect(page.locator(".vx-character-canvas")).toHaveAttribute("data-character-state", "ready");
  let calls = await internals(page);
  expect(calls.some((call) => call.name === "upload_account_skin")).toBe(false);
  await page.getByRole("button", { name: "上传皮肤", exact: true }).click();
  await expect(page.getByText("Microsoft 账号的皮肤已更新。", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "恢复默认皮肤", exact: true }).click();
  // The reset reports its status while the wardrobe is still disabled and
  // re-enables it only after the reload; wait for both before the next change.
  await expect(page.getByText("Microsoft 账号已恢复默认皮肤。", { exact: true })).toBeVisible();
  const capeField = page.locator(".vx-accounts-page .vx-cape-field");
  await expect(capeField).not.toHaveAttribute("disabled", "");
  // LAYOUT-beta5 §3.7 "Controls" (line 351): the cape grid is a row of
  // 72×96 pressable tiles around a visually hidden radio. Press the tile
  // label (the visible control), not the clipped 1 px input inside it.
  const noCape = capeField.getByRole("radio", { name: "无", exact: true });
  await noCape.locator("..").click();
  await expect(page.getByText("披风已隐藏。", { exact: true })).toBeVisible();
  calls = await internals(page);
  expect(calls.some((call) => call.name === "choose_launcher_path" && call.args?.purpose === "skin")).toBe(true);
  expect(calls.some((call) => call.name === "upload_account_skin" && call.args?.path === "E:\\SyntheticFixture\\skin.png" && call.args?.model === "slim")).toBe(true);
  expect(calls.some((call) => call.name === "reset_account_skin" && call.args?.accountId === "fixture-classic")).toBe(true);
  expect(calls.some((call) => call.name === "select_account_cape" && call.args?.capeId === null)).toBe(true);
});

test("profile failure has a retry state and never renders a default as the account", async ({ page }) => {
  await installLauncherFixture(page, { profileFailure: true });
  await page.addInitScript(() => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = internals.invoke;
    internals.invoke = async (name, args) => {
      if (name === "get_player_profile") {
        (window as unknown as {
          __appearanceFixtures: { calls: { name: string; args?: Record<string, unknown> }[] };
        }).__appearanceFixtures.calls.push({ name, args });
        throw { code: "auth.profileUnavailable", detail: "Synthetic profile failure" };
      }
      return original(name, args);
    };
  });
  await openAccounts(page);
  await expect(page.getByText("暂时无法读取此账号的外观，请检查会话后重试。", { exact: true })).toBeVisible();
  await expect(page.locator(".vx-character-canvas")).toHaveCount(0);
  await page.getByRole("button", { name: "重试账号外观", exact: true }).click();
  const calls = await internals(page);
  expect(calls.filter((call) => call.name === "get_player_profile").length).toBeGreaterThanOrEqual(2);
});

test("empty profiles expose no fake skin or cape", async ({ page }) => {
  await installLauncherFixture(page, { emptyProfile: true });
  await openAccounts(page);
  await expect(page.getByText("尚未取得当前账号的皮肤", { exact: true })).toBeVisible();
  await expect(page.getByText("此账号没有可用披风。", { exact: true })).toBeVisible();
  await expect(page.locator(".vx-character-canvas")).toHaveCount(0);
});

test("local URL preview renders without calling an online-account mutation", async ({ page }) => {
  await installLauncherFixture(page);
  await mockAccountCommands(page);
  await openAccounts(page);
  const skin = await page.evaluate(() => (window as unknown as {
    __appearanceFixtures: { skins: Record<string, string> };
  }).__appearanceFixtures.skins.classic);
  await page.route("https://example.invalid/skin.png", async (route) => {
    await route.fulfill({ contentType: "image/png", body: Buffer.from(skin.split(",")[1], "base64") });
  });
  await page.getByRole("button", { name: "本地预览", exact: true }).click();
  await page.getByRole("textbox", { name: "在线皮肤 URL", exact: true }).fill("https://example.invalid/skin.png");
  await page.getByRole("button", { name: "加载网址", exact: true }).click();
  await expect(page.locator(".vx-character-canvas")).toHaveAttribute("data-character-state", "ready");
  await expect(page.getByText("仅用于本地预览，不会修改账号外观。", { exact: true })).toBeVisible();
  const calls = await internals(page);
  expect(calls.some((call) => call.name === "upload_account_skin")).toBe(false);
});
