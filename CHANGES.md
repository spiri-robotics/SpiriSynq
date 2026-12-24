# Changelog

## Unreleased

### Features

- Python raw methods can opt into a read-only `memoryview` with
  `@remote_method_raw(buffer=True)`. A contiguous Zenoh query payload goes straight
  to consumers such as `os.pwrite` without a Python `bytes` copy. The default stays `bytes`.

- Python checks synchronous RPC and incoming callback steps on return after 100 ms.
  At 200 ms it requests a `TimeoutError` in the handler thread by default. Injection can
  interrupt cleanup and can be delayed by blocking I/O. Set `handler_policy="return-only"`
  for no interruption or `"abort"` to terminate the process. Configure `handler_timeout`
  and `handler_cutoff` in seconds per session.
- Python sessions deliver synchronous methods and changes inline. The `executor=` option
  has been removed. Async methods and signals use asyncio. Raw methods can return a single
  `Reply` or yield replies synchronously, and send hooks can use `send_sync` and `send_args_sync`.

- Python's `node.publisher` reuses a Zenoh publisher with configurable priority, reliability
  and congestion control. `node.watch(key, capacity=n)` reports overflow after the last
  queued sample, keeping a slow stream reader from stalling Zenoh.

### Fixes

- Closing idle RPC loops at interpreter shutdown no longer tries to start a thread.
  Calls that time out or stop reading discard outstanding replies.
- A missing link's placeholder is ready to rebind as soon as it appears in the field.
  A reader could previously call `rebind()` before the handler was attached.
- State fetches accept different versions of the owner's type and its bases, using the
  same identity comparison as discovery. Unrelated types still get a `wrong type` reply.
- Python finds editable distributions whose import name differs from their project name
  when a recorded `.pth` path points to the module. Explicit `synq_type_id` still wins.
- The Python migration guide describes raw Zenoh access on the shared session.

### Improvements

- The Rust session driver now delivers Python changes and calls without a
  separate Python pump thread. Blocking callers can receive replies directly.
  Nested calls can use the same TCP connection while the handler waits.
  The driver reuses its Python thread state across callbacks and releases the
  GIL between deliveries.

- Python remote calls reuse method signatures and resolved annotations. Async callers now
  wake on replies without borrowing a thread for each item. Blocking calls with only a
  send hook wait directly for their replies.
- Python raw calls and replies pass immutable bytes to Zenoh without staging them in Rust
  vectors and release the GIL while sending. Watches and gets build Python bytes once per
  message. Raw handlers decode one query per call.
  `scripts/bench_raw.py` measures RPC latency and transfer rates over loopback TCP.

### Tests

- `make perf` measures RPC latency across two processes on TCP loopback.
  Pull requests compare release builds against the base on the same runner,
  report median and p95 changes, and retain the individual samples.
  The report shows the change between the displayed medians alongside the
  median of the paired changes used to flag regressions.
  Use `PERF_ARGS="--stream-gap-us 8"` to add a separate Python-paced stream on
  both builds. The original stream always runs without pauses.
  `PERF_ARGS="--trace-stream trace.json"` runs fresh peers after timing to
  locate stalls before, between or after the 64 replies. Each trace pairs
  owner and caller timestamps in nanoseconds from the same monotonic clock.
- Python coverage uses the interpreter monitor to include Rust-created threads.
  Tests exercise nested RPCs over one connection and shutdown during a callback.
- The three-peer write test waits for the direct subscription between mirrors.
  The refused-link test connects its signal before the initial state arrives.
- Shell completion tests capture the completed line before clearing it on exit.
- The zsh completion failure report can reuse its test directory so the original
  assertion remains visible.

## 1.0.0rc2

Install the candidate with `pip install spirisynq==1.0.0rc2` or `npm install spirisynq@next`.

### Features

