import { createElement, useMemo, useState, type ReactNode } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { cn } from "../../lib/utils";
import "./markdown-text.css";

/**
 * A deliberately small Markdown reader for release notes.
 *
 * It builds React elements only, so raw HTML in a release body stays visible
 * text. Supported blocks are # to ###### headings, paragraphs, - and * lists
 * (one level of indentation), and > quotes. Supported inline spans are
 * **bold**, `code`, and http(s) links. Anything else is shown literally.
 */
export interface MarkdownTextProps {
  text: string;
  /**
   * The heading level of the surface that hosts this text. The shallowest
   * Markdown heading in the text sits one level below it, deeper ones follow
   * in step, and they stop at h6. Release bodies often start at ### or ####.
   */
  headingLevel?: 1 | 2 | 3 | 4 | 5 | 6;
  className?: string;
}

type InlineNode =
  | { kind: "text"; text: string }
  | { kind: "strong"; children: InlineNode[] }
  | { kind: "code"; text: string }
  | { kind: "link"; href: string; children: InlineNode[] };

interface ListItem {
  text: string;
  children: ListItem[];
}

type MarkdownBlock =
  | { kind: "heading"; depth: number; text: string }
  | { kind: "paragraph"; text: string }
  | { kind: "quote"; paragraphs: string[] }
  | { kind: "list"; items: ListItem[] };

/** Only absolute http(s) addresses may become links; everything else stays literal. */
function safeHttpUrl(raw: string): string | null {
  const value = raw.trim();
  if (!value) return null;
  try {
    const parsed = new URL(value);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? value : null;
  } catch {
    return null;
  }
}

function parseInline(text: string): InlineNode[] {
  const nodes: InlineNode[] = [];
  let buffer = "";
  const flush = () => {
    if (!buffer) return;
    nodes.push({ kind: "text", text: buffer });
    buffer = "";
  };

  for (let at = 0; at < text.length;) {
    if (text[at] === "`") {
      const end = text.indexOf("`", at + 1);
      if (end > at + 1) {
        flush();
        nodes.push({ kind: "code", text: text.slice(at + 1, end) });
        at = end + 1;
        continue;
      }
    }

    if (text.startsWith("**", at)) {
      const end = text.indexOf("**", at + 2);
      if (end > at + 2) {
        flush();
        nodes.push({ kind: "strong", children: parseInline(text.slice(at + 2, end)) });
        at = end + 2;
        continue;
      }
    }

    if (text[at] === "[") {
      const labelEnd = text.indexOf("]", at + 1);
      if (labelEnd > at + 1 && text[labelEnd + 1] === "(") {
        const urlEnd = text.indexOf(")", labelEnd + 2);
        if (urlEnd > labelEnd + 2) {
          const href = safeHttpUrl(text.slice(labelEnd + 2, urlEnd));
          flush();
          if (href) {
            nodes.push({
              kind: "link",
              href,
              children: parseInline(text.slice(at + 1, labelEnd)),
            });
          } else {
            // An unsafe destination is shown exactly as written, never as a link.
            nodes.push({ kind: "text", text: text.slice(at, urlEnd + 1) });
          }
          at = urlEnd + 1;
          continue;
        }
      }
    }

    buffer += text[at];
    at += 1;
  }

  flush();
  return nodes;
}

function isHeading(line: string): boolean {
  return /^#{1,6}[ \t]+\S/.test(line);
}

function isQuote(line: string): boolean {
  return /^[ \t]*>/.test(line);
}

function isListMarker(line: string): boolean {
  return /^[ \t]*[-*][ \t]+\S/.test(line);
}

function listIndent(line: string): number {
  const leading = /^[ \t]*/.exec(line)?.[0] ?? "";
  return [...leading].reduce((width, character) => width + (character === "\t" ? 2 : 1), 0);
}

function listText(line: string): string {
  return line.replace(/^[ \t]*[-*][ \t]+/, "").trimEnd();
}

function parseQuote(lines: string[], start: number): { paragraphs: string[]; next: number } {
  const quoted: string[] = [];
  let at = start;
  while (at < lines.length) {
    const match = /^[ \t]*>[ \t]?(.*)$/.exec(lines[at]);
    if (!match) break;
    quoted.push(match[1].trimEnd());
    at += 1;
  }

  const paragraphs: string[] = [];
  let current: string[] = [];
  const finish = () => {
    if (!current.length) return;
    paragraphs.push(current.join(" "));
    current = [];
  };
  for (const line of quoted) {
    if (line.trim()) current.push(line.trim());
    else finish();
  }
  finish();
  return { paragraphs, next: at };
}

