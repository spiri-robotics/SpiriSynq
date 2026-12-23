// The npm command line: the same schema commands as Python's `synq`, writing the same files.
//
// Each test runs `bin/spirisynq.js` as a child process, so what ships is what's tested: the
// launcher, the module it imports, and the WebAssembly generator behind it. The comparisons against
// `synq schema ...` are the point of the ticket: one project's schemas, two command lines, byte for
// byte the same output.

import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";

import { schemaText } from "../src/cli.js";
import { fileURLToPath } from "node:url";
import test from "node:test";
import assert from "node:assert/strict";

// The tests run from `dist/test`, one level below the package root.
const packageRoot = fileURLToPath(new URL("../../", import.meta.url));
const repository = fileURLToPath(new URL("../../../", import.meta.url));
const bin = join(packageRoot, "bin", "spirisynq.js");

/** One line, the way Python's command line would have written it before wrapping it. */
function fold(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

/** Run the npm command line. */
function synq(args: string[], cwd = packageRoot) {
  return spawn(bin, args, cwd);
}

function spawn(command: string, args: string[], cwd: string, env?: Record<string, string>) {
  const ran = spawnSync(command, args, {
    cwd,
    env: { ...process.env, ...env },
    encoding: "utf8",
  });
  if (ran.error !== undefined) throw ran.error;
  return { code: ran.status ?? 1, stdout: ran.stdout ?? "", stderr: ran.stderr ?? "" };
}

/** Run Python's command line, from the repository root. */
function python(args: string[], cwd = repository) {
  // The test peers, which declare the types, are a path away, as in `npm run fixtures:check`.
  return spawn("uv", ["run", "--no-sync", "synq", ...args], cwd, {
    PYTHONPATH: join(repository, "ts/test/peers"),
  });
}

function temp(): string {
  const dir = mkdtempSync(join(tmpdir(), "spir-cli-"));
  tests.push(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

const tests: (() => void)[] = [];

/** The schemas Python exports for the test peers, as `schema export` writes them. */
function peerSchemas(): string[] {
  const dir = temp();
  const got = python(["schema", "export", "flags", "inventory", "--out", dir]);
  assert.equal(got.code, 0, got.stderr);
  return readdirSync(dir)
    .sort()
    .map((name) => join(dir, name));
}

test("schema generate writes what Python's command line writes, byte for byte", () => {
  const schemas = peerSchemas();
  const fromPython = temp();
  const fromNpm = temp();

  const py = python(["schema", "generate", "--lang", "ts", "--out", fromPython, ...schemas]);
  assert.equal(py.code, 0, py.stderr);
  const npm = synq(["schema", "generate", "--lang", "ts", "--out", fromNpm, ...schemas]);
  assert.equal(npm.code, 0, `${npm.stdout}\n${npm.stderr}`);

  const names = readdirSync(fromPython).sort();
  assert.deepEqual(names, ["Crate.ts", "Depot.ts", "Flags.ts", "Rack.ts"]);
  for (const name of names) {
    assert.equal(
      readFileSync(join(fromNpm, name), "utf8"),
      readFileSync(join(fromPython, name), "utf8"),
      `${name} differs between the two command lines`,
    );
  }
  // One document per file written, with the type it is for.
  const documents = npm.stdout.trim().split("\n").map((line) => JSON.parse(line));
  assert.deepEqual(
    documents.map((d) => d.file),
    names.map((name) => join(fromNpm, name)),
  );
  assert.ok(documents.every((d) => d.type?.startsWith("urn:uuid:")), npm.stdout);
  assert.match(npm.stderr, /4 written, 0 already current/);
});

test("schema generate writes Python modules too, and the same ones", () => {
  const schemas = peerSchemas();
  const fromPython = temp();
  const fromNpm = temp();
  assert.equal(python(["schema", "generate", "--lang", "python", "--out", fromPython, ...schemas]).code, 0);
  const npm = synq(["schema", "generate", "--lang", "python", "--out", fromNpm, ...schemas]);
  assert.equal(npm.code, 0, `${npm.stdout}\n${npm.stderr}`);

  const names = readdirSync(fromPython).sort();
  assert.deepEqual(names, [
    "crate.py",
    "crate.pyi",
    "depot.py",
    "depot.pyi",
    "flags.py",
    "flags.pyi",
    "rack.py",
    "rack.pyi",
  ]);
  for (const name of names) {
    assert.equal(
      readFileSync(join(fromNpm, name), "utf8"),
      readFileSync(join(fromPython, name), "utf8"),
      `${name} differs`,
    );
  }
});

test("schema generate --check writes nothing and says which files would change", () => {
  const schemas = peerSchemas();
  const out = temp();
  assert.equal(synq(["schema", "generate", "--lang", "ts", "--out", out, ...schemas]).code, 0);

  const current = synq(["schema", "generate", "--lang", "ts", "--check", "--out", out, ...schemas]);
  assert.equal(current.code, 0, current.stderr);
  assert.equal(current.stdout, "");
  assert.match(current.stderr, /All 4 generated files are current/);

  // One file stale, one gone: each gets a document, and the run fails.
  writeFileSync(join(out, "Crate.ts"), "// edited by hand\n");
  rmSync(join(out, "Depot.ts"));
  const stale = synq(["schema", "generate", "--lang", "ts", "--check", "--out", out, ...schemas]);
  assert.equal(stale.code, 1);
  const documents = stale.stdout.trim().split("\n").map((line) => JSON.parse(line));
  assert.deepEqual(
    documents.map(({ file, state }) => ({ file: join(out, basename(file)), state })),
    [
      { file: join(out, "Crate.ts"), state: "differs" },
      { file: join(out, "Depot.ts"), state: "missing" },
    ],
  );
  assert.ok(documents.every((d) => String(d.type).startsWith("urn:uuid:")), stale.stdout);
  assert.match(stale.stderr, /2 of 4 generated files differ from the schemas: run it without --check/);
  assert.equal(readFileSync(join(out, "Crate.ts"), "utf8"), "// edited by hand\n", "--check writes nothing");
});

test("schema generate reads a schema file that isn't there and says so", () => {
  const out = temp();
  const got = synq(["schema", "generate", "--lang", "ts", "--out", out, join(packageRoot, "nope.json")]);
  assert.equal(got.code, 1);
  assert.match(got.stderr, /^can't read .*nope\.json: /);
});

test("schema generate fails a bad schema with the generator's own message", () => {
  const schema = temp();
  const file = join(schema, "Nope.schema.json");
  writeFileSync(
    file,
    JSON.stringify(
      {
        $schema: "https://json-schema.org/draft/2020-12/schema",
        "x-spirisynq-schema": 3,
        $id: "urn:uuid:1a2b3c4d-0000-4000-8000-0000000000aa:1",
        type: "object",
        properties: {},
      },
      null,
      2,
    ) + "\n",
  );
  const npm = synq(["schema", "generate", "--lang", "ts", "--out", temp(), file]);
  const py = python(["schema", "generate", "--lang", "ts", "--out", temp(), file]);
  assert.equal(npm.code, 1);
  assert.match(npm.stderr, /Nope\.schema\.json: it has no `title` to name the generated type/);
  // The same message, once Python's command line stops wrapping it for a terminal.
  assert.equal(
    fold(npm.stderr.replace(file, "x")).replace(/^Error:\s*/, ""),
    fold(py.stderr.replace(file, "x")).replace(/^Error:\s*/, ""),
  );
});

test("schema export reads a TypeScript module by its path, as the docs show", () => {
  // Node 24 runs a `.ts` file directly, so `src/types.ts` is what a project names.
  const out = temp();
  const got = synq(["schema", "export", "./test/fixtures/renamed.ts", "--out", out]);
  assert.equal(got.code, 0, `${got.stdout}\n${got.stderr}`);
  assert.deepEqual(readdirSync(out), ["Crate.schema.json"]);
});

test("schema export writes the schema of every type a module exports", () => {
  const out = temp();
  const got = synq(["schema", "export", "./dist/test/fixtures/generated/Crate.js", "--out", out]);
  assert.equal(got.code, 0, `${got.stdout}\n${got.stderr}`);
  assert.deepEqual(readdirSync(out), ["Crate.schema.json"]);
  assert.match(got.stderr, /1 written, 0 already current/);
});

test("what schema export writes is what Python's schema export writes", () => {
  const fromNpm = temp();
  const fromPython = temp();
  const modules = ["Crate", "Depot", "Rack"].map(
    (name) => `./dist/test/fixtures/generated/${name}.js`,
  );
  const got = synq(["schema", "export", ...modules, "--out", fromNpm]);
  assert.equal(got.code, 0, `${got.stdout}\n${got.stderr}`);
  assert.equal(python(["schema", "export", "inventory", "--out", fromPython]).code, 0);

  assert.deepEqual(readdirSync(fromNpm).sort(), ["Crate.schema.json", "Depot.schema.json", "Rack.schema.json"]);
  for (const name of readdirSync(fromNpm)) {
    assert.equal(
      readFileSync(join(fromNpm, name), "utf8"),
      readFileSync(join(fromPython, name), "utf8"),
      `${name} differs between the two command lines`,
    );
  }
});

test("schema export --check says which files would change", () => {
  const out = temp();
  const module = "./dist/test/fixtures/generated/Crate.js";
  assert.equal(synq(["schema", "export", module, "--out", out]).code, 0);
  assert.match(synq(["schema", "export", module, "--check", "--out", out]).stderr, /All 1 schema files are current/);

  writeFileSync(join(out, "Crate.schema.json"), "{}\n");
  const stale = synq(["schema", "export", module, "--check", "--out", out]);
  assert.equal(stale.code, 1);
  const document = JSON.parse(stale.stdout.trim());
  assert.equal(document.state, "differs");
  assert.equal(document.type, "urn:uuid:5b7d3f60-8c1a-4e92-b6d4-2f0a7c5e91b3:1");
  assert.match(stale.stderr, /1 of 1 schema files differ from the code: run it without --check/);
});

test("schema export leaves what isn't a type alone, and says so when nothing is", () => {
  const got = synq(["schema", "export", "./dist/pkg-gen/spirisynq_web.js", "--out", temp()]);
  assert.equal(got.code, 0);
  assert.match(got.stderr, /No syncable types are declared in \.\/dist\/pkg-gen\/spirisynq_web\.js/);
});

test("the command line reads a bare package name, and ordinary code beside the types", () => {
  // `spirisynq` resolves to this package: its exports are functions and objects, not types.
  const bare = synq(["schema", "export", "spirisynq", "--out", temp()]);
  assert.equal(bare.code, 0);
  assert.match(bare.stderr, /No syncable types are declared in spirisynq/);

  const plain = synq(["schema", "export", "./dist/test/fixtures/plain.js", "--out", temp()]);
  assert.equal(plain.code, 0);
  assert.match(plain.stderr, /No syncable types are declared in \.\/dist\/test\/fixtures\/plain\.js/);
});

test("the text form writes numbers the way Python does, and big integers as digits", () => {
  const schema = {
    $id: "urn:uuid:1a2b3c4d-0000-4000-8000-0000000000c1:1",
    title: "Numbers",
    type: "object",
    properties: {
      whole: { type: "integer", default: 7 },
      float: { type: "number", default: 0 },
      part: { type: "number", default: 1.5 },
      huge: { type: "integer", format: "int64", default: 9007199254740993n },
      inf: { type: "number", default: Number.POSITIVE_INFINITY },
      nan: { type: "number", default: Number.NaN },
      list: { type: "array", items: { type: "number" }, default: [1, 2.5] },
      empty: { type: "object", default: {} },
      none: { type: ["number", "null"], default: null },
      pair: {
        type: "object",
        properties: { whole: { type: "integer" }, part: { type: "number" } },
        default: { whole: 1, part: 2 },
      },
      maybe: { type: ["number", "null"], default: 3 },
      loose: { default: 4 },
    },
  };
  const text = schemaText(schema);
  // Python writes a float with a decimal point, and an integer without one, even for a number
  // too big for a double. `Infinity` and `NaN` are what `json.dumps` writes for those values.
  assert.equal(
    text,
    `{
  "$id": "urn:uuid:1a2b3c4d-0000-4000-8000-0000000000c1:1",
  "title": "Numbers",
  "type": "object",
  "properties": {
    "whole": {
      "type": "integer",
      "default": 7
    },
    "float": {
      "type": "number",
      "default": 0.0
    },
    "part": {
      "type": "number",
      "default": 1.5
    },
    "huge": {
      "type": "integer",
      "format": "int64",
      "default": 9007199254740993
    },
    "inf": {
      "type": "number",
      "default": Infinity
    },
    "nan": {
      "type": "number",
      "default": NaN
    },
    "list": {
      "type": "array",
      "items": {
        "type": "number"
      },
      "default": [
        1.0,
        2.5
      ]
    },
    "empty": {
      "type": "object",
      "default": {}
    },
    "none": {
      "type": [
        "number",
        "null"
      ],
      "default": null
    },
    "pair": {
      "type": "object",
      "properties": {
        "whole": {
          "type": "integer"
        },
        "part": {
          "type": "number"
        }
      },
      "default": {
        "whole": 1,
        "part": 2.0
      }
    },
    "maybe": {
      "type": [
        "number",
        "null"
      ],
      "default": 3.0
    },
    "loose": {
      "default": 4
    }
  }
}
`,
  );
});

test("schema export refuses a module it can't import", () => {
  const got = synq(["schema", "export", "./dist/nope.js", "--out", temp()]);
  assert.equal(got.code, 1);
  assert.match(got.stderr, /^can't import \.\/dist\/nope\.js: /);
});

test("schema export refuses two types that would write the same file", () => {
  // `renamed.ts` declares a different type that is also called Crate.
  const got = synq(
    ["schema", "export", "./dist/test/fixtures/generated/Crate.js", "./dist/test/fixtures/renamed.js", "--out", temp()],
  );
  assert.equal(got.code, 1);
  assert.match(got.stderr, /^two types would write Crate\.schema\.json: urn:uuid:.* and urn:uuid:/);
});

test("the command line explains itself when the arguments don't fit", () => {
  const noCommand = synq([]);
  assert.equal(noCommand.code, 2);
  assert.match(noCommand.stderr, /usage: spirisynq schema export MODULE... --out DIR \[--check\]/);

  const badOption = synq(["schema", "export", "--wat", "x"]);
  assert.equal(badOption.code, 2);
  assert.match(badOption.stderr, /^no such option: --wat/);

  const noOut = synq(["schema", "generate", "--lang", "ts"]);
  assert.equal(noOut.code, 2);
  assert.match(noOut.stderr, /^--out is required/);

  const noLang = synq(["schema", "generate", "./ts/package.json", "--out", temp()]);
  assert.equal(noLang.code, 1);
  assert.match(noLang.stderr, /^--lang is required/);

  const noModules = synq(["schema", "export", "--out", temp()]);
  assert.equal(noModules.code, 1);
  assert.match(noModules.stderr, /^no modules given/);

  const noSchemas = synq(["schema", "generate", "--lang", "ts", "--out", temp()]);
  assert.equal(noSchemas.code, 1);
  assert.match(noSchemas.stderr, /^no schemas given/);
});

test("a schema whose link has no module here gets a warning from both", () => {
  const dir = temp();
  const file = join(dir, "Depot.schema.json");
  writeFileSync(
    file,
    JSON.stringify(
      {
        $schema: "https://json-schema.org/draft/2020-12/schema",
        "x-spirisynq-schema": 3,
        $id: "urn:uuid:1a2b3c4d-0000-4000-8000-0000000000b1:1",
        title: "Depot",
        type: "object",
        properties: {
          home: {
            type: ["string", "null"],
            "x-yaml-tag": "!Link",
            "x-link": "urn:uuid:1a2b3c4d-0000-4000-8000-0000000000b2:1",
            default: null,
          },
        },
      },
      null,
      2,
    ) + "\n",
  );
  const out = temp();
  const npm = synq(["schema", "generate", "--lang", "ts", "--out", out, file]);
  const py = python(["schema", "generate", "--lang", "ts", "--out", temp(), file]);
  assert.equal(npm.code, 0, `${npm.stdout}\n${npm.stderr}`);
  assert.match(npm.stderr, /^warning: .*Depot\.schema\.json: Depot at \/properties\/home links to/);
  // One message per line here, wrapped over lines there.
  assert.ok(fold(py.stderr).includes(fold(npm.stderr.trim())), `${py.stderr}\n---\n${npm.stderr}`);
  assert.ok(existsSync(join(out, "Depot.ts")));
});

test("an unknown language is the generator's own message in either command line", () => {
  const schema = temp();
  writeFileSync(join(schema, "Crate.schema.json"), readFileSync(join(repository, "ts/test/fixtures/Flags.schema.json"), "utf8"));
  const out = temp();
  const npm = synq(["schema", "generate", "--lang", "cobol", "--out", out, join(schema, "Crate.schema.json")]);
  assert.equal(npm.code, 1);
  assert.match(npm.stderr, /there's no generator for `cobol`: the languages are python and ts/);
});

test.after(() => {
  for (const done of tests) done();
});
