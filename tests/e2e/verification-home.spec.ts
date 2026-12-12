// SPDX-License-Identifier: GPL-3.0-only
import {chromium,expect,test} from "@playwright/test";
import {writeFile} from "node:fs/promises";
import {installLauncherFixture} from "./fixtures";
const nativeTest=test.extend({context:async({baseURL},use)=>{
 const browser=await chromium.launch({channel:"chromium",args:["--use-angle=d3d11"]});
 const context=await browser.newContext({baseURL,deviceScaleFactor:1});
 try{await use(context);}finally{await context.close();await browser.close();}
}});

for (const mode of ["lite", "reduced motion", "high contrast", "forced colours", "blocked"] as const) {
 nativeTest(`Launch focus ring is fully visible in ${mode}`, async ({ page }) => {
  await page.emulateMedia({
   reducedMotion: mode === "reduced motion" ? "reduce" : undefined,
   contrast: mode === "high contrast" ? "more" : undefined,
   forcedColors: mode === "forced colours" ? "active" : undefined,
  });
  await installLauncherFixture(page, {
   theme: "light",
   effects: mode === "lite" ? "lite" : "full",
   instances: mode === "blocked" ? [{ issue: "metadataInvalid" }] : undefined,
  });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  const launch = page.locator("[data-launch-primary]");
  const capsule = page.locator(".vx-launch-console__launch-wrap");
  await expect(launch).toHaveAttribute("aria-disabled", mode === "blocked" ? "true" : "false");
  await page.locator(".vx-home__folder button").focus();
  await page.keyboard.press("Tab");
  await expect(page.locator("[data-home-account]")).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(launch).toBeFocused();
  // The focus ring belongs to the capsule wrapper in control mode; no ancestor
  // may clip any part of it. The inner transparent button keeps no ring.
  const ring = await capsule.evaluate(wrapper => {
   const style = getComputedStyle(wrapper);
   const width = parseFloat(style.outlineWidth);
   const offset = parseFloat(style.outlineOffset);
   const box = wrapper.getBoundingClientRect();
   const grow = Math.max(0, offset) + width;
   let clippedBy: string | null = null;
   for (let element = wrapper.parentElement; element && element !== document.body; element = element.parentElement) {
    const own = getComputedStyle(element);
    if (!/hidden|clip/.test(`${own.overflowX} ${own.overflowY}`)) continue;
    const bounds = element.getBoundingClientRect();
    if (box.left - grow < bounds.left || box.top - grow < bounds.top || box.right + grow > bounds.right || box.bottom + grow > bounds.bottom) {
     clippedBy = element.className || element.tagName;
     break;
    }
   }
   return { visible: wrapper.getAttribute("data-focus") === "true", style: style.outlineStyle, width, clippedBy,
     buttonOutline: getComputedStyle(document.querySelector("[data-launch-primary]")!).outlineStyle };
  });
  expect(ring.visible).toBe(true);
  expect(ring.style).toBe("solid");
  expect(ring.width).toBeGreaterThanOrEqual(2);
  expect(ring.clippedBy).toBeNull();
  expect(ring.buttonOutline).toBe("none");
 });
}
for(const theme of ["dark","light"] as const)for(const width of [1050,1440]){
 nativeTest(`verification 4 ${theme} ${width}: unavailable character is centered with secondary text`,async({page},info)=>{
  await page.setViewportSize({width,height:width===1050?720:930});
  await installLauncherFixture(page,{theme,profileFailure:true});await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro","off");
  const fallback=page.locator(".vx-character-placeholder");await expect(fallback.getByRole("button")).toBeVisible();
  await page.evaluate(()=>document.fonts.ready.then(()=>undefined));
  const data=await fallback.evaluate(element=>{
   const box=element.getBoundingClientRect(),panel=element.closest(".vx-home__character-panel")!.getBoundingClientRect();
   const feet=document.querySelector(".vx-home__feet")!.getBoundingClientRect();
   const probe=document.createElement("span");probe.style.color="var(--text-secondary)";element.append(probe);
   const secondary=getComputedStyle(probe).color;probe.remove();
   const button=element.querySelector("button")!,style=getComputedStyle(element);
   const world=document.querySelector<HTMLCanvasElement>(".world-scene canvas")!,gl=world.getContext("webgl2")!,ext=gl.getExtension("WEBGL_debug_renderer_info")!;
   return {box:box.toJSON(),panel:panel.toJSON(),feet:feet.toJSON(),deltaX:Math.abs((box.left+box.right-panel.left-panel.right)/2),
    deltaY:Math.abs((box.top+box.bottom-panel.top-panel.bottom)/2),color:style.color,statusColor:getComputedStyle(element.querySelector("strong")!).color,secondary,
    buttonHeight:button.getBoundingClientRect().height,radius:style.borderRadius,statusContainsButton:!!button.closest('[role="status"]'),
    homeParentDisplay:getComputedStyle(document.querySelector(".vx-home")!.parentElement!).display,
    homeGridRow:getComputedStyle(document.querySelector(".vx-home")!).gridRow,renderer:String(gl.getParameter(ext.UNMASKED_RENDERER_WEBGL)),dpr:devicePixelRatio};
  });
  await writeFile(info.outputPath("placeholder-geometry.json"),JSON.stringify(data,null,2));
  await page.screenshot({path:info.outputPath("profile-failure-centered.png"),scale:"css"});
  expect(data.renderer).toMatch(/D3D11|Direct3D11/);expect(data.renderer).not.toMatch(/swiftshader|software|llvmpipe/i);expect(data.dpr).toBe(1);
  expect.soft(data.deltaX).toBeLessThanOrEqual(2);expect.soft(data.deltaY).toBeLessThanOrEqual(2);
  expect.soft(data.color).toBe(data.secondary);expect.soft(data.statusColor).toBe(data.secondary);
  expect(data.buttonHeight).toBe(38);expect(data.radius).toBe("12px");expect(data.statusContainsButton).toBe(false);
 });
}

