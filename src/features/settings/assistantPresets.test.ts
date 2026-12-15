import { describe, expect, it } from "vitest";
import { ASSISTANT_PRESETS, orderedPresets, serviceFor } from "./assistantPresets";

describe("orderedPresets", () => {
  it("keeps path case significant for billing routes", () => {
    expect(serviceFor("openai", "https://OPEN.BIGMODEL.CN/api/CODING/paas/v4").id).toBe("custom");
  });
  it("groups by kind of service, never by country", () => {
    expect([...new Set(ASSISTANT_PRESETS.map((item) => item.group))]).toEqual(["makers", "platform", "local"]);
  });

  it("lists the makers from China first for Chinese readers and last for everyone else", () => {
    const chinese = orderedPresets("zh-CN").map((item) => item.id);
    const english = orderedPresets("en-US").map((item) => item.id);
    expect(chinese.slice(0, 2)).toEqual(["deepseek", "dashscope"]);
    expect(english.slice(0, 2)).toEqual(["openai", "anthropic"]);
    expect(english).toContain("mistral");
    // Kinds stay together in both orders.
    for (const order of [chinese, english]) {
      const groups = order.map((id) => ASSISTANT_PRESETS.find((item) => item.id === id)!.group);
      expect(groups).toEqual([...groups].sort((a, b) => ["makers", "platform", "local"].indexOf(a) - ["makers", "platform", "local"].indexOf(b)));
    }
    expect(new Set(chinese)).toEqual(new Set(english));
  });
});
