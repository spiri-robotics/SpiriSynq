// SpiriSynq for TypeScript: objects kept in sync with their owners over Zenoh, in the browser.
// The guide's TypeScript tabs are this API's specification; `api.ts` holds its types.

import type * as api from "./api.js";
import { notYet } from "./errors.js";
import * as fields from "./fields.js";
import * as sessions from "./session.js";
import * as types from "./types.js";

export { RpcError, TimeoutError } from "./errors.js";
export { Link, ObjectNotFound, Reply } from "./session.js";
export type {
  AnyType,
  CallBuilder,
  Field,
  Instance,
  Priority,
  Query,
  Reliability,
  Sample,
  StructType,
  SynqApi,
  TypeBuilder,
  ValueOf,
  Wasm,
} from "./api.js";

export namespace synq {
  export const type = types.type as unknown as typeof api.synq.type;
  export const struct = types.struct as unknown as typeof api.synq.struct;
  export const open = (async (options) => {
    await sessions.open(options);
  }) as typeof api.synq.open;
  export const session = sessions.session as unknown as typeof api.synq.session;
  export const schemaOf = types.schemaOf as unknown as typeof api.synq.schemaOf;
  export const fromSchema = types.fromSchema as unknown as typeof api.synq.fromSchema;
  export type Instance<Ty extends api.AnyType> = api.Instance<Ty>;
}

export const t = fields.t as unknown as typeof api.t;

export const qos = fields.qos;

/** WASM code: in a later version. */
export const wasm = {
  js: () => notYet("WASM code"),
  lua: () => notYet("WASM code"),
  javascript: () => notYet("WASM code"),
} as unknown as typeof api.wasm;
