// The network tests run on: `synq zenoh serve`, listening on a WebSocket for this package and on
// TCP for Python peers, and Python peers that own and mirror objects.
import { spawn, type ChildProcess } from "node:child_process";
import { createServer } from "node:net";
import { fileURLToPath } from "node:url";

export const REPO = fileURLToPath(new URL("../../..", import.meta.url));
const PEERS = fileURLToPath(new URL("../../test/peers/", import.meta.url));

async function freePort(): Promise<number> {
  return new Promise((resolve) => {
    const server = createServer();
    server.listen(0, "127.0.0.1", () => {
      const port = (server.address() as { port: number }).port;
      server.close(() => resolve(port));
    });
  });
}

/** A process whose output is read line by line. */
export class Proc {
  private readonly lines: string[] = [];
  private wake: (() => void) | null = null;
  private exited = false;
  readonly output: string[] = [];

  constructor(readonly child: ChildProcess) {
    let buffer = "";
    child.stdout!.setEncoding("utf8").on("data", (chunk: string) => {
      buffer += chunk;
      let at: number;
      while ((at = buffer.indexOf("\n")) >= 0) {
        const line = buffer.slice(0, at);
        buffer = buffer.slice(at + 1);
        this.lines.push(line);
        this.output.push(line);
        this.wake?.();
      }
    });
    child.stderr!.setEncoding("utf8").on("data", (chunk: string) => this.output.push(chunk));
    child.on("exit", () => {
      this.exited = true;
      this.wake?.();
    });
  }

  /** The next line, waiting up to `ms`. */
  async line(ms = 10_000): Promise<string> {
    const deadline = Date.now() + ms;
    while (this.lines.length === 0) {
      if (this.exited) throw new Error(`exited:\n${this.output.join("\n")}`);
      if (Date.now() > deadline) throw new Error(`no line in time:\n${this.output.join("\n")}`);
      await new Promise<void>((r) => {
        this.wake = r;
        setTimeout(r, 50);
      });
      this.wake = null;
    }
    return this.lines.shift()!;
  }

  /** Skip lines until one starts with `prefix`; the rest of it, parsed as JSON if it is. */
  async expect(prefix: string, ms = 10_000): Promise<any> {
    for (;;) {
      const line = await this.line(ms);
      if (line.startsWith(prefix)) {
        const rest = line.slice(prefix.length).trim();
        try {
          return JSON.parse(rest);
        } catch {
          return rest;
        }
      }
    }
  }

  send(line: string): void {
    this.child.stdin!.write(`${line}\n`);
  }

  stop(): void {
    this.child.kill();
  }
}

export interface Net {
  ws: string;
  tcp: string;
  serve: Proc;
  stop(): void;
}

/** Start `synq zenoh serve`, once it listens. */
export async function network(): Promise<Net> {
  const [ws, tcp] = [await freePort(), await freePort()];
  const child = spawn(
    "uv",
    [
      "run", "--no-sync", "synq", "zenoh", "serve",
      "--listen", `ws/127.0.0.1:${ws}`, "--listen", `tcp/127.0.0.1:${tcp}`,
      "--config", "{scouting: {multicast: {enabled: false}}}",
    ],
    { cwd: REPO, stdio: ["ignore", "pipe", "pipe"] },
  );
  const serve = new Proc(child);
  const deadline = Date.now() + 20_000;
  while (!serve.output.join("").includes(`ws/127.0.0.1:${ws}`)) {
    if (Date.now() > deadline) throw new Error(`serve didn't start:\n${serve.output.join("")}`);
    await new Promise((r) => setTimeout(r, 50));
  }
  return { ws: `ws/127.0.0.1:${ws}`, tcp: `tcp/127.0.0.1:${tcp}`, serve, stop: () => serve.stop() };
}

/** Run `test/peers/<script>.py` against the network; it prints `ready` once it's up. */
export async function python(net: Net, script: string, ...args: string[]): Promise<Proc> {
  const child = spawn("uv", ["run", "--no-sync", "python", `${PEERS}${script}.py`, net.tcp, ...args], {
    cwd: REPO,
    stdio: ["pipe", "pipe", "pipe"],
    env: { ...process.env, PYTHONUNBUFFERED: "1", SPIRI_SYNQ_BASE_TOPIC: "py" },
  });
  const proc = new Proc(child);
  await proc.expect("ready", 20_000);
  return proc;
}

/** Poll `f` until it's true. */
export async function until(f: () => boolean, ms = 5000): Promise<void> {
  const deadline = Date.now() + ms;
  while (!f()) {
    if (Date.now() > deadline) throw new Error("timed out");
    await new Promise((r) => setTimeout(r, 10));
  }
}