- **Callbacks off the network thread.** `Session(executor=...)` (by default, a thread pool of
  the session's own) or `Session(loop=...)` (an asyncio loop) is where field changes, signals and
  callbacks are delivered. Each object's changes arrive one at a time, in order; different
  objects' run in parallel on an executor. On a loop, a field changes only between awaits, as in
  TypeScript, and `async def` remote methods run there too; plain `def` ones run on the
  executor. SpiriSynq's own threads never run user code, so a slow callback holds up only its
  own object. This replaces the single network thread, which every callback held up: 20 objects
  whose handlers take 2 ms each now get about 7,500 changes a second, up from about 450, with
  trivial handlers as fast as before. A session warns, once, when a field of a loop session is
  set off its loop. A remote call still runs after the changes that reached the owner before
  it, and calls still run concurrently. `Session.wait` now takes the object it waits on.
- **`class_from_schema`**, in `SpiriSynq.schema`: a syncable class built from a type's schema,
  for a project that didn't declare the type. It has the schema's fields, with their types,
  defaults and settings, its remote methods to call, and its WASM code, and serves the schema
  unchanged; `links=` gives the classes of linked types. It can't own an object whose remote
  methods it has no code for.
- **`synq schema export`** writes the schema of every syncable type a project's modules or
  packages declare, one `<Type>.schema.json` each, with all its WASM code: types they only
  import, and classes built from schemas, are left out. `--check` writes nothing and fails,
  listing each file that differs or is missing, to keep exported schemas current in CI. A file
  already current is left alone. `SpiriSynq.schema` gains `declared_types`, `schema_text` and
  `read_schema_text`.
- **`synq schema generate --lang python|ts`** writes a module per schema file, which embeds the
  schema and builds the type from it, with a `.pyi` stub beside each Python module that gives
  type checkers its fields and methods. A link is typed by the generated type it links to; links
  to types without a schema among those given are warned about. `--check` works as for
  `schema export`. The generator is the Rust core's (`spirisynq_schema::generate`), so every
  language's command line writes the same modules.
- **`classes_from_schemas`**, in `SpiriSynq.schema`: classes built together from types that
  link to each other, so none has to be built before the others. In TypeScript,
  `synq.fromSchema` takes `links`, each through a function, so modules can import each other.
- **Field settings travel in the schema**: `x-priority`, `x-reliable`, `x-ignore-incoming` and
  `x-lazy` on a property, when they aren't the defaults, so a type built from the schema handles
  each field as its declaration says. They were left out before.
- **`synq zenoh serve`**, a zenoh peer for browsers to connect to, over a WebSocket by default
  (`ws/0.0.0.0:10000`; `--listen` for others, `--config` for zenoh's configuration). It finds
  the rest of the network as any SpiriSynq process does, and routes for its browsers.
  `_core.Node` takes `listen=` to replace where a configuration listens.
- **A slow handler skips to the latest value.** A field's change waiting for its object's
  handlers is dropped when a newer one for that field arrives, so handlers that can't keep up
  see the latest value, in order, instead of falling further behind. Remote calls, liveliness,
  bad data and fields with their own `after_receive` are never dropped, and a call still sees
  every change that came before it.
- **`async def` signal handlers.** A handler connected to a field's signal, or to
  `synq_signal_alive` and the rest, can be `async def`. Delivered on a loop, it starts as a task
  there and runs beside later changes; on an executor, it runs to the end before the next
  change. SpiriSynq gives psygnal its own way to run them, unless the program gave it one. An
  `async def` `@on_change` method now raises `TypeError`, where it used to never run, without a word.
- **`as_async()` for everything that waits on the network.** `Cls.from_topic.as_async(...)` and
  `obj.synq_rehydrate.as_async()` await, as remote methods' `as_async()` already did, so loop
  code needn't block its loop. A blocking call's `before_call` and `after_call` hooks now run on
  the calling thread, in an event loop of their own, not on a SpiriSynq thread; only a blocking
  call made on a running loop still sends them to one.

- **Every peer applies every write.** Any process can set a field, and every process following that
  field's key takes the write in the order it arrives: the authoritative object is no longer a
  referee for writes. What its callbacks change is published as usual, so an owner that clamps or
  rejects a value publishes its own; a value it was given isn't put out again, because every process
  that could hear it already has it. A field marked `x-ignore-incoming` stays the owner's alone, on
  owners and mirrors alike. Peers keep exchanging fields when the owner's process is out of range;
  remote method calls still fail there. 1.0.0rc1 sent every write through the owner instead: see
  "Every peer applies every write" in the design document.

- **The npm package has a command line.** `npx spirisynq schema export MODULE...` writes the schema
  of every type a module exports, and `npx spirisynq schema generate SCHEMA... --lang ts|python`
  writes the modules those schemas describe. Both take `--out DIR` and `--check`, and both write
  byte-for-byte what `synq schema export` and `synq schema generate` write: `ts/test/cli.test.ts`
  runs the shipped command against Python's on the same schemas and modules, and compares them.
- **A TypeScript field can send and read its own sample.** `.hooks("image", { beforeSend,
  afterReceive })` gives a field code at each end of the trip. `beforeSend(self, image, sample)` sends
  bytes as they are with `sample.send(payload, { encoding, attachment, qos, reliability })`, or the
  usual way with `sample.sendValue(value)`; it sends once, and a hook that sends twice, or returns
  without sending, is refused by name. A field with `afterReceive(self, sample)` is marked raw in the
  core's settings, so this copy gets the sample as it crossed, with `payload`, `encoding` and
  `attachment`; `sample.decode()` reads one written the usual way and refuses another encoding.
  What a hook returns is what the copy holds, and a sample that fails to read is reported on
  `onBadData` instead of applied. The bridge gained `sendValue` and `yamlDecode`, and `sendRaw` takes
  this sample's `priority` and `reliable`. Hooks written in WebAssembly follow in their own ticket.

- **An on-demand field works in TypeScript.** A field declared `.onDemand()` travels only to the copies
  that asked for it: `await mirror.synq.subscribe("frame")` fetches its last value and follows the owner's
  writes, and the function it returns lets go. An owner can write one, which the core sends out only while a
  subscription is held; TypeScript names these fields by their member name, and the `@` their key carries
  stays between the binding and the core. `ts/test/session.test.ts` checks both directions against Python,
  including that a mirror which has not subscribed keeps the default until the next write.

- **Raw remote methods and call hooks reach TypeScript.** `.remoteRaw("snapshot", { run,
  beforeCall, afterCall })` carries samples instead of values: `run(self, query, args)` reads the key
  the call arrived on, with its selector parameters, payload, encoding and attachment, and answers
  with `Reply` objects of its own - `new Reply(payload, { encoding, attachment })` for bytes as they
  are, `Reply.encode(value)` for one written the usual way. A caller's `beforeCall(self, call, args)`
  sends the call once, either `call.sendArgs(args)` or a sample of its own through
  `call.send({ payload, parameters, encoding, attachment })`, and a method's key template takes its
  placeholders from the arguments, as Python fills them. `afterCall(self, replies)` reads each reply
  as a sample and yields what callers see. An ordinary `.remote` takes both hooks too. The bridge
  gained `callRaw`, `replyRaw` and `yamlEncode`; a raw method declared with no code at all, or with
  WASM code, is refused by name.

- **A struct's fields have hooks too.** `synq.struct(...).hooks("data", { beforeSend, afterReceive })`
  gives one member of a struct code at each end of the trip, and it runs wherever that struct is used. A
  hook's `self` is the struct that holds the field, so a JPEG can name its own quality in the sample it
  sends; the binding resolves a nested path such as `jpeg/data` to that struct, and marks the field raw in
  the core's settings at any depth. A frozen struct refuses hooks: its fields travel as one value, so none
  has a key of its own to hook. `ts/test/hooks.test.ts` checks both directions against Python on a field
  that is on demand as well, and shows a copy without hooks getting its bad data at the nested path.

- **Links in TypeScript follow, hold and rebind.** A field declared `t.link(Type)` takes the object
  itself, a `Link` or nothing, on an owner and on a mirror, and what crosses is the target's topic. A
  mirror follows each link by default: one mirror per target, shared at any depth and inside lists and
  maps. While a new target is fetched the field holds the object it had, so a reader never sees a bare
  link between two objects; a link nobody answers reads as `ObjectNotFound`, which carries the topic,
  and its `rebind()` puts the mirror in the field the placeholder sat in, as Python's does. A copy made
  with `{ followLinks: false }` keeps `Link`s instead, and `resolve(Type)` mirrors one when code asks.
  A type that links to itself works, so a tree crosses in both directions. A link to an object of
  another type is followed like any other, in both languages: #388893e holds the check the guide asks
  for. `ts/test/links.test.ts` checks every case against Python on types both copies declare.

- **Bad data about a refused link reaches the object that holds it.** The core already refuses a
  state fetch of another type; now the copy that followed the link passes the owner's reason to
  `synq_signal_bad_data` / `onBadData`, at the path of the field the link sits in, and that field
  holds a placeholder you can `rebind()`. A target that simply never answered is not bad data: it
  stays a placeholder, and nothing is reported.

### Fixes

- **A generated TypeScript module imports its neighbours by a path Node can read.**
  `synq schema generate --lang ts` writes `from "./Other.js"`. Without the extension, Node's ESM
  and `--moduleResolution nodenext` resolve nothing.
- **A TypeScript owner puts a write it received once.** An owner sent every value that reached it back
  out again, so one change sounded twice on its key. It applies what arrives in place; what its own
  callbacks change is published, as before.
- **An owner with an on-demand field builds.** The core gives such a field no publisher, so
  `own()` failed with `no field`; the owner leaves it unset, and writing one says that its value
  travels as samples, which needs field hooks this version hasn't got. Subscribing from an owner
  answers `only a mirror can do this`, as the core says.
- **A TypeScript type with an `int64` default declares itself.** Its schema went out through
  `JSON.stringify`, which refuses a big integer, so the core never saw the type and every object
  failed. The schema now goes out as SpiriSynq's own JSON text.
- **An owner's callbacks wait for its first values.** Building an owner published the values it
  starts with and ran its `onOwner` handlers over them; a Python owner runs none until a write
  comes. Signals wait too.
- **A schema property that isn't an object reads as a field of anything.** `synq.fromSchema` failed on a
  property written as `true` or `false`, the boolean schemas JSON Schema 2020-12 allows: `TypeError:
  Cannot use 'in' operator to search for 'default' in true`. Python's `hint` reads those as `Any`; the
  TypeScript reader now reads them as a field with no kind instead of failing.
- **A session opens with psygnal 0.17.** `AsyncHandlers` gained the `close()` method psygnal 0.17
  added to what an async signal handler must provide. Without it, a fresh install of SpiriSynq (which
  resolves psygnal 0.17, where the lock file has 0.15.1) failed at the first `Session(...)`: psygnal
  says "Can't instantiate abstract class AsyncHandlers." SpiriSynq works with 0.15.1 as before.

- **A remote method's key starts with `@`**: `<topic>/@<method>`, or `<topic>/@` and its key
  template filled in. Zenoh's wildcards never match a chunk that starts with `@`, so a query
  reaches a method only when it names it: `**/@arm` calls every `arm`, but `**` or `robot/**`
  calls nothing, and zenoh never delivers those queries to a method at all. The built-in queries
  keep their keys. This changes the wire protocol: a caller that builds keys itself, such as
  `synq topic call` (`./robot/@arm`) or raw zenoh, writes the `@`. An `x-key` that starts with
  `@` is refused, and so is a method whose key is an on-demand field's. `guard=False`
  (`x-unguarded: true`) drops the `@` from a method that's safe to run from any query, such as a
  health check: every wildcard that matches its key reaches it, `**` included.
- **`session.as_default().__enter__()` didn't stick**: nothing held the context manager, so Python
  collected it and its `finally` clause put the old default back. A program that sets its session
  once at start-up, without a `with` block, then made objects use an implicitly opened session on
  the host's name instead of the `base_topic=` it asked for. `as_default()` now returns a plain
  object: entered without a block it leaves the session the default, and `with` still restores
  what was there before.

- **`pypi-publish.yml` parses again.** The smoke step's `run:` value began with a quote, which YAML
  refuses, so every run of that workflow stopped before a job started and reported a workflow-file
  issue. It is a block scalar now, and all seven workflow files parse.
- **A refused state fetch reads as a sentence in the log.** The notice for it carries no path, so
  the warning printed `dropped a value for :`. It now says the object's state was dropped. What
  `synq_signal_bad_data` receives is unchanged: `(path, reason)` with an empty path (#f8ca0f7).
- **A refused state fetch says so in Python.** `Cls.from_topic` used to raise `nobody served <topic>`
  whether the owner ignored the request or refused it as the wrong type; it now names the owner's
  reason when there is one, as TypeScript already does (#3686c5e).
- **A link followed from two fields fails in both of them.** One object can point at the same
  topic twice, say from a list slot and a map entry: they shared a mirror, and when its state
  fetch was refused only the field recorded first got an `ObjectNotFound` and reported the
  reason. The other kept the mirror, filled with class defaults - what #388893e was meant to
  prevent. Every field that holds such a link now gets its own placeholder and its own bad-data
  notice, and rebinding fills only the place that asked (#cddf760).
- **A copy this session closed says nobody answers for it, in both bindings.** Python raised the core's
  `TypeError` and TypeScript answered a stale `true`; both now report false, because the handle is gone.
  Field values still read after a close, and an object owned here goes on answering for its topic (#13d5bd1).
- **Rebinding a second field that names one topic reuses the mirror the first rebind fetched.** Python
  opened a fresh copy of the topic for every placeholder it rebound, so one mirror could end up holding two
  live copies of the same object while TypeScript reused one. A copy now holds one mirror per topic, however
  many fields name it (#6833514).

### Improvements

- **A field callback takes the object, not the value.** `@on_change.owner` and `@on_change.mirror`
  handlers are called with one argument: the object. They read what changed from it, so what an
  earlier handler left there is what the next one sees. A handler that watches several fields adds a
  `trigger_field` keyword to learn which one changed; nothing is passed to one that doesn't ask. In
  TypeScript the same handler takes `(self, change)`, with `change.triggerField`. The value was never
  the newest word on the field anyway: a callback that clamps or scales one sees its own write.
  Code written as `def cb(self, value)` now fails at the call, which is what the pinning test does.
  WASM code keeps the old argument list until the core's `on_change_mirror` role drops it (#4340fe2).
- **A TypeScript type names its own id.** `typeId` is part of what a type is, so a page can
  compare what discovery answers with the type it searched for.
- The README describes this release: pip and npm install, one owner and mirror sample per language, both checked against the code.

- **The browser build is smaller.** `ts/build-core.sh` builds the core in a `[profile.wasm]`
  (`inherits = "release"`, `opt-level = "z"`) and then runs `wasm-opt -Oz`: 553,250 bytes, where the
  release profile alone gave 1,090,808. Native release builds keep the default profile.

- **The TypeScript API is checked to type as specified**: `ts/prototype` declares its types and
  compiles the guide's examples with `tsc --strict` (`make ts-prototype`). Three examples
  changed with what it found: a WASM remote method's code is `.remote`'s third argument; a link
  field may hold a `Link`, so code checks before reading the target; and bytes for DOM APIs are
  `BlobPart`s.
- **Design and protocol docs, back from 0.x.** "Design and background" explains why SpiriSynq works
  the way it does: Zenoh with no broker, one authoritative object that confirmed every write
  (1.0 applies writes at every process instead: see Unreleased), a key per field, links,
  liveliness, schemas, YAML, WASM, security through Zenoh's access control, and what SpiriSynq
  leaves to you. "Wire protocol" is 1.0's specification for implementers and debugging: keys,
  payloads, the built-in queries, remote calls and key templates, with captured examples.
- **One guide for every language.** The Python pages are now the guide: language-neutral prose,
  with each example in a tab per language (sphinx-design). Choosing a language switches every
  example, on every page. Writing WASM in Python (mamba, MicroPython, `@wasm.asm`) and moving
  from 0.x stay Python-only pages.
- **TypeScript, specified.** Every guide page has a TypeScript tab: the API of the browser binding,
  ahead of its code. Types are declared with a schema builder (`synq.type(...).fields(...)`,
  `.remote(...)`, `.onMirror(...)`…), which TypeScript infers static types from, and WASM code is
  a plain function shipped as its source (`wasm.js`). "Languages" compares the two full
  languages.
- **One declaration per type, shared as schemas.** A type is declared once, in one language;
  every other project uses its JSON Schema. The new guide page "Sharing types between projects"
  specifies the build-time flow: `synq schema export` (and `spirisynq schema export` for
  TypeScript) writes each declared type's schema, with all its WASM code, and `--check` keeps the
  files current in CI; `schema generate --lang python|ts` writes a module per schema that builds
  the type from it, typed for each language's checker. `class_from_schema` and `synq.fromSchema`
  build a type from a schema.

- **A page downloads only what a page runs.** `ts/build-core.sh` builds two bundles of the core:
  `ts/pkg` (544 KB) for the browser, without the generator, and `ts/pkg-gen` (612 KB) with it, which
  is what the command line runs. The generator is the Cargo feature `gen`, on by default and off for
  the browser build.
- **The TypeScript pages say what this version does.** The getting-started page names what the
  package holds and where its WebAssembly sits, and documents `synq.open`'s `wasm` option for a page
  that can't fetch the engine next to its glue; Node runs the package too, which is where its own
  command line and tests run. The chaining section says what a TypeScript pending call does today: it
  has no `pipe` member. `rust/ARCHITECTURE.md` records what the binding covers, what it leaves out and
  which ticket owns each gap, and names the calls and notices at the page boundary.
- **A state fetch says what type it wants.** A mirror's full-state fetch carries the `$id` it was
  opened for. An owner of another type answers `wrong type`, naming both ids, instead of its values:
  a link to an object of the wrong type no longer fills a mirror with fields that object doesn't have.
  Nothing reaches a bad-data handler yet; #388893e holds reporting it at the field the link sits in.
- **The protocol page names the type a state fetch asks for.** `sr_rehydrate` carries
  `type=<the $id wanted>`, and an owner of another type answers `wrong type` with no field
  values: a binding written from the page now knows to check (#ae626c9; the behaviour landed in
  6166ff6).
- **A wrong-type link says what it leaves behind.** The guide now states that the owner refuses
  the state fetch, so nothing arrives, the bad-data notice reaches the object holding the link at
  the field's path, and the field holds a not-found placeholder (#8743d09).
- **The guide says what two fields naming one link topic do.** One object can point at the same
  topic twice, from two fields or from two entries of one list. `docs/guide/nested_objects.md`
  now says the state is fetched once for that topic, that every place holding such a link gets a
  placeholder and a bad-data notice of its own, and that rebinding fills only the field that
  asked (#7ffe58f, following `ece9970`).
- **The guide says what a followed link holds when its target goes away.** The field keeps the
  mirror and the values it last had, the copy reports that nobody answers for that object, and
  nothing fetches the state again by itself (#53a188b).
- **The guide says what `alive` answers about.** It speaks for the topic key, not for the copy: an
  object of another type can revive it while the values stay those of an object that closed, and only a
  placeholder has `rebind`. Asking again is the supported way to reach whatever holds the topic now
  (#4f9dcbb).

### Tests

- The TypeScript JPEG test waits for its publisher to see the Python subscriber.
  The test peer keeps samples that arrive while it reports an earlier batch.

- Check WASM job arguments, JSON conversions, byte and integer key marks, and both
  text and binary sources at the 16 KiB inline limit.

- Check owner handover and fetch retries when liveliness tokens disappear. Verify that
  on-demand reads omit unrelated replies on the wire and that YAML keys,
  mapping values and tagged collections count toward the nesting limit.

- Exercise wildcard boundaries, pending requests and listener changes on disconnect,
  and Python stub generation for nullable links and tagged structures.

- **The pty tests wait for the shell, not the clock.** `type_into` read for a fixed 1.5 seconds
  after each Tab; on a loaded runner the completion server was still answering, so the keys raced a
  redisplay and two bash cases failed only in CI. It reads until the shell goes quiet instead, with
  a cap of eight seconds per key.

- **The fixtures say when they went stale.** `npm test` runs `fixtures:check` first: it exports the
  peer modules' schemas and fails if a committed fixture or a generated module differs from them.

- **Modules built from schemas run against Python.** `ts/test/generated.test.ts` mirrors and owns
  the inventory types of `ts/test/peers/inventory.py` over a real WebSocket: fields both ways, a
  link followed with the module it imports, a method whose key comes from a parameter, and a
  stream. A type whose methods have no code can't be owned, in either language.
- **Discovery is tested against Python's objects.** `ts/test/discovery.test.ts` finds topics by
  type, by a type one extends, and by prefix; an object that stopped answering drops out, and a
  mirror adds no entry of its own.
- **A copy says what it can't read.** session.test.ts puts a sample in another encoding and one that won't parse: the copy names
  the field, gives its reason and keeps the value it had.
- **Two links in one list follow their own owners.** Each link in a list follows its own owner, so two entries of one type don't share a mirror.
- **The engine has two ways to be found.** `ts/test/core.test.ts` loads the core from bytes; `ts/test/coreweb.test.ts` fetches it as a
  page does.
- **A page and a Python object sync over a real WebSocket.** `ts/test/session.test.ts` keeps a page and a Python object in step through `synq zenoh serve`.
- **Values and the wire form are tested without a network.** `ts/test/values.test.ts` checks every kind against the wire form with no network: defaults,
  bytes, big integers, sets, maps, links and structs.
- **A schema reads and writes the same way in both languages.** `ts/test/types.test.ts` compares a TypeScript type's schema with `synq schema export` output for
  the same Python class.
- **A page behind a serving peer is tested in Rust.** `spirisynq-web/tests/ws_serve.rs` drives a page over a real WebSocket against `synq zenoh serve`.
- **The Python peer of the TypeScript tests reports what happened.** `ts/test/peers/peer.py` names the field it changed, so a failing test says what the peer saw.
- **`tests/core/test_generate.py`** calls `_core.generate_schemas`, so the extension's own
  coverage gate measures it.
- **Writes between peers, and an owner's own `x-ignore-incoming` fields**, at the core and over
  zenoh: peers applying each other's puts, one put per write, and an owner's clamp winning.
- **A test run that starts with SIGINT ignored installs a handler**, so the Ctrl-C tests pass
  however the suite was started.
- **The plain-put fields test puts until both copies take one**, because zenoh drops a put sent
  before its subscribers are known.

- **The Rust generator answers through one wrapper.** `rust/spirisynq-web/tests/generate.rs` checks
  that the JSON-in, JSON-out wrapper `codegen::generate` gives the same files, in the same order, with
  the same messages as `spirisynq_schema::generate` - including a `wasm` loader's base64 source.

- **The command line reads a module the way the docs say.** `npx spirisynq schema export src/types.ts`
  is what `docs/guide/sharing_types.md` shows: a `.ts` path, which Node 24 runs directly. The test
  gives it one, and both wasm bundles' sizes are recorded in the TypeScript job.

- **The shared-memory tests wait for zenoh's provider.** `Node::alloc_shm` gives up on a provider
  that is still starting after one second. A loaded CI runner reaches that, and both `shm.rs` tests
  panicked there in every run of `rust.yml`. They ask again for half a minute, and the docstring now
  names that third reason for `None`.

- **A completion failure says how the runner's shell cut the line.** The two bash cases that pass on
  this machine and fail on a GitHub runner now print the shell's version, its compspec, its readline
  settings and what `COMP_WORDBREAKS` was while completing - the last is what decides whether a
  topic stays one word - beside the screen, so the difference is in the log to read.

- **A completion failure replays with `set -x`, and a bell is no longer text.** The replay prints
  what our completion function was given (`COMP_LINE`, its word) and what it put in `COMPREPLY`,
  which is the one fact still missing from the runner's log. A bell in the redisplay used to sit
  inside the completed line, so a comparison against it failed although the shell held the right
  text.

- **A box with no shared memory says where it stands.** `shm.rs` panicked on GitHub runners, where
  zenoh's provider never finished opening, as if the feature were broken. It now reads
  `Node::shm_state` (new), which answers in zenoh's own words (`Ready(..)`, `Disabled`, `Error`,
  `Initializing(..)`): a box with none to give prints why and stops, and only a provider saying
  `Ready(..)` that hands over nothing is a fault. Sending a payload already in zenoh's container is
  tested on its own, without shared memory, so what it covers is covered on every box.

- **A page calling its own remote method is pinned.** `ts/test/raw_methods.test.ts` shows an
  ordinary method run by its owner gets no query to read, and a raw one refuses the call: only a
  query carries a sample. The same file checks both caller hooks against Python, in both directions.

- **A struct hook case waits for the sample, not for any record.** The case asked the Python peer
  what its hooks read and took the first answer. An earlier record for that field carries its empty
  default, so under load the payload assert saw `''` where `ffd803` was expected (measured in a full
  run: 106 tests, 105 pass, 1 fail). `pyHooks` now asks until a record has bytes in its payload, and
  the read-back of what Python's `after_receive` made waits for this sample too.
- **One line for zenoh's `_anyke` marker.** A get that accepts replies on any key now writes the
  marker by suffix, since every such get the core sends names the type it wants. The branch for a bare
  marker was unreachable and left one line uncovered in `make rust-test`.
- **A link to the wrong type is pinned in both languages.** Python: mirroring a `Robot` whose
  `camera` link points at a `Tripod` gives an `ObjectNotFound` in the field and one bad-data record
  at `camera`, naming both type ids. TypeScript: the same for a `Yard` pointed at a `Twin`.
- **The un-inspectable callback arm is pinned.** A test hands `_wants_trigger` a C callable and a
  non-callable, the two shapes `inspect.signature` refuses, so the fallback runs again and Python's
  coverage gate holds: 3595 statements, 0 missed (#ebaf16d).
- **A mirror of the wrong type is pinned in TypeScript.** A case mirrors a topic that serves a
  `Twin` as a `Battery`, and reads the owner's refusal off the `TimeoutError`: both type ids, in
  the message and on `refused`. The path existed since 988a13e untested (#27dd610).
- **A refused link inside a collection is pinned in TypeScript.** A mirror of an object Python
  owns gets a list and a map whose links point at another type: each slot holds an
  `ObjectNotFound`, the reason arrives at each field's path, and rebinding is refused again
  (#cddf760). Python matches for a list; its map case is wrong, and that stays on the card.
- **Two links to one topic in one list are pinned in Python.** A field is fetched once per topic
  it names, so two entries of `spares` naming one unfetched topic share a placeholder: both slots
  hold the same `ObjectNotFound`, nobody serving it is not bad data so no notice arrives, and one
  `rebind()` fills both slots (#adfde90, following `ece9970`).
- **A followed link whose owner closes is pinned in both bindings.** A mirror of an object the
  other language owns follows a link, then that owner closes: the field keeps the mirror with its
  last value, says nobody answers for it (`synq_alive` false, `synq.alive` false), and reports no
  bad data. The pin waits on a value that only arrives with state, since a linked mirror stands
  before its fetch ends (#53a188b).
- **A placeholder left by a closed target is pinned in both bindings.** An object at a topic closes
  before any mirror reads it, so a link to that topic ends as a not-found placeholder naming the
  topic; a new owner then takes the topic, and rebinding fills the field with its state (#5862284).
- **A placeholder whose topic is taken by another type is pinned in both bindings.** A target
  closes, the link field holds a not-found placeholder, and another type then serves that topic:
  nothing is refetched or reported on its own, the placeholder stays, and an explicit rebind raises
  the wrong-type reason with both type ids (#93739d7).
- **A kept copy revived by a foreign owner is pinned in both bindings.** A followed owner closes and
  the field keeps its stale copy; when an object of another type takes that topic, liveliness for the
  key comes back, so the copy reads alive again while nothing is fetched or reported and no `rebind`
  exists on it. Today's semantics: #4f9dcbb decides whether a revival must be checked by type
  (#3b70cbf).
- **An orphaned copy taken over by a new owner of its own type is pinned in both bindings.** After
  the followed owner closes, another object at that topic of the same type writes into the copy the
  mirror already has: its values arrive, `synq_alive`/`synq.alive` returns, later puts keep coming,
  and nothing is reported. A restarted device therefore carries on through an existing mirror
  (#7ac6839); a new holder of another type does none of this, which stays on #4f9dcbb.
- **A collection entry taken over by a new owner of its own type is pinned in both bindings.** A list
  entry and a map key that link one topic each keep their own copy across a takeover: after the first
  owner closes, the new owner's values arrive in both, they read alive again, stay the same objects,
  and receive later puts. A collection travels as one value, but each entry watches its own key
  (#cbc5049).
- **A collection entry revived by a foreign owner is pinned in both bindings.** A list entry and a map
  key left stale by a close each watch their own key, so an object of another type taking that topic
  makes every entry read alive again while the values stay those of the object that closed. No notice
  arrives, and no entry carries `rebind` - only a placeholder does (#df16478); #4f9dcbb decides what
  a revival must check.
- **A mirror that writes a refused link is pinned in both bindings.** The write reaches the owner and
  stays a link there; the writer keeps a plain `Link`, not a placeholder, and neither side reports
  anything, because following - which is what refuses - happens on the mirror side of a fetch. A
  mirror opened later does get a placeholder, with a notice in Python and none observable in
  TypeScript, which #577833e records (#72530da).
- **A mirror that writes a valid link keeps the `Link` itself, in both bindings.** The write reaches
  the owner and is stored there as a link; nothing on the writing side follows it, so the field stays
  a plain link until the writer opens the target. A mirror opened later does follow and fetches the
  state. The guide now says this in its own words (#1d8222c).
- **A mirror that writes an entry into a collection keeps the `Link` there, in both bindings.** The
  entry carries no state on the writing side and stays a link, the owner stores it as written, and
  only a mirror opened afterward follows it and fetches the target's values: a collection is not
  special where a write starts (#6880f97). The guide now says this where collections are described.
- **A mirror that writes an object keeps that object in its own field, live, in both bindings.** A
  further put from wherever that object is owned reaches the entry that was written, whether the
  object is a mirror of one owned elsewhere or one owned where the mirror lives, in a list or a map.
  The wire form stays a link, and a mirror opened later follows it (#8f8fdcd). This is how an object
  write differs from a link write, which leaves an inert link behind (#1d8222c).
- **What an object still reports once this session has closed it, in both bindings.** Its fields keep their
  last values, an entry a mirror wrote says nobody answers when that topic's owner goes away (#53a188b seen
  through a written entry), and an object owned here keeps reporting that someone answers for it. What the
  reports of a copy closed here mean is left to #13d5bd1: Python raises the core's `TypeError` there, where
  TypeScript answers with the last value (#23f01b4).
- **A link refused while a copy opens is answered by asking, in both bindings.** The bad-data notice can
  reach nobody, because the follow finishes before a listener exists to hear it. Rebinding the placeholder
  tries the fetch again, and its failure names the type the topic serves and the type the field wants;
  TypeScript also carries that reason on the error as `refused` (#577833e). The guide now says which
  notices reach listeners.
- **A mirror that writes a link into a map field keeps that `Link`, in Python as well.** The entry stays a
  plain link with no state on the writing side, the owner's map reads back as written, and a mirror opened
  later follows the entry and fetches its values. TypeScript already pinned both collection forms, so this
  closes the Python coverage gap #6880f97 left (#0ef7094).
- **Two entries of one map naming one topic share a placeholder, in both bindings.** Both keys hold the same
  placeholder, and rebinding one fills both at once, as two entries of one list already did (#adfde90). The
  guide now says a list or map can hold two links to one topic, and that the entries inside one field share
  their placeholder while separate fields get one each (#4b5bf4a).
- **A followed topic named by several fields is one shared mirror, pinned in TypeScript too.** Three places naming
  one topic hold the same mirror, and one owner put reaches them all; only a refusal leaves each field its own
  placeholder. The guide's sharing sentence now says that (#dc046ec), and #6833514 records what rebinding two
  such fields does in each binding.
- **The revived-copy pins now assert the answer to asking again.** Python's `from_topic` and TypeScript's
  `Type.mirror` both name the type refusal for a topic an object of another type has taken (#4f9dcbb).
- **Rebinding separate fields that name one topic is pinned in both bindings**, with the second rebind adding
  no copy and one subscription serving every place that names the topic (#6833514).
- **Discovery is polled, not read once.** `tests/test_session.py::test_list_topics_finds_objects` asked
  `list_topics` the moment its owners existed and passed only when nothing else ran; under two concurrent
  pytest processes it found no topics. It now waits for both topics to appear, which is what
  `tests/conftest.py::wait_for` says discovery needs (#5f68e35).
- **`has_listeners` is the owner's question, and a closed handle answers nothing.** Python pins that a mirror
  is refused with the core's own words ("only an authoritative object can do this"), and that asking a closed
  owner or copy fails; TypeScript pins the same two cases. Neither test names the exception type, because which
  error a closed object gives is #d50ea77's to decide (#5987683).

### Internal

- Build and smoke-test the macOS wheel on Intel. RC2 omits the Apple Silicon wheel.
  Linux still ships wheels for both x86_64 and ARM64.
- Save the checked npm tarball for the first publication.

- Simplify key overlap checks for trailing wildcards and encode each key chunk after
  splitting multi-chunk arguments. Tests check for overlap in either declaration order.

- **Mutation testing gates release candidates and stable releases.** PyPI and npm require
  all four Docker shards to pass for the YAML, schema and core crates. Run `make mutants`
  locally to check the same code without network access during mutation testing.
- The npm workflow checks both versions before packing and validates the tarball from
  the repository root. Python and Rust test formatting now matches CI.

- **The prose job reads files, not the pull request's diff.** It ran Vale through an action
  whose annotations come from reviewdog, which fetches the diff to decide what to report; the
  API refuses a large one (`406 Sorry, the diff exceeded`), so a branch with a big diff showed
  red as a reporting failure whatever its prose said. The job now installs the Vale release
  nixpkgs ships and runs `make lint-docs`, the check a laptop runs.

- **The wheel smoke test runs where CI puts it.** It takes the `synq` script beside the interpreter
  it is running on (an unactivated venv keeps its scripts off PATH), and the smoke steps name the
  wheel files maturin writes (`manylinux2014_x86_64.manylinux_2_17_x86_64`) and run with bash on
  every platform. All four smoke jobs failed on these three things, not on a broken wheel.

- **The package's own compiler.** `ts/package.json` dev-dependency `typescript` (7.0.2), the version
  the Nix shell carries. CI ran `tsc` from nowhere and the package job stopped before its tests; a
  machine with no global TypeScript now gets the same compiler as one that has it.

- **Words the style checker didn't know.** `glibc`, `musl` and `uhlc` join the Spiri vocabulary;
  the architecture notes say "a method that has a placeholder" and "liveliness", and write one em
  dash without spaces, which is how this project sets them.
- **npm publishing.** `.github/workflows/npm-publish.yml` publishes `ts/` to npm as `spirisynq` from a
  `v*.*.*` tag, with provenance and npm's trusted publishing instead of a token.
  `scripts/check_ts_version.py` keeps the tag, `pyproject.toml` and `ts/package.json` in step (`1.0.0rc1`
  there is `1.0.0-rc.1` here) and picks the dist-tag: pre-releases go to `next`.
  `scripts/check_npm_tarball.py` checks what the tarball carries: entry points, types and the wasm core.
- **Built wheels are installed and used, not just built.** `smoke`, `smoke-musl` and `smoke-sdist`
  jobs put each wheel, and the sdist, into a clean Python 3.13 and use it: import the engine, run
  `synq --help`, and sync an owner to a mirror over loopback TCP (`scripts/smoke_wheel.py`).
  `publish` waits for them. The sdist build now pins the Rust the wheels are built with.

- **`make check` and CI build and test the TypeScript package.** `make ts-build` puts the wasm core
  in `ts/pkg` and installs `ts/node_modules`; `make ts-test` runs the package's tests against Python
  peers; `.github/workflows/typescript.yml` does both, and records the wasm size. `binaryen` joined
  the flake's rust shell for `wasm-opt`, and `ts/package.json` gained `types`, `engines` and
  `repository`.
- **The release is 1.0, and what came before is 0.x.** The docs, the changelog and some code
  comments said "version 2" for this remake and "version 1" for the Python-only releases, v0.1.0
  to v0.6.0. They say 1.0 and 0.x now, and the old docs directory is `docs-0.x/`. The tag of the
  1.0.0rc1 release keeps its own name; only the prose changes.

## 1.0.0rc1

### Features

- **`synq` and tab completion, on the core.** Every command is back: `topic list`, `watch`,
  `bandwidth`, `put`, `rpc`, `call`, `schema` and `rehydrate`, `zenoh info` and `scout`, and
  `meta type_schema`, documented again on a page of their own. `--type` takes a class name or a
  type `$id`; `topic rehydrate` prints the state as one document of fields by path; `topic call`
  sends its arguments as the 1.0 call payload and exits 1 on an error, 2 on no answer.
  `_core.Node` gains what they need beyond the engine (`put`, `watch`, `get`, `routers`), and
  `_core.scout`. The CLI opens its session on first use, so printing a completion script opens
  none.

- **On-demand fields, for streams such as camera frames.** `<field>_on_demand = True` puts a
  field on the key `@<field>`, which zenoh's wildcards never match. Mirrors receive it only
  after `synq_subscribe(path)` (counted, and fetching the last value), the state fetch leaves it
  out, and the owner publishes it only while someone listens and ignores writes to it. The `@`
  is in the schema, so every binding treats it alike.

- **The Python API, rebuilt on the core.** `SyncableObject`, `SubSyncableDataclass`,
  `@remote_method` and `Session` keep their 0.x shape, and now run on `SpiriSynq._core`:
  - Fields are converted to the core's values guided by their annotations (`SpiriSynq.values`):
    dataclasses travel as tagged mappings, syncable objects and `Link`s as `!Link`, and a class
    can say how it travels with `synq_to_value` / `synq_from_value`.
  - Schemas are the 1.0 format (`$id`, `x-bases`, `x-remote-methods`, `x-link`, `x-sync`,
    `x-wasm`). A class outside a PyPI package needs `synq_type_id = "<uuid>:<version>"`.
  - Field settings (`<field>_qos`, `_reliability`, `_ignore_incoming`, `_lazy`) take presets
    from `SpiriSynq.qos`; `<field>_before_send` / `<field>_after_receive` give a field its own
    encoding.
  - `@on_change.owner` and `@on_change.mirror`; signals on `events`; `synq_signal_bad_data`,
    `synq_signal_alive`, `synq_signal_listeners`; `synq_alive` and `synq_has_listeners`.
  - Remote methods: generators, `async def`, `as_async()`, key templates, a `Query`
    parameter, `before_call` / `after_call` hooks, `@remote_method_raw`.
  - Links: a mirror follows them to mirrors of their targets, or holds an `ObjectNotFound` it
    can `rebind()`; `follow_links=False` keeps `Link`s.
  - `@wasm.python` (MicroPython), `@wasm.lua`, `@wasm.javascript`, `@wasm.wat` and
    `@wasm.module`, for properties, methods, mirror callbacks, field hooks and caller hooks.
    Not yet: `@wasm.mamba`, `@wasm.asm`, WASM code on the owner, and `.pipe()` call chaining.

- **`spirisynq-yaml`, the first Rust crate of the 1.0 core**: the strict YAML 1.2 subset the wire
  uses, with one parser and one canonical writer for every language. Scalars are typed by YAML
  1.2's JSON schema plus `.inf`/`-.inf`/`.nan`, so `on`, `yes` and `0755` are strings. Anchors,
  aliases, `---`, multiple documents, collection keys, duplicate keys, empty values and every
  tag except local ones and `!!binary` are rejected.

- **`spirisynq-schema`**: reads a type's JSON Schema and works out its key plan, the exact keys
  each field and remote method uses. That includes the per-field keys of nested dataclasses,
  key templates that use `percent-encoding` with one encoding per value, and the link
  targets each field may hold. It also reads type ids (`urn:pypi:`, `urn:uuid:` or any URI;
  identity ignores the version) and `x-wasm` entries, checking inline code against its hash. It
  rejects schemas whose members answer overlapping keys, or that claim the `sr_` keys
  SpiriSynq reserves. It also checks topics, and gives each type id a versionless key chunk for
  discovery.

- **`spirisynq-core`, the engine**: authoritative objects and mirrors, field publishing with
  change detection, writes from mirrors confirmed by the owner, echo suppression, nested
  dataclasses synced field by field, custom (raw) encodings, lazy fields and listener reports,
  liveliness, full-state fetches, remote calls with key templates, raw methods and raw replies,
  discovery and schema fetches. A mirror opened before its owner, or while the owner is still
  starting, fetches the owner's state again once the owner's token appears. Wildcards in a query
  stand for the topic part only: `**/set_limit` calls every object's `set_limit`, each owner
  answering on its own key, while `**` alone reaches nothing. It does no I/O, so it runs the same over zenoh, in the browser
  and in tests; payloads pass through it uncopied, ready for zenoh's shared-memory transport.
  The 1.0 wire protocol is in `rust/ARCHITECTURE.md`.

- **`spirisynq-zenoh`, the engine over zenoh**: a `Node` owns a zenoh session and an engine,
  with one driver thread between them. Puts carry `SourceInfo` for echo suppression and owner
  checks; zenoh's timeout replies end a call as cut short rather than failed. Shared memory is
  compiled in: large messages go through it with one copy, and `Node::alloc_shm` gives a buffer
  to write into for zero-copy, working around a zenoh 1.10 bug that freed such buffers in
  flight.

- **`SpiriSynq._core`, the engine in Python** (`spirisynq-python`): a PyO3 extension module
  with a `Node` per zenoh session, the engine's methods, and its notices as Python classes.
  Field values convert straight to Python values, with no YAML on the Python side. The
  package is now built with maturin instead of hatchling. Building it from source needs a
  Rust toolchain. The Python API isn't rebuilt on it yet. 1.0 replaces 0.x in place.

- **WASM properties and methods** (`spirisynq-extism`): a type's `x-wasm` code runs on Extism,
  sandboxed and limited to 1 s and 64 MiB per call, with WebAssembly text (`wat`) or compiled
  modules (`wasm`). Code gets the object's fields and its arguments as JSON, and reads and sets
  single fields through host functions. What a method sets is published as `set_field` would,
  and only once it succeeds; a property can't set fields. In Python, `_core.Node.run_wasm`.
  Building the Rust core now needs Rust 1.96 or newer.

- **Python, Lua and JavaScript code in WASM**: the `python`, `lua` and `javascript` loaders run
  source in bundled interpreters, MicroPython 1.29, Lua 5.4.9 and QuickJS-ng 0.18, compiled to
  WebAssembly (572 KiB gzipped together). The entry function is called with `self` first; `self`
  reads and sets fields. Every call starts from a fresh instance, in about half a millisecond.
  The interpreters are built from pinned sources with Nix (`make interpreters`), reproducibly,
  and committed; CI checks a rebuild matches.

- **Field hooks in WASM**: `on_change_mirror`, `after_receive` and `before_send` run from a
  type's `x-wasm` in every loader. An `on_change_mirror` changes only that mirror's copy, and
  may watch several fields, given the one that changed. An `after_receive` gets the sample
  (`payload`, `encoding`, `attachment`, `decode()`) and returns the field's value; a
  `before_send` gets the value and sends it exactly once, raw with `send` or the usual way with
  `send_value`. A field with either has its own encoding in every process. A field or remote
  method can have only one hook of each other kind.

- **Caller hooks in WASM**: `before_call` and `after_call` run from a type's `x-wasm` in every
  loader. A `before_call` gets the caller's arguments and sends the call exactly once, with
  `send_args` or raw with `send`; raising sends nothing. An `after_call` is a generator over the
  call's replies, which reach it as they arrive, and yields what the caller gets; an error reply
  is raised in the code as `RpcException`, and reaches the caller as it is if the code doesn't
  catch it. A method with an `after_call` always has its replies raw. The time limit on code no
  longer counts time spent waiting for a reply.

- **`SpiriSynq._core` runs the WASM hooks by itself**: field and caller hooks run as values and
  calls pass through the `Node`, and an `after_call`'s results arrive as the call's `Reply`
  notices. `Node(config, wasm_timeout=…, wasm_memory_mib=…)` sets the time and memory limits on
  code.

- **Bytes are bytes in code**: a `bytes` value reaches Python code as `bytes`, JavaScript as a
  `Uint8Array` and Lua as a string, in a field, an argument, a decoded sample or reply, typed or
  not, and the language's bytes go back out as bytes. A string from Lua is its own bytes where
  the schema says bytes; one that isn't UTF-8 is bytes anywhere. Text where an `anyOf` allows
  bytes or text stays text.

- **Integer keys stay integers**: a `dict[int, …]` field's schema says `x-key-type: integer`, with
  `propertyNames: {pattern: "^-?[0-9]+$"}` for validators that don't know that keyword. WASM code
  gets integer keys as integers in Python and Lua (JavaScript's keys are strings), and what it
  hands back has integer keys where it used them or the schema says so, so `weakest_cells` in
  the WASM docs returns `{3: 3.52, 1: 3.69}` as promised. Code compiled to WebAssembly learns
  where bytes and integer keys are in its JSON from the new `marks` host function and the
  input's `"marks"`, and marks its own with `mark`.

- **WASM code is fetched by its hash**: an owner leaves code over 16 KiB out of the schema it
  serves, and serves it at `<topic>/sr_code/<hex digest>`. A mirror fetches the code its schema
  leaves out, checks the hash, and keeps it for every object of the session; until it arrives,
  running that code fails with `CodeNotFetched`.

- **QoS for one value**: a field's `before_send` can send a value with other settings than
  the field's: `sample.send(..., qos=qos.data_high, reliability=qos.reliable)`, and the same on
  `sample.send_value`. For video, a keyframe can go reliably among frames that may drop.
  `_core.Node.send_raw` takes `priority=` and `reliable=`.

### Fixes

- The aarch64 manylinux2014 wheel builds: `ring`'s assembly needs `__ARM_ARCH`, which that
  image's cross compiler doesn't define.

- **`Session.fetch_schema` asks again until its timeout**, as `from_topic` waits for an owner:
  an owner that just appeared may not be reachable yet. `from_topic_untyped` and the CLI's
  `topic schema` and `rpc` wait with it.
- **A handler on a mirror's signal can set another object's fields.** Applying a change to a
  mirror (and running a mirror callback) set how changes apply for the whole thread, so an owner
  written from such a handler did not publish. It's now per object.
- **An untagged value in a union goes to an untagged member first**: a plain topic string in a
  `RootFrame | Link | str` field stays a `str`, rather than becoming a `RootFrame`. A tagged
  primitive still takes an untagged value when nothing else in the union does.

### Improvements

- **A page on moving from 0.x** (`docs/python/migration.md`): type identity, values without a
  registry, codecs as field hooks, field settings, signals, links, remote-method hooks, sessions
  and the command line, each with its 0.x form beside its 1.0 one.

- **The docs say what isn't in 1.0.0rc1**: `@wasm.mamba`, `@wasm.asm`, WASM code on the owner
  and `.pipe()`, with what to use meanwhile (`@wasm.wat` for WebAssembly text). Raw methods'
  replies and `list_topics` are described as they work. Document revision 0.3.

- **`Position`, on the core**: an owner follows its parent through a mirror of it, as a
  `Position` (so a parent of a subclass type works), and loses its pose while the parent's owner
  is gone. `Pose.from_plain` is gone with 0.x's untyped state fetch. The unused example
  `robot.py` and `examples/timeserver.py` are removed. Every test runs again, the stress test
  included.

- **The docs are organized by language tier**: Python, the tier-1 language, has its own
  section (`docs/python/`); a page on the other languages says what tier 2 (Rust, TypeScript
  and C/C++) can do and where each binding stands; type identity and schemas are reference.

### Tests

- **The Rust core must keep 100% line and function coverage.** `make rust-test` and the new
  `Rust` workflow fail below it. `spirisynq-yaml` has 58 tests, including property tests that
  everything written reads back equal and that the parser never panics on arbitrary input.
  `spirisynq-schema` has 47, including property tests that every key built from a template
  decodes back to the same arguments. `spirisynq-core` has 91, run over an in-memory network
  that connects several sessions as zenoh would. `spirisynq-zenoh` has 21, over real zenoh
  sessions on loopback TCP, shared memory and zenoh failures included. `spirisynq-extism` has 34:
  a WebAssembly plug-in that uses every host function, past its time and memory limits
  included, and each interpreter's values, bytes, integer keys, errors, sandbox, field hooks and caller hooks, the docs'
  MicroPython examples among them. `SpiriSynq._core` has 52 Python tests in `tests/core`, which also measure the
  extension module's Rust coverage.

### Internal

- **The 0.x dependencies are gone**: `eclipse-zenoh`, `deepdiff` and `pyyaml` (now only a dev
  dependency, for the tests).

- **`ruff format` leaves the docs alone.** ruff 0.17 formats code in Markdown, which rewrote
  the docs' fragments (a method shown indented, as in its class) as module code.

- **Wheels for every platform SpiriSynq can build**: releases now publish abi3 wheels (Python 3.13 and
  up) for manylinux2014 and musllinux on x86_64 and aarch64, macOS on Intel and Apple Silicon,
  and Windows x64, plus an sdist that builds with Rust 1.96 or newer. A pre-release tag such as
  `1.0.0rc1` publishes too, and pip and uv only install it when asked. Pull requests touching
  the Rust code or the packaging build every wheel without publishing.

- **The flake builds the Rust side too**: `packages.<system>.interpreters` builds the bundled
  interpreters, and `nix develop .#rust` gives the toolchain `make rust-test` needs (Rust 1.99,
  cargo-llvm-cov, LLVM 23). Its nixpkgs pin moves to nixos-unstable of 2026-11-11.

- **The docs specify SpiriSynq 1.0**, a Rust core with Python as a binding over it, written ahead of
  the code as the specification it has to meet. They cover objects and field settings, links,
  liveliness, methods and remote methods (key templates, hooks, raw methods, call chaining),
  callbacks, WASM (MicroPython, mamba, Lua, JavaScript, inline WebAssembly) and type identity.
  The 0.x docs move to `docs-0.x/` for reference and are no longer built. `rust/ARCHITECTURE.md`
  records the design decisions behind them.

- **Follows the Spiri project template** (SpiriProjectTemplates v0.5.0): the docs are a
  controlled document published to GitHub Pages with a PDF per release, CI lints, tests and
  builds the docs, and the PyPI workflow is now `pypi-publish.yml`. Lint findings in the
  existing code are not fixed yet.

## v0.6.0

### Features

- **Points: a `Pose` without an orientation.** `Pose(offset, orientation=None)` is something
  with a place but no facing, such as a region of interest, instead of one that falsely
  faces along its parent's axes. A point child composes to a point; under a point, a child at
  a zero offset is a point at the same place, and any other child's pose is None, since a
  point has no axes to offset along. The default orientation is still the identity.

## v0.5.0

### Features

- **Tab completion from a background server.** `synq completion bash|zsh|fish` prints a
  completion script. It completes topics one chunk at a time (including `./`), type tags,
  `topic call` methods, and their `key=value` arguments, with values taken from each
  parameter's type hint (enum/`Literal` members, `true`/`false`, `null`, the default). The
  script talks to `synq _complete-server`, a process that keeps a zenoh session open and
  exits after 10 idle minutes. Without it, Tabs complete topics and tags from
  `~/.cache/spirisynq/topics`. This replaces Typer's `--install-completion` and
  `--show-completion`; a script installed that way keeps working like the fallback.
- **`python -m SpiriSynq`** runs the CLI.
- **`Link`, a reference to another object.** `SpiriSynq.link.Link("myhost/camera")` (or
  `Link.to(obj)`) is sent as `!Link myhost/camera` and described in schemas as a string with
  `x-yaml-tag: '!Link'`. Every session decodes it without registration. Links must be
  absolute topics. `link.resolve(Camera)` fetches a mirror of the target.

- **`Position` is one `pose` value.** `offset`/`orientation`/`accuracy` and the three
  `mount_*` fields are replaced by `mount: Pose` (what you set, in the parent's frame) and
  `pose: Pose` (the root-frame result), each published as one put. Children no longer
  combine a new offset with a stale orientation, and each parent update costs a child one
  recompute instead of three. Breaking for code using the old fields; `fuse_positions`
  skips positions whose pose is unknown.
- **Geodesy for `Position`.** `Offset.from_geodetic(lat, lon, height)` / `.to_geodetic()`
  convert WGS84 to and from ECEF, and `Orientation.ned_to_ecef(lat, lon)` places a local NED
  frame. Body frames are FRD; the module docstring states the conventions.

### Fixes

- **`Position` with an unknown parent.** It used to compose with the identity and publish
  a pose near the root frame's origin; `pose` is now None until the parent's pose is known,
  and goes back to None when the parent is deleted.
- **`Position` under a quiet parent.** A child only heard the parent's later updates, so a
  parent that published once (an EKF origin, say) never placed it. The child now asks the
  parent's `sr_rehydrate` for its current pose. `relative_to` also accepts `./` topics now.
- **Only the authoritative `Position` computes `pose`.** Mirrors followed the parent too,
  and wrote the result back as their own puts.
- **Subclasses registered after their base.** A subclass inherited its base's `yaml_tag`
  and its base's cached `valid_sync_paths` / field types, so once the base had been used,
  the subclass serialized as the base and lost its own fields on the wire. Tags and caches
  are now per class. `sr_metadata`'s type tags also named an unregistered intermediate class
  by its base's tag (`!MavRobot, !Position, !Position`, no `!Robot`); each class now reports
  its own.
- **Private fields and type registration.** `register_type_recursive` walked `_` fields'
  types too, so a field like `_lock: threading.Lock` failed at `sync()`. It now skips them,
  as `valid_sync_paths` and `to_yaml` already did.
- **`load_untyped` on tagged scalars.** A tagged scalar or sequence such as
  `!RootFrame ECEF` raised a `ConstructorError`; it now loads as the plain value.

### Improvements

- **Protocol specification: permissions.** `docs/protocol.md` now says that write access is enforced
  by Zenoh's router-level access control, not by SpiriSynq, and that two authoritative
  nodes on one topic is undefined behaviour.

## v0.4.0

### Fixes

- **`;` in an RPC argument.** A `;` inside an argument value split the Zenoh selector
  parameter, and the call got no reply until it timed out. Argument values are now
  `percent-encoded` for `%` and `;` (client, `synq topic call`) and `percent-decoded` by the
  server; `decode_parameters(query)` does the same for custom `.server()` hooks. This is a
  wire change: a value containing a literal `%XX` sequence from an older client is now
  decoded. A request whose parameters fail to parse now gets `reply_err`, not silence.

## v0.3.0

### Breaking

- **Object schemas are now standard JSON Schema (draft 2020-12), format version 2.** Every
  `sr_object_schema` reply carries `$schema` and `x-spirisynq-schema: 2` and passes the
  2020-12 meta-schema. Changes from the old format:
  - `Literal` becomes `enum`, `X | None` adds `null` to the type, `tuple` uses
    `prefixItems`, sets use `uniqueItems`, `bytes` uses `contentEncoding: base64`, Enum
    classes become `enum` of their values, and unknown classes become `{x-python-type}`
    instead of a made-up `type` name.
  - `required` now lists every field (rehydrate always sends them all). Properties carry
    their `default`.
  - `synq_topic` and `synq_base_topic` are no longer in `properties`.
  - New wire keywords: `x-yaml-tag`, `x-encoding` (codec-encoded fields such as `bytes`
    → `zenoh/bytes`), `x-classes`, `title`.
  - `x-rpc-endpoints`: `parameters` is now a JSON Schema object with `required` and
    `additionalProperties: false`, `returns` is always present (`{type: 'null'}` for
    `-> None`), and generator methods carry `x-generator: true` plus `yields`. The built-in
    `sr_*` callables describe themselves accurately (`sr_rehydrate` returns `{$ref: '#'}`).
  - Docstrings are cleaned with `inspect.cleandoc`, and the docstrings `@dataclass` generates are
    dropped.
- **`synq meta type_schema` prints `{topic, schema}` records**, one per answering object,
  separated by `---`, instead of bare schemas.

### Fixes

- **`sr_type_schema` is served again.** It was lost in the April session refactor, so
  `synq meta type_schema` always reported "No schema found". It's the `sr_object_schema`
  callable mounted at `<topic>/sr_type_schema/<Tag>` for each tag in the class's MRO, the
  same way `sr_metadata/<Tag>` works, so `**/sr_type_schema/<Tag>` gets one reply per object
  of that type, keyed by the object's path.
- **`sr_rehydrate` answered every query twice.** Its `.client()` hook exposed the same
  method under a second attribute, and `sync()` declared a queryable for each. The schema
  also listed a nonexistent `sr_rehydrate_client` endpoint. Both are fixed.
- **The tombstone came from a second publisher.** It had its own entity ID and `source_sn`
  counter, so receivers couldn't order it against the object's field puts or tell whether
  they'd missed updates before it. Each object now has exactly one publisher, declared
  `RELIABLE`. The tombstone is sent through it and continues the field puts' sequence.
  (Field puts go through `session.put()` under the publisher's ID, so the reliability
  setting only affects the tombstone.)
- Schema generation no longer crashes on annotations it can't resolve (for example forward
  references to function-local classes). They're described as "any value."

### Improvements

- **Protocol specification rewritten and checked against the wire.** `docs/protocol.md` now documents
  the three built-in callables and their mount points, the full schema format, wire
  annotations and `x-rpc-endpoints`, plus tombstones, codec-encoded fields, per-publisher
  `SourceInfo`, implementer roles and a checklist. Corrections: RPC parameters are
  `;`-separated (not `&`), `sr_metadata` is also served at the bare key, echo suppression
  compares zid **and** eid, and list-all discovery is `**/sr_metadata`.

### Tests

- `tests/test_protocol.py` checks the specification's wire-level claims with raw zenoh calls. Strict
  `xfail` tests pin the two known bugs (`;` in RPC arguments, Enum fields).
- `tests/test_schema.py` checks every generated schema against the JSON Schema 2020-12
  meta-schema and validates real `sr_rehydrate` payloads against their schema. Adds
  `jsonschema` as a dev dependency.
- CLI tests for `topic schema`, `topic rehydrate`, `topic rpc` and `meta type_schema` now
  assert on the printed output. They previously checked only the exit code, which is 0
  even when nothing answers, and that's how the missing `sr_type_schema` went unnoticed.

## v0.2.0

### Features

- **Relative topics: `./camera` means `<base_topic>/camera`.** A leading `.` chunk expands to
  the session's base topic (see below for how it's chosen), so `./camera` and
  `myhost/camera` name the same object. Accepted by `SyncableObject` constructors,
  `from_topic`, `from_topic_untyped`, `list_topics(prefix=...)`, and every CLI topic argument
  and `--prefix` (`.` needs no shell quoting, unlike `~`). Resolution happens locally; nothing
  changes on the wire. New `Session.resolve_topic()` exposes the expansion.

- **Per-field QoS.** Declare
  `<field>_qos: ClassVar[SynqQoS] = SynqQoS(priority=zenoh.Priority.DATA_HIGH)` on a
  `SyncableObject` to set Zenoh priority, congestion control and express for that field's
  publishes. Assigning on an instance overrides the class default for later publishes without emitting
  an event, at any nesting depth. A nested field's `_qos` goes on the sub-object class that
  declares it, and nested paths without one fall back to the nearest ancestor's `_qos`. Container publishes
  use their top-level field's. QoS is sender-local: never synced, rehydrated or in the schema.

- **Custom publish and receive per field.** `<field>_publish(self, value)` replaces the
  default publish. It yields any number of `PutArgs` dicts: keyword arguments passed
  straight to `zenoh.Session.put`, typed as a `TypedDict` so type checkers catch bad keys.
  Bare `bytes`/`str` also work. Each put carries the publisher's `source_info` so echo
  suppression works, and QoS keys left out come from the field's `_qos`.
  `<field>_receive(self, value, sample)` runs after codec decoding and returns the value to
  apply or `SKIP`. The type check runs on that returned value. Hooks for a nested field go on
  the sub-object that declares it (`Leaf.x_publish` handles `mid/leaf/x`, bound to that
  `Leaf`), with no ancestor fallback. This enables formats like
  progressive MJPEG, where one assignment becomes several chunks at different priorities.

- **Base topic can come from `/etc/spirisynq_base_topic`.** The default base topic is now,
  in order: `SPIRI_SYNQ_BASE_TOPIC`, the contents of `/etc/spirisynq_base_topic`, then
  `socket.gethostname()`. Inside a container the kernel hostname is per-container, so
  objects published from different containers on the same machine ended up under different
  prefixes. Bind-mounting the host's `/etc/hostname` to `/etc/spirisynq_base_topic` gives
  every container the machine's name without overriding the container's own `/etc/hostname`.
  Hosts without the file behave as before.

### Improvements

- **Topics are validated up front.** Object topics and CLI topic arguments are checked with
  `zenoh.KeyExpr` when resolved, raising `ValueError` (or a clean CLI error) instead of
  failing later inside zenoh. `.` anywhere but the first chunk, and `..` anywhere, are
  rejected, since zenoh would otherwise accept them as literal keys.

### Fixes

- **`source_sn` is counted per object topic, not per field name.** `Session.source_info` keyed
  its sequence counter by the relative field path, so every object on a session sharing a
  field name (for example `image`) advanced the same counter, while different fields of one object
  had unrelated counters. Sequence numbers are now monotonic per source entity (zid + eid),
  that is, one counter per object's publisher, matching zenoh's own `source_sn` semantics, so a
  subscriber on `<topic>/**` can use them for gap and reorder detection. `Session.source_info()` no longer takes a `path` argument.

- **The CLI no longer opens two zenoh sessions.** `cli.py` constructed its own `Session()`
  while importing `SpiriSynq.session` already creates the module-level default session, so
  every `synq` invocation started (and joined the network with) an extra, unused session.
  The CLI now uses the default session via `current_session.get()`.

- **RPC replies are keyed by the queryable, not the query.** `@remote_method` handlers (and
  the built-in `sr_*` queryables) replied with `query.key_expr`, so a wildcard query such as
  `**/sr_object_schema` got every reply keyed by the wildcard itself. `synq topic rpc` with
  `--prefix` or no topic therefore reported each topic as `**`. Replies now use the
  queryable's own concrete key. Custom `@method.server()` handlers reply themselves and
  should do the same; the example in `docs/concepts.md` has been updated.

### Tests

- **Fixed racy publish-from-another-session tests.** Several `test_syncable_objects.py` tests
  waited on `obj.synq_publisher.matching_status`, which `obj`'s own subscriber satisfies
  immediately, then sent a single put from a third session that zenoh could drop before a
  route to the mirror existed (~10% failure rate at v0.1.4). They now re-send the
  idempotent put until the mirror reacts.

- `tests/test_qos_hooks.py` covers QoS resolution and its on-wire priority, the hook round
  trip, `SKIP`, type-checking of hook results, and hook-less peers.

## v0.1.4

### Fixes

- **`synq topic list` now separates entries.** Each reply was printed back-to-back with no
  delimiter, making results run together. Every entry now starts with a `---` YAML document
  marker, so the output is readable and parses as a multi-document YAML stream.

- **`synq topic watch --no-truncate` no longer truncates long values.** The watch output
  passed an explicit `overflow="ellipsis"` to rich, which overrides the console's soft-wrap
  setting, so long payloads (for example base64 `!!binary` images) were cut off with `…` even with
  `--no-truncate` or when piped. The ellipsis is now only applied when truncation is enabled.

## v0.1.3

### Features

- **`Session.from_topic_untyped(topic)` mirrors objects without a locally importable dataclass.**
  Discovers field names and wire type tags via `sr_object_schema`/`sr_metadata`, synthesizes a
  matching `SyncableObject` subclass with every field typed `object`, and returns a mirror --
  useful for generic tooling and peers written in another language whose class definitions
  aren't available in this process.

### Fixes

- **RPC schema generation no longer crashes on modules using `from __future__ import annotations`.**
  `get_schema()` used `inspect.signature()` annotations directly, which are raw strings under
  PEP 563 deferred evaluation, breaking `resolve_type()` for any `@remote_method` parameter or
  return type in such a module (for example `SpiriCamera.Camera`). Parameter and return type hints are
  now resolved via `typing.get_type_hints()` instead.

- **`SyncableObject`'s self-echo filter now keys on the specific publisher, not the whole
  zenoh session.** `_zenoh_receive_changes` used to skip a sample if its `zid` matched the
  local session's `zid` -- but a `zid` identifies an entire zenoh `Session`, shared by every
  `SyncableObject` constructed on it. Two objects on the same session (for example an authoritative
  object and a separate mirror subscribed to its topic in the same process) collided: the
  mirror's subscriber discarded the authoritative object's genuine publishes as if they were
  its own echo, so the mirror stopped updating after its initial rehydrate. The
  filter now compares each sample's source against the ids of this object's own declared
  publishers (snapshotted per-instance at `sync()` time), so only an object's actual own
  publish is filtered.

- **`click` is now a direct dependency again.** It was dropped after removing the
  `help-all` command (the only place that imported it directly), on the assumption
  that `typer` always pulls it in transitively. That assumption doesn't hold for
  every `typer` release/resolution, and `uv run spirisynq` / `uvx spirisynq` broke
  without it. Declaring `click>=8.3.3` directly keeps the CLI working regardless
  of what `typer` happens to declare.

- **An answer that keeps the character the shell ate.** A GitHub runner's bash made `mo` the word of
  `host/completion/robot/@mo` - `@` is in bash's default `COMP_WORDBREAKS` - and then removed `@mo`
  when it inserted an answer, because readline doesn't break at `@`: the line ended up reading
  `host/completion/robot/move`, and an answer carrying the whole argument got pasted twice. An
  answer now keeps a character bash broke at that readline doesn't break at, so it replaces exactly
  what the shell removes. Both wrong forms are measured in runs `47546471935` and `47673635648`.

### Improvements

- **`RpcException` now includes the topic in the error message.**
  All raise sites pass the zenoh selector as a `topic` keyword argument, which is
  prepended to the message as `[<topic>]` and also accessible as `exc.topic`.

- **`synq topic call` now includes the topic in RPC error output.**
  The CLI error line reads `RPC error on <selector>: <message>` instead of omitting
  the selector, making it easier to identify which endpoint failed.

- **Server-side RPC errors now log a full traceback.**
  Both error handlers in `_zenoh_callback` use `logger.exception(...)` instead of
  `logger.error(...)`, so the full stack trace is captured in server logs alongside
  the topic that triggered the error.

## v0.1.2

### Bug Fixes

- **Fixed `synq_lazy_publish` never actually suppressing publishes when there are no subscribers.**
  The check used `not self.synq_publisher.matching_status`, but `matching_status` returns a
  `MatchingStatus` object (always truthy), so the guard was dead code. Fixed to use
  `.matching_status.matching` to read the actual boolean.

### Tests

- **Replaced timing sleeps before zenoh publishes with `matching_status.matching` polls.**
  Several tests used `time.sleep()` to wait for subscription routing to propagate before
  publishing a message. The fix polls `obj.synq_publisher.matching_status.matching` instead,
  which resolves as soon as the router has registered the subscriber: no fixed wait needed.

### Internal

- **Replaced `ruamel-yaml` with `PyYAML` for thread-safe serialization.**
  `ruamel.yaml` holds shared mutable state on the `YAML` instance, requiring
  a lock around every serialize/deserialize call and a non-trivial `IsolatedYAML`
  subclass to work around emitter state poisoning and class-level dict aliasing.
  PyYAML creates a fresh `Loader`/`Dumper` instance per call, so there is no
  shared state between threads at all: no locks needed. The `IsolatedYAML`
  workaround is removed; a new `SessionSerializer` class in `SpiriSynq/serializer.py`
  holds per-session `SafeLoader`/`SafeDumper` subclasses with registered types in
  their class-level dicts. PyYAML 6.0.3+ also ships free-threaded (`cp314t`) wheels,
  making this the correct path for GIL-free Python.

### Features

- **Authoritative `SyncableObject` now sends a reliable zenoh tombstone on `close()`.**
  When the authoritative node closes an object, a `SampleKind.DELETE` is published on
  `synq_absolute_path/**` with `Reliability.RELIABLE`. Mirrors receive this and set
  `synq_is_deleted = True` and emit `synq_signal_tombstone`. The sender's own subscriber
  ignores the echo via ZID filtering.

- **Added `spirisynq` as a CLI entry point alias.**
  The CLI is now also registered as `spirisynq`, enabling `uvx spirisynq` for
  zero-install usage. The existing `synq` command is unchanged.

- **`SyncableObject` now has a minimal `__str__` representation.**
  Shows the class name, `synq_absolute_path`, and any user-declared fields
  (fields not prefixed with `synq_` or `_`). Avoids printing session internals.

## v0.1.1

### Features

- **New `topic bandwidth` CLI command for monitoring message throughput.**
  Subscribe to any key expression (wildcards supported) and get a live
  bytes/sec and msg/sec readout. `--bytes` outputs raw byte counts per
  interval to stdout for machine-readable consumption.

- **`SyncableObject` now tracks `synq_mtime`: the monotonic timestamp of the last received remote update.**
  Set to `time.monotonic()` whenever a remote update is successfully applied;
  `-1` before any remote update arrives. Useful for detecting stale objects or
  diagnosing receive latency. Never published or synced: monotonic clocks are
  process-local and meaningless across nodes.

### Tests

- **Refactored test suite to use TCP-only zenoh sessions instead of UDP multicast.**
  A shared seed session now listens on a random TCP port, and all test sessions
  connect to it via `zenoh_test_config()` with multicast scouting disabled. This
  eliminates cross-test interference from UDP broadcast and makes tests faster and
  more deterministic. A `_send_and_wait` retry helper was added to handle the
  remaining cases where zenoh may drop a message without warning before a subscriber is
  ready. CLI tests now share the CLI's own session (`synq_session=cli_session`)
  rather than creating independent sessions, fixing intermittent isolation failures.

### Bug Fixes

- **`RootFrame` is now correctly serialized by the YAML type registry.**
  `RootFrame` is a `str` subclass, and `register_type_recursive` was skipping
  its registration because the MRO check found `str` already representable.
  But ruamel.yaml's representer only checks the exact type at serialize time,
  so `RootFrame` values raised `RepresenterError` at runtime. Fixed by adding
  `yaml_tag`, `to_yaml`, and `from_yaml` to `RootFrame`, and by tightening
  `_is_representable` to check the exact type only: matching what ruamel.yaml
  actually does. `RootFrame` round-trips correctly through YAML so
  `isinstance(frame, RootFrame)` is preserved after deserialization.

- **CLI `topic call` now exits with code 2 when no reply is received.**
  Previously, calling a non-existent or unreachable RPC endpoint would
  succeed (exit 0). Now the CLI detects the empty-reply case and exits with
  code 2, making it distinguishable from an RPC error (exit 1).

- **Type checking now applies to codec-decoded values, not just YAML payloads.**
  Binary payloads using `ZENOH_BYTES` encoding were bypassing the type-mismatch
  check because the codec guard short-circuited validation. Type mismatches on
  codec-decoded fields now correctly fire the mismatch signal.

- **`topic list` now returns all matching objects instead of just one.**
  Zenoh's default consolidation mode deduplicates replies that share the same
  reply key, so when multiple authoritative objects of the same class responded
  to a wildcard `get()`, only one result survived. The fix passes
  `ConsolidationMode.NONE` to the `get()` call so every reply is kept.

## v0.1.0
