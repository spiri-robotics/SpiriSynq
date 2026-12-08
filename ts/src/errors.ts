/** A remote method failed on its owner. `kind` is the original error's type, such as
 * `ValueError` from a Python owner or `RangeError` from a TypeScript one. */
export class RpcError extends Error {
  constructor(
    readonly kind: string,
    message: string,
  ) {
    super(message);
    this.name = "RpcError";
  }
}

/** A remote call, or a wait for an object, that ran out of time. */
export class TimeoutError extends Error {
  constructor(
    message: string,
    /** Why the owner refused what was asked for, when it refused: a plain timeout has nothing. */
    readonly refused?: string,
  ) {
    super(message);
    this.name = "TimeoutError";
  }
}

/** Not in this version of the TypeScript binding, though the API is specified. */
export function notYet(what: string): never {
  throw new TypeError(`${what} isn't in this version of SpiriSynq for TypeScript`);
}
