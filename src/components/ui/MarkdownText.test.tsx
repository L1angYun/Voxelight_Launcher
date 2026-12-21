// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { openUrl } from "@tauri-apps/plugin-opener";
import { MarkdownText } from "./MarkdownText";

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(async () => {}) }));

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  vi.mocked(openUrl).mockReset();
  vi.mocked(openUrl).mockResolvedValue(undefined);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

async function render(text: string, headingLevel?: 1 | 2 | 3 | 4 | 5 | 6, lineBreaks?: boolean) {
  await act(async () => root.render(createElement(MarkdownText, { text, headingLevel, lineBreaks })));
}

describe("MarkdownText", () => {
  it("previews an unfinished bold span only at the live edge and keeps final text literal", async () => {
    const text = "Aurora **earlier\n\n- **now";
    await act(async () => root.render(createElement(MarkdownText, { text, streaming: true })));
    expect(container.querySelector("p")?.textContent).toBe("Aurora **earlier");
    expect(container.querySelector("li strong")?.textContent).toBe("now");
    await render(text);
    expect(container.querySelector("li")?.textContent).toBe("**now");
    expect(container.querySelector("strong")).toBeNull();
  });

  it("renders headings one level below the host and keeps seven hashes as text", async () => {
    await render("# Major\n\nIntro paragraph.\n\n## Minor\n\n### Patch\n\n####### Literal", 3);
    expect(container.querySelector("h4")?.textContent).toBe("Major");
    expect(container.querySelector("h5")?.textContent).toBe("Minor");
    expect(container.querySelector("h6")?.textContent).toBe("Patch");
    expect(container.querySelector("h3")).toBeNull();
    expect(container.textContent).toContain("####### Literal");
    expect(container.querySelector("p")?.textContent).toBe("Intro paragraph.");
  });

  it("starts a release body's own ### and #### headings one level below the host", async () => {
    // GitHub release bodies cut from CHANGELOG.md start at ### and use #### inside.
    await render("### Summary\n\n- One\n\n#### Added\n\n- Two\n\n#### Changed\n\n- Three", 2);
    expect(container.querySelector("h3")?.textContent).toBe("Summary");
    expect([...container.querySelectorAll("h4")].map((node) => node.textContent)).toEqual(["Added", "Changed"]);
    expect(container.textContent).not.toContain("#");
  });

  it("renders paragraphs, unordered lists, and one level of nesting by indentation", async () => {
    await render("First line\nand its continuation.\n\n- One\n- Two\n  - Nested\n* Three");
    const paragraphs = [...container.querySelectorAll("p")];
    expect(paragraphs[0]?.textContent).toBe("First line and its continuation.");
    const lists = [...container.querySelectorAll("ul")];
    expect(lists).toHaveLength(2);
    const topLevel = lists[0];
    expect([...topLevel.children].map((item) => item.firstChild?.textContent)).toEqual(["One", "Two", "Three"]);
    const second = topLevel.children[1] as HTMLElement;
    expect(second.querySelector("ul li")?.textContent).toBe("Nested");
    expect(topLevel.children[2]?.querySelector("ul")).toBeNull();
  });

  it("renders blockquotes as calm quoted paragraphs", async () => {
    await render("> First quoted line\n> continues here.\n>\n> Second paragraph.");
    const quote = container.querySelector("blockquote");
    expect(quote).not.toBeNull();
    expect([...quote!.querySelectorAll("p")].map((paragraph) => paragraph.textContent)).toEqual([
      "First quoted line continues here.",
      "Second paragraph.",
    ]);
    expect(container.querySelectorAll("blockquote")).toHaveLength(1);
  });

  it("renders bold, inline code, and links that open through the desktop opener", async () => {
    await render("A **bold** word, `inline code`, and a [release](https://example.com/notes).");
    expect(container.querySelector("strong")?.textContent).toBe("bold");
    expect(container.querySelector("code")?.textContent).toBe("inline code");
    const link = container.querySelector<HTMLAnchorElement>("a")!;
    expect(link.getAttribute("href")).toBe("https://example.com/notes");
    expect(link.textContent).toBe("release");

    const event = new MouseEvent("click", { bubbles: true, cancelable: true });
    await act(async () => {
      link.dispatchEvent(event);
    });
    expect(event.defaultPrevented).toBe(true);
    expect(openUrl).toHaveBeenCalledWith("https://example.com/notes");
  });

  it("ends a quoted line at an embedded Unicode separator instead of stalling on it", async () => {
    await render("> before\u2028after\n> next\u2029\n\nPlain\u2028text");
    expect([...container.querySelectorAll("blockquote p")].map((node) => node.textContent)).toEqual(["before", "next"]);
    expect([...container.querySelectorAll(".vx-markdown > p")].map((node) => node.textContent)).toContain("Plain text");
  });

  it("writes out an address the desktop opener refuses", async () => {
    vi.mocked(openUrl).mockRejectedValue(new Error("not allowed"));
    await render("See [the page](https://example.com/notes).");
    expect(container.querySelector("[role=status]")?.textContent).toBe("");
    await act(async () => container.querySelector("a")!.click());
    expect(container.querySelector("[role=status]")?.textContent).toContain("https://example.com/notes");
  });

  it("accepts http as well as https links", async () => {
    await render("[plain](http://example.com/page)");
    expect(container.querySelector("a")?.getAttribute("href")).toBe("http://example.com/page");
  });

  it("shows an unsafe link as literal text and creates no anchor", async () => {
    await render("[run](javascript:alert(1)) and [file](file:///C:/secret) and [local](/notes)");
    expect(container.querySelector("a")).toBeNull();
    expect(container.textContent).toContain("[run](javascript:alert(1))");
    expect(container.textContent).toContain("[file](file:///C:/secret)");
    expect(container.textContent).toContain("[local](/notes)");
  });

  it("never turns raw HTML into elements", async () => {
    await render('<script>alert("x")</script><img src=x onerror="alert(1)"><b>not bold</b> and **safe**');
    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("b")).toBeNull();
    expect(container.innerHTML).not.toContain("<script");
    expect(container.innerHTML).not.toContain("<img");
    expect(container.textContent).toContain('<script>alert("x")</script>');
    expect(container.textContent).toContain('<img src=x onerror="alert(1)">');
    expect(container.querySelector("strong")?.textContent).toBe("safe");
  });

  // Chat replies from a language model use more of Markdown than release notes do.
  it("renders a pipe table with its header, column alignment and inline spans", async () => {
    await render([
      "已安装 **17 个版本**：",
      "",
      "| 版本 / 实例 | 加载器 | Java 要求 |",
      "|---|:---:|--:|",
      "| 元素觉醒1.4.6 | **Forge** 47.4.22 | 17 |",
      "| a \\| b | Fabric 0.13.3 |",
    ].join("\n"));
    expect(container.querySelector("p strong")?.textContent).toBe("17 个版本");
    const table = container.querySelector("table")!;
    expect([...table.querySelectorAll("thead th")].map((cell) => cell.textContent)).toEqual(["版本 / 实例", "加载器", "Java 要求"]);
    const rows = [...table.querySelectorAll("tbody tr")].map((row) => [...row.children].map((cell) => cell.textContent));
    expect(rows).toEqual([["元素觉醒1.4.6", "Forge 47.4.22", "17"], ["a | b", "Fabric 0.13.3", ""]]);
    expect(table.querySelector("tbody strong")?.textContent).toBe("Forge");
    const aligns = [...table.querySelectorAll("thead th")].map((cell) => (cell as HTMLElement).style.textAlign);
    expect(aligns).toEqual(["", "center", "right"]);
    expect(container.textContent).not.toContain("---");
    // A wide table scrolls inside its own frame, which the keyboard can reach.
    expect(table.parentElement?.getAttribute("tabindex")).toBe("0");
  });

  it("renders numbered lists with their start number, nested items and continued lines", async () => {
    await render("1. **Step one**\n   says why.\n2) Two\n   - Nested\n\n3. Three");
    const lists = [...container.querySelectorAll(".vx-markdown > ol")];
    expect(lists).toHaveLength(2);
    expect([...lists[0].children].map((item) => item.firstChild?.textContent)).toEqual(["Step one", "Two"]);
    expect(lists[0].children[0].textContent).toContain("says why.");
    expect(lists[0].children[1].querySelector("ul li")?.textContent).toBe("Nested");
    expect(lists[1].getAttribute("start")).toBe("3");
    expect(container.textContent).not.toMatch(/\d[.)] /);
  });

  it("keeps a fenced code block verbatim, closed or still arriving", async () => {
    await render("```log\nat net.minecraft **x**\n  indented | pipe\n```\nAfter\n\n```\nstill streaming");
    const blocks = [...container.querySelectorAll("pre > code")];
    expect(blocks.map((block) => block.textContent)).toEqual(["at net.minecraft **x**\n  indented | pipe", "still streaming"]);
    expect(container.querySelector("pre strong")).toBeNull();
    expect(container.querySelector("p")?.textContent).toBe("After");
  });

  it("renders a divider and single-star emphasis without touching sums or snake_case", async () => {
    await render("Before\n\n---\n\n*soft* stays, 2 * 3 * 4 and snake_case_name too");
    expect(container.querySelector("hr")).not.toBeNull();
    expect(container.querySelector("em")?.textContent).toBe("soft");
    expect(container.textContent).toContain("2 * 3 * 4");
    expect(container.textContent).toContain("snake_case_name");
  });

  it("nests emphasis in bold when their closing stars run together", async () => {
    await render("***both*** then **bold *and em***");
    const strong = [...container.querySelectorAll("strong")];
    expect(strong.map((node) => node.textContent)).toEqual(["both", "bold and em"]);
    expect(strong.map((node) => node.querySelector("em")?.textContent)).toEqual(["both", "and em"]);
    expect(container.textContent).not.toContain("*");
  });

  it("keeps single line breaks when the host asks, as a chat reply needs", async () => {
    await render("第一行\n第二行", undefined, true);
    const paragraph = container.querySelector("p")!;
    expect(paragraph.querySelectorAll("br")).toHaveLength(1);
    expect(paragraph.textContent).toBe("第一行第二行");
  });
});
