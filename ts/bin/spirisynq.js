#!/usr/bin/env node
// The `spirisynq` command line, for a project that keeps its types in TypeScript. What it does is
// in ../dist/src/cli.js; this only starts it.
import { main } from "../dist/src/cli.js";

process.exitCode = await main(process.argv.slice(2));
