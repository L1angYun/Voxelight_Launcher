// The launcher's Rust modules depend on each other in one direction: a module
// that others build on must not call back into them. This follows every `crate::`
// and `super::` path of the code that ships and fails when top-level modules
// depend on each other in a circle. Move what both sides need into a module below
// them, or hand it over as an argument.
import path from "node:path";
import { fileURLToPath } from "node:url";
import { productionRustSources } from "./rust-source.mjs";

const rootArgument = process.argv.indexOf("--root");
const root = rootArgument >= 0 ? path.resolve(process.argv[rootArgument + 1]) : fileURLToPath(new URL("../", import.meta.url));

/** The first names of a `use` tree that starts at `offset`: `a::b` or `{a::b, c}`. */
function firstNames(code, offset) {
  let i = offset;
  while (/\s/.test(code[i] ?? "")) i++;
  if (code[i] !== "{") return [/^[A-Za-z_]\w*/.exec(code.slice(i, i + 80))?.[0]].filter(Boolean);
  const names = [];
  let depth = 0;
  for (let expected = false; i < code.length; i++) {
    if (code[i] === "{") { depth++; expected = depth === 1; continue; }
    if (code[i] === "}") { if (--depth === 0) break; continue; }
    if (code[i] === "," && depth === 1) { expected = true; continue; }
    if (!expected || /\s/.test(code[i])) continue;
    const name = /^[A-Za-z_]\w*/.exec(code.slice(i, i + 80))?.[0];
    if (name) names.push(name);
    expected = false;
  }
  return names;
}

/** Top-level module → top-level modules its shipping code names, with one place each. */
function moduleDependencies(sources) {
  const top = new Set(sources.map(({ module }) => module[0]).filter(Boolean));
  const dependencies = new Map([...top].map((name) => [name, new Map()]));
  for (const { file, module, production } of sources) {
    if (!module.length) continue;
    for (const match of production.matchAll(/(?<![\w:$])(crate|super(?:\s*::\s*super)*)\s*::\s*/g)) {
      const up = match[1] === "crate" ? module.length : match[1].split("::").length;
      if (up !== module.length) continue;
      for (const name of firstNames(production, match.index + match[0].length)) {
        if (!top.has(name) || name === module[0] || dependencies.get(module[0]).has(name)) continue;
        const line = production.slice(0, match.index).split("\n").length;
        dependencies.get(module[0]).set(name, `${file}:${line}`);
      }
    }
  }
  return dependencies;
}

/** Groups of modules that all reach each other, largest first, names sorted. */
function moduleCycles(dependencies) {
  const index = new Map();
  const low = new Map();
  const stack = [];
  const groups = [];
  const visit = (name) => {
    index.set(name, index.size);
    low.set(name, index.get(name));
    stack.push(name);
    for (const next of dependencies.get(name).keys()) {
      if (!index.has(next)) { visit(next); low.set(name, Math.min(low.get(name), low.get(next))); }
      else if (stack.includes(next)) low.set(name, Math.min(low.get(name), index.get(next)));
    }
    if (low.get(name) !== index.get(name)) return;
    const group = stack.splice(stack.indexOf(name));
    if (group.length > 1) groups.push(group.sort());
  };
  for (const name of [...dependencies.keys()].sort()) if (!index.has(name)) visit(name);
  return groups.sort((a, b) => b.length - a.length || a[0].localeCompare(b[0]));
}

const { sources, problems } = productionRustSources(path.join(root, "src-tauri", "src"), root);
const dependencies = moduleDependencies(sources);
for (const cycle of moduleCycles(dependencies)) {
  const inside = cycle.flatMap((from) => [...dependencies.get(from)]
    .filter(([to]) => cycle.includes(to))
    .map(([to, place]) => `  ${from} -> ${to} at ${path.relative(root, place).replaceAll("\\", "/")}`));
  problems.push(`Rust modules depend on each other in a circle: ${cycle.join(", ")}\n${inside.join("\n")}`);
}
if (problems.length) {
  console.error(problems.join("\n"));
  process.exitCode = 1;
} else {
  console.log(`Rust modules OK: ${dependencies.size} modules, none depends on itself through another`);
}