function parseList(lines: string[], start: number): { items: ListItem[]; next: number } {
  const items: ListItem[] = [];
  let at = start;
  while (at < lines.length) {
    const line = lines[at];
    if (!line.trim() || !isListMarker(line)) break;
    const item: ListItem = { text: listText(line), children: [] };
    if (listIndent(line) > 0 && items.length > 0) items[items.length - 1].children.push(item);
    else items.push(item);
    at += 1;
  }
  return { items, next: at };
}

function parseBlocks(source: string): MarkdownBlock[] {
  // Every line terminator a pattern's `.` stops at is a line end here too, so
  // no block can stall on a separator embedded in one of its lines.
  const lines = source.replace(/\r\n?|[\u2028\u2029]/g, "\n").split("\n");
  const blocks: MarkdownBlock[] = [];
  let at = 0;

  while (at < lines.length) {
    const line = lines[at];
    if (!line.trim()) {
      at += 1;
      continue;
    }

    const heading = /^(#{1,6})[ \t]+(.+?)[ \t]*$/.exec(line);
    if (heading) {
      blocks.push({
        kind: "heading",
        depth: heading[1].length,
        text: heading[2],
      });
      at += 1;
      continue;
    }

    if (isQuote(line)) {
      const quote = parseQuote(lines, at);
      if (quote.paragraphs.length) blocks.push({ kind: "quote", paragraphs: quote.paragraphs });
      at = quote.next;
      continue;
    }

    if (isListMarker(line)) {
      const list = parseList(lines, at);
      if (list.items.length) blocks.push({ kind: "list", items: list.items });
      at = list.next;
      continue;
    }

    const paragraph: string[] = [];
    while (at < lines.length) {
      const next = lines[at];
      if (!next.trim()) break;
      if (paragraph.length && (isHeading(next) || isQuote(next) || isListMarker(next))) break;
      paragraph.push(next.trim());
      at += 1;
    }
    if (paragraph.length) blocks.push({ kind: "paragraph", text: paragraph.join(" ") });
  }

  return blocks;
}

/**
 * The desktop opener owns the browser; the webview never navigates. It opens
 * the launcher's own pages only, so an address it refuses is written out
 * beside the link, where it can be selected and copied.
 */
function MarkdownLink({ href, children }: { href: string; children: ReactNode }) {
  const [refused, setRefused] = useState(false);
  return (
    <>
      <a
        href={href}
        rel="noreferrer"
        onAuxClick={(event) => event.preventDefault()}
        onClick={(event) => {
          event.preventDefault();
          openUrl(href).then(() => setRefused(false), () => setRefused(true));
        }}
      >
        {children}
      </a>
      <span role="status">{refused ? <span className="vx-markdown__address">{` (${href})`}</span> : null}</span>
    </>
  );
}

function renderInline(nodes: InlineNode[], prefix: string): ReactNode[] {
  return nodes.map((node, index) => {
    const key = `${prefix}-${index}`;
    switch (node.kind) {
      case "text":
        return node.text;
      case "strong":
        return <strong key={key}>{renderInline(node.children, key)}</strong>;
      case "code":
        return <code key={key}>{node.text}</code>;
      case "link":
        return <MarkdownLink key={key} href={node.href}>{renderInline(node.children, key)}</MarkdownLink>;
    }
  });
}

function renderList(items: ListItem[], prefix: string, key?: string): ReactNode {
  return (
    <ul key={key}>
      {items.map((item, index) => {
        const itemKey = `${prefix}-${index}`;
        return (
          <li key={itemKey}>
            {renderInline(parseInline(item.text), itemKey)}
            {item.children.length ? renderList(item.children, `${itemKey}-nested`) : null}
          </li>
        );
      })}
    </ul>
  );
}

export function MarkdownText({ text, headingLevel = 2, className }: MarkdownTextProps) {
  const blocks = useMemo(() => parseBlocks(text), [text]);
  const shallowest = Math.min(7, ...blocks.map((block) => block.kind === "heading" ? block.depth : 7));
  return (
    <div className={cn("vx-markdown", className)}>
      {blocks.map((block, index) => {
        const key = `block-${index}`;
        switch (block.kind) {
          case "heading": {
            const depth = Math.min(6, headingLevel + 1 + block.depth - shallowest);
            return createElement(
              `h${depth}`,
              { key },
              renderInline(parseInline(block.text), key),
            );
          }
          case "paragraph":
            return <p key={key}>{renderInline(parseInline(block.text), key)}</p>;
          case "quote":
            return (
              <blockquote key={key}>
                {block.paragraphs.map((paragraph, paragraphIndex) => (
                  <p key={`${key}-${paragraphIndex}`}>
                    {renderInline(parseInline(paragraph), `${key}-${paragraphIndex}`)}
                  </p>
                ))}
              </blockquote>
            );
          case "list":
            return renderList(block.items, key, key);
        }
      })}
    </div>
  );
}
