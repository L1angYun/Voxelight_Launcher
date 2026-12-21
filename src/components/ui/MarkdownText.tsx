import { createElement, useMemo, useState, type ReactNode, type Ref } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { cn } from "../../lib/utils";
import "./markdown-text.css";

/**
 * A deliberately small Markdown reader for release notes and chat replies.
 *
 * It builds React elements only, so raw HTML in the text stays visible text.
 * Supported blocks are # to ###### headings, paragraphs, - * + and numbered
 * lists (one level of nesting), > quotes, pipe tables, fenced code blocks and
 * --- dividers. Supported inline spans are **bold**, *emphasis*, `code`, and
 * http(s) links. Anything else is shown literally.
 */
export interface MarkdownTextProps {
  ref?: Ref<HTMLDivElement>;
  text: string;
  /**
   * The heading level of the surface that hosts this text. The shallowest
   * Markdown heading in the text sits one level below it, deeper ones follow
   * in step, and they stop at h6. Release bodies often start at ### or ####.
   */
  headingLevel?: 1 | 2 | 3 | 4 | 5 | 6;
  /**
   * Keeps a single line break inside a paragraph or list item as a break.
   * Chat replies need it; release notes wrap lines that belong together.
   */
  lineBreaks?: boolean;
  /** Anticipate closing marks only in the unfinished block of a live preview. */
  streaming?: boolean;
  className?: string;
}

type InlineNode =
  | { kind: "text"; text: string }
  | { kind: "strong"; children: InlineNode[] }
  | { kind: "em"; children: InlineNode[] }
  | { kind: "code"; text: string }
  | { kind: "link"; href: string; children: InlineNode[] }
  | { kind: "break" };

interface ListItem {
  text: string;
  children: MarkdownList | null;
}

interface MarkdownList {
  ordered: boolean;
  start: number;
  items: ListItem[];
}

type Align = "left" | "center" | "right" | null;

type MarkdownBlock =
  | { kind: "heading"; depth: number; text: string }
  | { kind: "paragraph"; text: string }
  | { kind: "quote"; paragraphs: string[] }
  | { kind: "list"; list: MarkdownList }
  | { kind: "table"; aligns: Align[]; head: string[]; rows: string[][] }
  | { kind: "code"; text: string }
  | { kind: "rule" };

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

const SPACE = /\s/;

/** The closing star of *emphasis*: a single star right after a non-space. */
function emphasisEnd(text: string, from: number): number {
  for (let end = text.indexOf("*", from); end !== -1; end = text.indexOf("*", end + 1)) {
    if (text[end + 1] === "*") {
      end += 1;
      continue;
    }
    if (!SPACE.test(text[end - 1])) return end;
  }
  return -1;
}

