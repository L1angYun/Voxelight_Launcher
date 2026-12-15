// SPDX-License-Identifier: GPL-3.0-only
import { expect, test } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";
import { selectValue } from "./select-helpers";

test.beforeEach(async ({ page }) => {
  await installLauncherFixture(page, { language: "en-US" });
  await page.goto("/");
  await page.locator('.vx-floating-nav__item[data-page="settings"]').click();
  await page.locator(".vx-rail-nav").getByRole("button", { name: "Lumen & MCP" }).click();
});

test("creating, selecting, renaming and deleting a Lumen profile keeps each service with its model", async ({ page }) => {
  const profiles = page.getByRole("radiogroup", { name: "Profiles" });
  const original = profiles.getByRole("radio", { name: /Lumen/ });
  const service = page.getByRole("combobox", { name: "Service", exact: true });
  const address = page.getByRole("textbox", { name: "API address" });
  const model = page.getByRole("combobox", { name: "Model", exact: true });
  const remove = page.locator('[data-settings-target="assistant-profiles"]').getByRole("button", { name: "Delete", exact: true });

  // Make the original service distinct from the empty OpenAI profile created below.
  await expect(original).toBeChecked();
  await expect(remove).toBeDisabled();
  await selectValue(page, "Service", "ollama");
  await expect(original).toContainText("127.0.0.1:11434");
  await model.fill("local-chat");
  await model.press("Tab");
  await expect(original).toContainText("local-chat");

  await page.getByRole("button", { name: "New profile" }).click();
  const create = page.getByRole("dialog", { name: "New profile" });
  await create.getByRole("textbox", { name: "Name" }).fill("Work");
  await create.getByRole("button", { name: "Create" }).click();
  const work = profiles.getByRole("radio", { name: /Work/ });
  await expect(work).toContainText("No model yet");
  await expect(original).toBeChecked();
  await work.click();
  await expect(work).toBeChecked();
  await expect(service).toContainText("OpenAI");
  await expect(address).toHaveValue("https://api.openai.com/v1");
  await expect(model).toHaveValue("");

  await page.getByRole("button", { name: "Rename", exact: true }).click();
  const rename = page.getByRole("dialog", { name: "Rename profile" });
  await rename.getByRole("textbox", { name: "Name" }).fill("Remote");
  await rename.getByRole("button", { name: "Save", exact: true }).click();
  await expect(profiles.getByRole("radio", { name: /Remote/ })).toBeChecked();
  await expect(work).toHaveCount(0);

  await remove.click();
  const confirm = page.getByRole("dialog", { name: "Delete profile" });
  await expect(confirm).toContainText("Delete “Remote” and its saved API key?");
  await expect(confirm).toContainText("Lumen will use “Lumen” instead.");
  await confirm.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(confirm).toBeHidden();
  await expect(profiles.getByRole("radio")).toHaveCount(1);
  await expect(original).toBeChecked();
  await expect(service).toContainText("Ollama");
  await expect(address).toHaveValue("http://127.0.0.1:11434/v1");
  await expect(model).toHaveValue("local-chat");
  await expect(remove).toBeDisabled();
});

test("Lumen saves a thinking level and shows all four connection checks for the selected model", async ({ page }) => {
  const selected = page.getByRole("radiogroup", { name: "Profiles" }).getByRole("radio", { checked: true });
  await selectValue(page, "Service", "deepseek");
  await expect(selected).toContainText("api.deepseek.com");
  const key = page.getByLabel("Lumen API key", { exact: true });
  await key.fill("fixture-only");
  await page.getByRole("button", { name: "Save key", exact: true }).click();
  await expect(key).toHaveValue("");

  await page.getByRole("button", { name: "Show the model list" }).click();
  await page.getByRole("option", { name: /deepseek-v4-pro/ }).click();
  await expect(selected).toContainText("deepseek-v4-pro");
  await selectValue(page, "Thinking", "high");
  await expect(selected).toContainText("Thinking: High");
  await expect(page.getByRole("combobox", { name: "Thinking" })).toContainText("High");

  await page.getByRole("button", { name: "Test connection" }).click();
  const result = page.locator('[data-settings-target="assistant-test"]').getByRole("status");
  await expect(result).toContainText("deepseek-v4-pro responded");
  await expect(result.getByRole("list")).toBeVisible();
  await expect(result.getByRole("listitem")).toHaveText([
    "Reached the service",
    "Accepted the thinking setting",
    "Reasoning came back with the reply",
    "Answered after a tool result",
  ]);
});