// Round 4 owner feedback: the character keeps the pre-L-03 480-wide stage and
// stands on the island-top point the world publishes (not a fixed CSS offset).
const homeAlignment = async (page: import("@playwright/test").Page) => page.evaluate(() => {
 const world=document.querySelector<HTMLElement>(".world-scene");
 const feet=document.querySelector<HTMLElement>(".vx-home__feet")!;
 const panel=document.querySelector<HTMLElement>(".vx-home__character-panel")!;
 const dock=document.querySelector<HTMLElement>("[data-home-dock]")!;
 const hotbar=document.querySelector<HTMLElement>("[data-home-hotbar]")!;
 const rect=(element:Element)=>element.getBoundingClientRect();
 const f=rect(feet), p=rect(panel), d=rect(dock), h=rect(hotbar);
 const overlaps=(a:DOMRect,b:DOMRect)=>a.left<b.right&&a.right>b.left&&a.top<b.bottom&&a.bottom>b.top;
 const x=Number(world?.dataset.worldIslandTopX), y=Number(world?.dataset.worldIslandTopY);
 return {
  publishedX:x, publishedY:y, published:Number.isFinite(x)&&Number.isFinite(y),
  feetX:f.left+f.width/2, feetBottom:f.bottom,
  panelWidth:p.width, panelHeight:p.height, panelCenterX:p.left+p.width/2,
  panelDockOverlap:overlaps(p,d), panelHotbarOverlap:overlaps(p,h),
  source:world?.dataset.worldIslandTopSource ?? "",
  viewport:{width:innerWidth,height:innerHeight},
 };
});
const waitForIslandTop = (page: import("@playwright/test").Page) => page.waitForFunction(() => {
 const world=document.querySelector<HTMLElement>(".world-scene");
 return Number.isFinite(Number(world?.dataset.worldIslandTopX)) && Number.isFinite(Number(world?.dataset.worldIslandTopY));
});

