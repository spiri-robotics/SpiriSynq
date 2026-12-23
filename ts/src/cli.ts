/**
 * The `spirisynq` command line: the schema commands of Python's `synq`, for a project that keeps
 * its types in TypeScript. Same arguments, same documents on stdout, same messages, so one script
 * can run either.
 *
 * - `schema export MODULE...` writes `<Type>.schema.json` for every syncable type the modules
 *   export, as `synq schema export` writes them from Python classes.
 * - `schema generate SCHEMA... --lang ts|python` writes a module per schema. The generator is the
 *   core's own, compiled to WebAssembly (`ts/pkg-gen`, built by `ts/build-core.sh`), so the modules
 *   are byte-for-byte what `synq schema generate` writes. A page never loads it: the runtime build
 *   of the core leaves the generator out.
 *
 * Both commands take `--check`, which writes nothing and exits 1 when a file would change; each
 * file that differs is one `{"type", "file", "state"}` document, so CI can point at it.
 */

import { existsSync } from "node:fs";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

import { generate, initSync } from "../pkg-gen/spirisynq_web.js";
import { synq } from "./index.js";

/** One file to write: the generator's own path, relative to the output directory. */
interface OutFile {
  path: string;
  type: string | null;
  contents: string;
}

/** What `generate` answers: the files it wrote, and what the schemas left unclear. */
interface Generated {
  files: OutFile[];
  warnings: string[];
}

let loaded = false;

/** Bring in the generator: the WebAssembly module built with the core's `gen` feature. */
async function ready(): Promise<void> {
  if (!loaded) {
    const wasm = await readFile(new URL("../pkg-gen/spirisynq_web_bg.wasm", import.meta.url));
    initSync({ module: wasm });
    loaded = true;
  }
}

function document(object: unknown): void {
  process.stdout.write(`${JSON.stringify(object)}\n`);
}

/** A note for a person, where Python's CLI prints its dim and yellow text. */
function note(message: string): void {
  process.stderr.write(`${message}\n`);
}

function failure(message: string): number {
  note(message);
  return 1;
}

/** How Python writes a float in JSON: `0.0`, not `0`. A whole number under a `"type": "number"`
 * field is a float, and is written as one so the file matches what Python's CLI writes. */
function pythonNumber(value: number): string {
  if (!Number.isFinite(value)) {
    return Number.isNaN(value) ? "NaN" : value > 0 ? "Infinity" : "-Infinity";
  }
  const text = String(value);
  return /[.eE]/.test(text) ? text : `${text}.0`;
}

/** Whether a field's schema describes numbers rather than integers. */
function isNumber(field: unknown): boolean {
  const type = (field as { type?: unknown } | null)?.type;
  if (typeof type === "string") return type === "number";
  if (Array.isArray(type)) return type.includes("number") && !type.includes("integer");
  return false;
}

/** Where a schema's defaults are floats, as value paths: `/properties/weight/default`, and one per
 * element of a list default. Python writes what the declaring code held - a `number` field holds a
 * float - so a whole number under `"type": "number"` is written `0.0`. */
function floatDefaults(schema: unknown, path = "", found = new Set<string>()): Set<string> {
  if (schema === null || typeof schema !== "object" || Array.isArray(schema)) return found;
  for (const [key, child] of Object.entries(schema)) {
    if (child === null || typeof child !== "object") continue;
    if ("default" in child) markValue(found, `${path}/${key}/default`, child.default, child);
    floatDefaults(child, `${path}/${key}`, found);
  }
  return found;
}

/** Which parts of one default value Python would write as floats. */
function markValue(found: Set<string>, path: string, value: unknown, field: unknown): void {
  if (typeof value === "number" && isNumber(field)) found.add(path);
  if (Array.isArray(value)) {
    const items = (field as { items?: unknown } | null)?.items ?? null;
    value.forEach((element, i) => markValue(found, `${path}/${i}`, element, items));
    return;
  }
  if (value !== null && typeof value === "object") {
    const properties = (field as { properties?: Record<string, unknown> } | null)?.properties ?? {};
    for (const [key, child] of Object.entries(value)) {
      markValue(found, `${path}/${key}`, child, properties[key] ?? null);
    }
  }
}

/**
 * A schema as the text of its exported file, matching Python's `schema_text`: JSON indented by two
 * spaces, with a trailing newline, and a float written the way Python writes one. Written here
 * rather than with `JSON.stringify` because a schema may hold an `int64` default as a BigInt, which
 * `JSON.stringify` refuses, and because `JSON.stringify` would write `0` where the schema says
 * `"type": "number"` and Python writes `0.0`.
 */
export function schemaText(schema: unknown): string {
  return `${write(schema, "", 0, floatDefaults(schema))}\n`;
}

function write(value: unknown, path: string, level: number, floats: Set<string>): string {
  const pad = "  ".repeat(level);
  const inner = "  ".repeat(level + 1);
  if (typeof value === "bigint") return value.toString();
  if (typeof value === "number" && (floats.has(path) || !Number.isInteger(value))) {
    return pythonNumber(value);
  }
  if (Array.isArray(value)) {
    if (value.length === 0) return "[]";
    const items = value.map((item, i) => `${inner}${write(item, `${path}/${i}`, level + 1, floats)}`);
    return `[\n${items.join(",\n")}\n${pad}]`;
  }
  if (value !== null && typeof value === "object") {
    const entries = Object.entries(value).filter(([, v]) => v !== undefined);
    if (entries.length === 0) return "{}";
    const fields = entries.map(
      ([key, child]) =>
        `${inner}${JSON.stringify(key)}: ${write(child, `${path}/${key}`, level + 1, floats)}`,
    );
    return `{\n${fields.join(",\n")}\n${pad}}`;
  }
  return JSON.stringify(value);
}

