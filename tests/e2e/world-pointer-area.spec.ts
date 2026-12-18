import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { openLayerPage } from "./helpers/navigation";

const SIZES = [
  { width: 1333, height: 862 },
  { width: 2560, height: 1440 },
] as const;

const PAGES = ["home", "library", "discover", "multiplayer", "downloads", "accounts", "settings"] as const;

async function gridReport(page: Page) {
  return page.evaluate(async () => {
    const mod = await import("/src/components/world/pointerTarget.ts" as string);
    const claimed = "button,a,input,select,textarea,label,canvas,summary,[data-visual-owner],[data-tauri-drag-region],[data-no-world-interaction],[contenteditable]:not([contenteditable='false']),[role='button'],[role='link'],[role='combobox'],[role='slider'],[role='switch'],[role='tab'],[role='checkbox'],[role='option'],[tabindex]:not([tabindex='-1']),[data-no-world-hover]";
    const expectedBlank = (target: Element | null) => {
      if (!target || target.closest(claimed)) return false;
      for (let element: Element | null = target; element; element = element.parentElement) {
        if (Array.from(element.childNodes).some(node => node.nodeType === Node.TEXT_NODE && Boolean(node.textContent?.trim()))) return false;
      }
      return true;
    };
    const topbar = document.querySelector(".vx-topbar")?.getBoundingClientRect();
    const top = Math.ceil((topbar?.bottom ?? 0) + 4);
    const rows = 12, columns = 20;
    const points: Array<{ x: number; y: number; blank: boolean; expected: boolean; target: string }> = [];
    for (let row = 0; row < rows; row++) {
      for (let column = 0; column < columns; column++) {
        const x = Math.round((column + .5) * innerWidth / columns);
        const y = Math.round(top + (row + .5) * (innerHeight - top) / rows);
        const target = document.elementFromPoint(x, y);
        const blank = mod.isBlankHover(target);
        const expected = expectedBlank(target);
        const className = target && typeof target.className === "string" ? target.className.split(/\s+/).filter(Boolean).slice(0, 2).join(".") : "";
        points.push({ x, y, blank, expected, target: target ? `${target.tagName.toLowerCase()}${className ? "." + className : ""}` : "none" });
      }
    }
    const giantZones: Array<{ element: string; share: number }> = [];
    for (const element of document.querySelectorAll("[data-no-world-hover]")) {
      const rect = element.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) continue;
      const share = rect.width * rect.height / (innerWidth * innerHeight);
      if (share > .2) giantZones.push({ element: typeof element.className === "string" ? element.className : element.tagName, share: Number(share.toFixed(3)) });
    }
    return {
      points,
      giantZones,
      blankRatio: points.filter(point => point.blank).length / points.length,
      mismatches: points.filter(point => point.blank !== point.expected),
    };
  });
}

async function blankAt(page: Page, x: number, y: number) {
  return page.evaluate(async ({ x, y }) => {
    const mod = await import("/src/components/world/pointerTarget.ts" as string);
    const target = document.elementFromPoint(x, y);
    return { blank: mod.isBlankHover(target), target: target ? `${target.tagName.toLowerCase()}.${typeof target.className === "string" ? target.className.split(/\s+/).slice(0, 2).join(".") : ""}` : "none" };
  }, { x, y });
}

for (const size of SIZES) {
  test(`Home empty background moves the world at ${size.width}x${size.height}`, async ({ page }) => {
    test.setTimeout(120000);
    await page.setViewportSize(size);
    await installLauncherFixture(page, { theme: "dark", effects: "full", worldScene: "horizon", worldMaterial: "lattice" });
    await page.goto("/");
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 30000 });
    await page.waitForTimeout(800);

    const report = await gridReport(page);
    expect(report.giantZones, "no Home wrapper may claim most of the page as no-hover").toEqual([]);
    expect(report.mismatches, JSON.stringify(report.mismatches.slice(0, 8))).toEqual([]);
    expect(report.blankRatio, `only ${report.blankRatio} of Home grid points are blank`).toBeGreaterThan(.65);

    const geometry = await page.evaluate(() => {
      const rect = (selector: string) => {
        const bounds = document.querySelector(selector)?.getBoundingClientRect();
        return bounds ? { left: bounds.left, top: bounds.top, right: bounds.right, bottom: bounds.bottom, width: bounds.width, height: bounds.height } : null;
      };
      return {
        stage: rect(".vx-home__stage"),
        charCol: rect(".vx-home__char-col"),
        panel: rect(".vx-home__character-panel"),
      };
    });
    expect(geometry.stage).not.toBeNull();
    expect(geometry.charCol).not.toBeNull();

    // Empty space above the dock and around the character is world background.
    const aboveStage = await blankAt(page, Math.round(geometry.stage!.left + 30), Math.round(geometry.stage!.top + 30));
    expect(aboveStage.blank, JSON.stringify(aboveStage)).toBe(true);
    const emptyColumn = await blankAt(page, Math.round(geometry.charCol!.right - 24), Math.round(geometry.charCol!.top + 24));
    expect(emptyColumn.blank, JSON.stringify(emptyColumn)).toBe(true);
    const outsideLayout = size.width > 1500
      ? await blankAt(page, 30, Math.round(size.height / 2))
      : null;
    if (outsideLayout) expect(outsideLayout.blank, JSON.stringify(outsideLayout)).toBe(true);

    // Real controls, text and the quiet character/controls zone never move the world.
    const targets = [
      page.locator("[data-launch-action]").first(),
      page.locator("[data-home-picker]"),
      page.locator("[data-home-account]"),
      page.locator("#home-instance-title"),
      page.locator(".vx-home__character-panel canvas").first(),
      page.locator(".vx-home-hotbar__slot").first(),
      page.locator('.vx-floating-nav [data-page="home"]').first(),
    ];
    for (const locator of targets) {
      const box = await locator.boundingBox();
      expect(box, "control is laid out").not.toBeNull();
      const hit = await blankAt(page, Math.round(box!.x + box!.width / 2), Math.round(box!.y + box!.height / 2));
      expect(hit.blank, `${await locator.evaluate(el => el.outerHTML.slice(0, 120))}: ${JSON.stringify(hit)}`).toBe(false);
    }
  });

  test(`other pages keep empty background interactive at ${size.width}x${size.height}`, async ({ page }) => {
    test.setTimeout(180000);
    await page.setViewportSize(size);
    await installLauncherFixture(page, { theme: "dark", effects: "full", worldScene: "horizon", worldMaterial: "lattice" });
    await page.goto("/");
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 30000 });
    for (const name of PAGES) {
      if (name === "downloads" || name === "accounts") await openLayerPage(page, name);
      else await page.locator(`.vx-floating-nav [data-page="${name}"]`).click();
      await page.waitForTimeout(450);
      const report = await gridReport(page);
      expect(report.giantZones, `${name}: giant no-hover zone`).toEqual([]);
      expect(report.mismatches, `${name}: ${JSON.stringify(report.mismatches.slice(0, 5))}`).toEqual([]);
      expect(report.blankRatio, `${name}: only ${report.blankRatio} of grid points are blank`).toBeGreaterThan(.35);
      if (name !== "home") {
        const corner = await blankAt(page, Math.round(size.width * .92), Math.round(size.height * .9));
        expect(corner.blank, `${name} lower-right background: ${JSON.stringify(corner)}`).toBe(true);
      }
    }
  });
}