// centerX was measured (880.5 / 678.5 px) on the build where the feet follow the island's
// projected top: the camera is the base camera, so this is the old framing's horizontal place.
// The 7 px scrollbar (rc.2) narrowed the main view's stable gutter from the wider system bar,
// so the same framing now centres at 884.3 / 682.4 px.
for(const [width,height,panelWidth,panelHeight,centerX] of [[1440,930,480,428,884],[1050,720,480,310,682]] as const){
 nativeTest(`verification 4 ${width}: character feet rest on the published island top at the old framing`,async({page},info)=>{
  await page.setViewportSize({width,height});
  await installLauncherFixture(page,{theme:"dark"});await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-world-intro","off");
  await waitForIslandTop(page);
  await expect.poll(async () => (await homeAlignment(page)).source).toBe("renderer");
  const data=await homeAlignment(page);
  await writeFile(info.outputPath("character-island-alignment.json"),JSON.stringify(data,null,2));
  await page.screenshot({path:info.outputPath("character-on-island.png"),scale:"css"});
  expect(data.published).toBe(true);
  expect.soft(Math.abs(data.feetX-data.publishedX)).toBeLessThanOrEqual(3);
  expect.soft(Math.abs(data.feetBottom-data.publishedY)).toBeLessThanOrEqual(3);
  expect.soft(data.panelWidth).toBeGreaterThanOrEqual(panelWidth-2);
  expect.soft(data.panelWidth).toBeLessThanOrEqual(panelWidth+2);
  expect.soft(data.panelHeight).toBeGreaterThanOrEqual(panelHeight-2);
  expect.soft(data.panelHeight).toBeLessThanOrEqual(panelHeight+2);
  expect.soft(data.panelCenterX).toBeGreaterThanOrEqual(centerX-2);
  expect.soft(data.panelCenterX).toBeLessThanOrEqual(centerX+2);
  expect.soft(data.publishedX).toBeGreaterThan(width/2);
  expect.soft(data.panelDockOverlap).toBe(false);
  expect.soft(data.panelHotbarOverlap).toBe(false);
  expect(data.source).toBe("renderer");
 });
}
nativeTest("verification 4: the character stays on the island when the window resizes",async({page},info)=>{
 await page.setViewportSize({width:1440,height:930});
 await installLauncherFixture(page,{theme:"dark"});await page.goto("/");
 await expect(page.locator("html")).toHaveAttribute("data-world-intro","off");
 await waitForIslandTop(page);
 await expect.poll(async () => (await homeAlignment(page)).source).toBe("renderer");
 const before=await homeAlignment(page);
 await page.setViewportSize({width:1050,height:720});
 await page.waitForFunction((oldX)=>{
  const world=document.querySelector<HTMLElement>(".world-scene");
  return Number(world?.dataset.worldIslandTopX) !== oldX;
 },before.publishedX);
 const after=await homeAlignment(page);
 await writeFile(info.outputPath("character-island-resize.json"),JSON.stringify({before,after},null,2));
 await page.screenshot({path:info.outputPath("character-on-island-1050.png"),scale:"css"});
 expect(Math.abs(after.feetX-after.publishedX)).toBeLessThanOrEqual(3);
 expect(Math.abs(after.feetBottom-after.publishedY)).toBeLessThanOrEqual(3);
 expect(Math.abs(after.panelWidth-480)).toBeLessThanOrEqual(2);
 expect(Math.abs(after.panelHeight-310)).toBeLessThanOrEqual(2);
 expect(Math.abs(after.panelCenterX-682)).toBeLessThanOrEqual(2);
 expect(after.panelDockOverlap).toBe(false);
 expect(after.panelHotbarOverlap).toBe(false);
});