function parseInline(text: string, streaming = false): InlineNode[] {
  const nodes: InlineNode[] = [];
  let buffer = "";
  const flush = () => {
    if (!buffer) return;
    nodes.push({ kind: "text", text: buffer });
    buffer = "";
  };

  for (let at = 0; at < text.length;) {
    if (text[at] === "\n") {
      flush();
      nodes.push({ kind: "break" });
      at += 1;
      continue;
    }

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
      let end = text.indexOf("**", at + 2);
      // In a closing run of three or more stars, bold closes on the last two, so
      // ***both*** and **bold *em*** keep their inner emphasis.
      while (end !== -1 && text[end + 2] === "*") end += 1;
      // Opening stars would otherwise move the whole line twice. If
      // just one closing star has arrived, hold it for the next packet.
      if (streaming && end === -1 && !SPACE.test(text[at + 2] ?? "")) {
        const rest = text.slice(at + 2);
        if (!rest.includes("\n")) {
          const content = rest.endsWith("*") ? rest.slice(0, -1) : rest;
          flush();
          if (content) nodes.push({ kind: "strong", children: parseInline(content) });
          break;
        }
      }
      if (end > at + 2) {
        flush();
        nodes.push({ kind: "strong", children: parseInline(text.slice(at + 2, end)) });
        at = end + 2;
        continue;
      }
    }

    // A lone star opens emphasis only before a non-space, so 2 * 3 stays a sum.
    if (text[at] === "*" && text[at + 1] !== "*" && text[at + 1] !== undefined && !SPACE.test(text[at + 1])) {
      const end = emphasisEnd(text, at + 1);
      if (end > at + 1) {
        flush();
        nodes.push({ kind: "em", children: parseInline(text.slice(at + 1, end)) });
        at = end + 1;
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

const LIST_MARKER = /^([ \t]*)([-*+]|(\d{1,9})[.)])[ \t]+(\S.*)$/;

function isListMarker(line: string): boolean {
  return LIST_MARKER.test(line);
}

function isRule(line: string): boolean {
  return /^[ \t]{0,3}([-*_])([ \t]*\1){2,}[ \t]*$/.test(line);
}

const FENCE = /^[ \t]{0,3}(`{3,}|~{3,})/;

function isFence(line: string): boolean {
  return FENCE.test(line);
}

function indentWidth(line: string): number {
  const leading = /^[ \t]*/.exec(line)?.[0] ?? "";
  return [...leading].reduce((width, character) => width + (character === "\t" ? 2 : 1), 0);
}

/** The cells of a table row; a pipe written as \| stays in its cell. */
function splitCells(line: string): string[] {
  let row = line.trim();
  if (row.startsWith("|")) row = row.slice(1);
  if (row.endsWith("|") && !row.endsWith("\\|")) row = row.slice(0, -1);
  const cells: string[] = [];
  let cell = "";
  for (let at = 0; at < row.length; at += 1) {
    if (row[at] === "\\" && row[at + 1] === "|") {
      cell += "|";
      at += 1;
    } else if (row[at] === "|") {
      cells.push(cell.trim());
      cell = "";
    } else {
      cell += row[at];
    }
  }
  cells.push(cell.trim());
  return cells;
}

/** A table starts where a row with pipes sits on a |---|:---:| row of the same width. */
function tableAligns(lines: string[], at: number): Align[] | null {
  const header = lines[at];
  const delimiter = lines[at + 1];
  if (!header?.includes("|") || !delimiter?.includes("|") || !delimiter.includes("-")) return null;
  const aligns: Align[] = [];
  for (const cell of splitCells(delimiter)) {
    const match = /^(:?)-+(:?)$/.exec(cell);
    if (!match) return null;
    aligns.push(match[1] && match[2] ? "center" : match[2] ? "right" : match[1] ? "left" : null);
  }
  return splitCells(header).length === aligns.length ? aligns : null;
}

function startsBlock(lines: string[], at: number): boolean {
  const line = lines[at];
  return isHeading(line) || isQuote(line) || isListMarker(line) || isRule(line) || isFence(line) || tableAligns(lines, at) !== null;
}

function parseQuote(lines: string[], start: number, joiner: string): { paragraphs: string[]; next: number } {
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
    paragraphs.push(current.join(joiner));
    current = [];
  };
  for (const line of quoted) {
    if (line.trim()) current.push(line.trim());
    else finish();
  }
  finish();
  return { paragraphs, next: at };
}

function parseList(lines: string[], start: number, joiner: string): { list: MarkdownList; next: number } {
  const first = LIST_MARKER.exec(lines[start])!;
  const base = indentWidth(first[1]);
  const list: MarkdownList = { ordered: first[3] !== undefined, start: first[3] ? Number(first[3]) : 1, items: [] };
  let at = start;
  while (at < lines.length) {
    const line = lines[at];
    if (!line.trim() || isRule(line) || isFence(line)) break;
    const marker = LIST_MARKER.exec(line);
    const parent = list.items[list.items.length - 1];
    if (marker) {
      const item: ListItem = { text: marker[4].trimEnd(), children: null };
      const ordered = marker[3] !== undefined;
      if (indentWidth(marker[1]) > base && parent) {
        parent.children ??= { ordered, start: marker[3] ? Number(marker[3]) : 1, items: [] };
        parent.children.items.push(item);
      } else if (ordered === list.ordered) {
        list.items.push(item);
      } else {
        break;
      }
      at += 1;
      continue;
    }
    // Indented text under an item continues it.
    if (parent && indentWidth(line) > base && !startsBlock(lines, at)) {
      const target = parent.children?.items[parent.children.items.length - 1] ?? parent;
      target.text += joiner + line.trim();
      at += 1;
      continue;
    }
    break;
  }
  return { list, next: at };
}

function parseTable(lines: string[], start: number, aligns: Align[]): { block: MarkdownBlock; next: number } {
  const width = aligns.length;
  const fit = (cells: string[]) => Array.from({ length: width }, (_, index) => cells[index] ?? "");
  const head = fit(splitCells(lines[start]));
  const rows: string[][] = [];
  let at = start + 2;
  while (at < lines.length && lines[at].trim() && lines[at].includes("|") && !isFence(lines[at])) {
    rows.push(fit(splitCells(lines[at])));
    at += 1;
  }
  return { block: { kind: "table", aligns, head, rows }, next: at };
}

function parseBlocks(source: string, lineBreaks: boolean): MarkdownBlock[] {
  // Every line terminator a pattern's `.` stops at is a line end here too, so
  // no block can stall on a separator embedded in one of its lines.
  const lines = source.replace(/\r\n?|[\u2028\u2029]/g, "\n").split("\n");
  const joiner = lineBreaks ? "\n" : " ";
  const blocks: MarkdownBlock[] = [];
  let at = 0;

  while (at < lines.length) {
    const line = lines[at];
    if (!line.trim()) {
      at += 1;
      continue;
    }

    const fence = FENCE.exec(line);
    if (fence) {
      // A fence still open at the end (a reply that is still arriving) runs to the end.
      const close = new RegExp(`^[ \\t]{0,3}${fence[1][0] === "`" ? "`" : "~"}{${fence[1].length},}[ \\t]*$`);
      const code: string[] = [];
      at += 1;
      while (at < lines.length && !close.test(lines[at])) {
        code.push(lines[at]);
        at += 1;
      }
      at += 1;
      blocks.push({ kind: "code", text: code.join("\n") });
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

    if (isRule(line)) {
      blocks.push({ kind: "rule" });
      at += 1;
      continue;
    }

    if (isQuote(line)) {
      const quote = parseQuote(lines, at, joiner);
      if (quote.paragraphs.length) blocks.push({ kind: "quote", paragraphs: quote.paragraphs });
      at = quote.next;
      continue;
    }

    const aligns = tableAligns(lines, at);
    if (aligns) {
      const table = parseTable(lines, at, aligns);
      blocks.push(table.block);
      at = table.next;
      continue;
    }

    if (isListMarker(line)) {
      const parsed = parseList(lines, at, joiner);
      if (parsed.list.items.length) blocks.push({ kind: "list", list: parsed.list });
      at = parsed.next;
      continue;
    }

    const paragraph: string[] = [];
    while (at < lines.length) {
      const next = lines[at];
      if (!next.trim()) break;
      if (paragraph.length && startsBlock(lines, at)) break;
      paragraph.push(next.trim());
      at += 1;
    }
    if (paragraph.length) blocks.push({ kind: "paragraph", text: paragraph.join(joiner) });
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
      case "em":
        return <em key={key}>{renderInline(node.children, key)}</em>;
      case "break":
        return <br key={key} />;
      case "code":
        return <code key={key}>{node.text}</code>;
      case "link":
        return <MarkdownLink key={key} href={node.href}>{renderInline(node.children, key)}</MarkdownLink>;
    }
  });
}

function renderList(list: MarkdownList, prefix: string, streaming: boolean): ReactNode {
  const items = list.items.map((item, index) => {
    const last = streaming && index === list.items.length - 1;
    const itemKey = `${prefix}-${index}`;
    return (
      <li key={itemKey}>
        {renderInline(parseInline(item.text, last && !item.children), itemKey)}
        {item.children ? renderList(item.children, `${itemKey}-nested`, last) : null}
      </li>
    );
  });
  return list.ordered
    ? <ol key={prefix} start={list.start === 1 ? undefined : list.start}>{items}</ol>
    : <ul key={prefix}>{items}</ul>;
}

function alignStyle(align: Align) {
  return align ? { textAlign: align } : undefined;
}

export function MarkdownText({ ref, text, headingLevel = 2, lineBreaks = false, streaming = false, className }: MarkdownTextProps) {
  const blocks = useMemo(() => parseBlocks(text, lineBreaks), [text, lineBreaks]);
  const shallowest = Math.min(7, ...blocks.map((block) => block.kind === "heading" ? block.depth : 7));
  return (
    <div ref={ref} className={cn("vx-markdown", className)}>
      {blocks.map((block, index) => {
        const key = `block-${index}`;
        const last = streaming && index === blocks.length - 1;
        switch (block.kind) {
          case "heading": {
            const depth = Math.min(6, headingLevel + 1 + block.depth - shallowest);
            return createElement(
              `h${depth}`,
              { key },
              renderInline(parseInline(block.text, last), key),
            );
          }
          case "paragraph":
            return <p key={key}>{renderInline(parseInline(block.text, last), key)}</p>;
          case "quote":
            return (
              <blockquote key={key}>
                {block.paragraphs.map((paragraph, paragraphIndex) => (
                  <p key={`${key}-${paragraphIndex}`}>
                    {renderInline(parseInline(paragraph, last && paragraphIndex === block.paragraphs.length - 1), `${key}-${paragraphIndex}`)}
                  </p>
                ))}
              </blockquote>
            );
          case "list":
            return renderList(block.list, key, last);
          case "table":
            return (
              // A wide table scrolls inside its own frame; the keyboard can reach it.
              <div key={key} className="vx-markdown__table" tabIndex={0}>
                <table>
                  <thead>
                    <tr>
                      {block.head.map((cell, cellIndex) => (
                        <th key={cellIndex} scope="col" style={alignStyle(block.aligns[cellIndex])}>
                          {renderInline(parseInline(cell), `${key}-head-${cellIndex}`)}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {block.rows.map((row, rowIndex) => (
                      <tr key={rowIndex}>
                        {row.map((cell, cellIndex) => (
                          <td key={cellIndex} style={alignStyle(block.aligns[cellIndex])}>
                            {renderInline(parseInline(cell), `${key}-${rowIndex}-${cellIndex}`)}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            );
          case "code":
            return <pre key={key} className="vx-markdown__code" tabIndex={0}><code>{block.text}</code></pre>;
          case "rule":
            return <hr key={key} />;
        }
      })}
    </div>
  );
}
