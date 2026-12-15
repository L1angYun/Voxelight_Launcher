import { expect, test } from "@playwright/test";
import { fixtureInstanceIcon, installLauncherFixture } from "./fixtures";

test("Home shows a pack icon in the picker and the hotbar with a loader tile for a broken image", async ({ page }) => {
  const iconPath = "C:\\SyntheticFixture\\modpack\\icon.png";
  const damagedIconPath = "C:\\SyntheticFixture\\quilt-pack\\icon.png";
  const damagedImage = "data:image/png;base64,YnJva2Vu";
  await page.addInitScript(src => {
    document.addEventListener("error", event => {
      if (event.target instanceof HTMLImageElement && event.target.getAttribute("src") === src) {
        document.documentElement.setAttribute("data-fixture-icon-error", "true");
      }
    }, true);
  }, damagedImage);
  await installLauncherFixture(page, {
    language: "en-US",
    instances: [
      { id: "survival", name: "Survival", loader: "vanilla" },
      { id: "modpack", name: "My Modpack", loader: "fabric", iconPath },
      { id: "quilt-pack", name: "Quilt Pack", loader: "quilt", iconPath: damagedIconPath },
    ],
    instanceIcons: { [iconPath]: fixtureInstanceIcon, [damagedIconPath]: damagedImage },
  });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");

  const picker = page.locator("[data-home-picker]");
  await expect(picker.locator('.vx-instance-icon-tile[data-family="vanilla"]')).toBeVisible();
  await expect(page.locator("[data-home-hotbar]")).toBeVisible();
  const packSlot = page.locator('[data-home-hotbar] [data-instance-id="modpack"]');
  await expect(packSlot).toHaveAttribute("aria-label", /^My Modpack/);
  const packImage = packSlot.locator(".vx-instance-icon-image");
  await expect(packImage).toHaveAttribute("src", fixtureInstanceIcon);
  await expect(packImage).toHaveJSProperty("naturalWidth", 1);
  await expect(page.locator("html")).toHaveAttribute("data-fixture-icon-error", "true");
  await expect(page.locator('[data-home-hotbar] [data-instance-id="quilt-pack"] .vx-instance-icon-tile[data-family="quilt"]')).toBeVisible();

  await picker.click();
  const dialog = page.getByRole("dialog", { name: "Switch instance", exact: true });
  await expect(dialog).toBeVisible();
  const options = dialog.getByRole("listbox");
  const packOption = options.getByRole("option", { name: /^My Modpack/ });
  const optionImage = packOption.locator(".vx-instance-icon-image");
  await expect(optionImage).toHaveJSProperty("naturalWidth", 1);
  await expect(optionImage).toHaveCSS("width", "24px");
  await expect(optionImage).toHaveCSS("height", "24px");
  await expect(options.getByRole("option", { name: /^Quilt Pack/ }).locator('.vx-instance-icon-tile[data-family="quilt"]')).toBeVisible();

  await packOption.click();
  await expect(picker).toHaveAttribute("aria-label", /^My Modpack,/);
  await expect(picker.locator(".vx-instance-icon-image")).toHaveAttribute("src", fixtureInstanceIcon);
  await expect(picker.locator(".vx-instance-icon-image")).toHaveJSProperty("naturalWidth", 1);
});

test("An instance without its own icon shows the picture its folder holds, in its own outline", async ({ page }) => {
  const [square, round] = await page.evaluate(() => [0, 48].map(radius => {
    const canvas = Object.assign(document.createElement("canvas"), { width: 96, height: 96 }), context = canvas.getContext("2d")!;
    context.fillStyle = "#c8b48c";
    context.beginPath();
    context.roundRect(0, 0, 96, 96, radius);
    context.fill();
    return canvas.toDataURL("image/webp");
  }));
  await installLauncherFixture(page, {
    language: "en-US",
    instances: [
      { id: "square", name: "Square", loader: "fabric", kind: "version", versionId: "Square" },
      { id: "round", name: "Round", loader: "fabric", kind: "version", versionId: "Round" },
      { id: "plain", name: "Plain", loader: "fabric", kind: "version", versionId: "Plain" },
    ],
    instanceIcons: { "folder:square": square, "folder:round": round },
  });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  const icon = (id: string) => page.locator(`[data-home-hotbar] [data-instance-id="${id}"] .vx-instance-icon`);
  const outline = (id: string) => icon(id).evaluate(element => getComputedStyle(element, "::after").content);
  for (const id of ["square", "round"]) {
    await expect(icon(id).locator(".vx-instance-icon-image")).toHaveJSProperty("naturalWidth", 96);
    // The loader's tile has faded out and is gone.
    await expect(icon(id).locator(".vx-instance-icon-tile")).toHaveCount(0);
    await expect(icon(id).locator(".vx-instance-icon-image")).toHaveCSS("image-rendering", "auto");
  }
  expect(await outline("square")).toBe('""');
  expect(await outline("round")).toBe("none");
  await expect(icon("plain").locator('.vx-instance-icon-tile[data-family="fabric"]')).toBeVisible();
});