/** Writes the files that differ from what's in `out`, printing each; under `--check` writes
 * nothing and fails if any differs. */
async function writeFiles(
  out: string,
  files: OutFile[],
  check: boolean,
  what: string,
  source: string,
): Promise<number> {
  let changed = 0;
  for (const file of files) {
    const path = join(out, file.path);
    const current = existsSync(path) ? await readFile(path, "utf8") : null;
    if (current === file.contents) continue;
    changed++;
    if (check) {
      document({ type: file.type, file: path, state: current === null ? "missing" : "differs" });
      continue;
    }
    await mkdir(out, { recursive: true });
    await writeFile(path, file.contents);
    document({ type: file.type, file: path });
  }
  const total = files.length;
  if (check && changed) {
    return failure(`${changed} of ${total} ${what} differ from ${source}: run it without --check`);
  }
  if (check) note(`All ${total} ${what} are current`);
  else note(`${changed} written, ${total - changed} already current`);
  return 0;
}

/** A module specifier for what the command line named: a path or an installed package. */
function specifier(module: string): string {
  if (module.startsWith(".") || module.startsWith("/") || /^[a-zA-Z]:[\\/]/.test(module)) {
    return pathToFileURL(join(process.cwd(), module)).href;
  }
  return module;
}

/** The schema of an export, or null when the export isn't a syncable type. */
function exportedSchema(value: unknown): Record<string, unknown> | null {
  try {
    const schema = synq.schemaOf(value as never) as unknown as Record<string, unknown>;
    // A type's schema names itself; anything else the module exports is left alone.
    return typeof schema?.$id === "string" && typeof schema.title === "string" ? schema : null;
  } catch {
    return null;
  }
}

async function schemaExport(modules: string[], out: string, check: boolean): Promise<number> {
  const named = new Map<string, { type: string; text: string }>();
  for (const module of modules) {
    let given: Record<string, unknown>;
    try {
      given = await import(specifier(module));
    } catch (e) {
      return failure(`can't import ${module}: ${(e as Error).message}`);
    }
    for (const [name, value] of Object.entries(given)) {
      const schema = exportedSchema(value);
      if (schema === null) continue;
      const file = `${name}.schema.json`;
      const seen = named.get(file);
      if (seen !== undefined) {
        // A generated module re-exports the types it links to: the same type twice is one file.
        if (seen.type === schema.$id) continue;
        return failure(`two types would write ${file}: ${seen.type} and ${schema.$id}`);
      }
      named.set(file, { type: String(schema.$id), text: schemaText(schema) });
    }
  }
  if (named.size === 0) {
    note(`No syncable types are declared in ${modules.join(", ")}`);
    return 0;
  }
  const files: OutFile[] = [...named.entries()]
    .sort(([a], [b]) => (a < b ? -1 : 1))
    .map(([path, { type, text }]) => ({ path, type, contents: text }));
  return writeFiles(out, files, check, "schema files", "the code");
}

async function schemaGenerate(
  schemas: string[],
  lang: string,
  out: string,
  check: boolean,
): Promise<number> {
  const inputs: { file: string; text: string }[] = [];
  for (const path of schemas) {
    try {
      inputs.push({ file: path, text: await readFile(path, "utf8") });
    } catch (e) {
      return failure(`can't read ${path}: ${(e as Error).message}`);
    }
  }
  let answer: Generated;
  try {
    answer = JSON.parse(generate(lang, JSON.stringify(inputs))) as Generated;
  } catch (e) {
    return failure((e as Error).message);
  }
  for (const warning of answer.warnings) note(`warning: ${warning}`);
  return writeFiles(out, answer.files, check, "generated files", "the schemas");
}

interface Options {
  out?: string;
  lang?: string;
  check: boolean;
  rest: string[];
}

/** The arguments after the command: `--out`/`-o`, `--lang`/`-l`, `--check`, and the rest. */
function parse(argv: string[]): Options | string {
  const options: Options = { check: false, rest: [] };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--check") options.check = true;
    else if (arg === "--out" || arg === "-o") options.out = argv[++i];
    else if (arg === "--lang" || arg === "-l") options.lang = argv[++i];
    else if (arg.startsWith("-")) return `no such option: ${arg}`;
    else options.rest.push(arg);
  }
  if (options.out === undefined) return "--out is required";
  return options;
}

/** Run the command line, and answer the exit code. */
export async function main(argv: string[]): Promise<number> {
  if (argv[0] !== "schema" || argv[1] !== "export" && argv[1] !== "generate") {
    note("usage: spirisynq schema export MODULE... --out DIR [--check]");
    note("       spirisynq schema generate SCHEMA... --lang ts|python --out DIR [--check]");
    return 2;
  }
  const options = parse(argv.slice(2));
  if (typeof options === "string") {
    note(options);
    return 2;
  }
  if (argv[1] === "export") {
    if (options.rest.length === 0) return failure("no modules given");
    return schemaExport(options.rest, options.out!, options.check);
  }
  if (options.lang === undefined) return failure("--lang is required");
  if (options.rest.length === 0) return failure("no schemas given");
  await ready();
  return schemaGenerate(options.rest, options.lang, options.out!, options.check);
}
