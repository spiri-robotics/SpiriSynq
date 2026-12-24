"""Remote methods: `@remote_method` and `@remote_method_raw`, and their caller hooks.

A remote method runs on the object's owner. Called on a mirror, it sends the call over the
network and gives back the owner's result; called on the owner, it runs directly.
"""

from __future__ import annotations

import asyncio
import contextlib
import contextvars
import functools
import inspect
import re
import threading
import types
import typing
from collections.abc import AsyncIterator, Callable, Iterator
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any, overload

from SpiriSynq import _core
from SpiriSynq.session import _running_loop
from SpiriSynq.values import BadValue, from_value, hints_of, to_value

if TYPE_CHECKING:
    from SpiriSynq.syncable_objects import SyncableObject

YAML = "application/yaml"
BYTES = "zenoh/bytes"

_PLACEHOLDER = re.compile(r"\{([A-Za-z_][A-Za-z0-9_]*)(?::\*\*)?\}")


class RpcException(Exception):  # noqa: N818 - its name since 0.x
    """An exception raised by a remote method on its owner, raised again on the caller."""

    def __init__(self, kind: str, message: str = "", topic: str | None = None):
        self.kind = kind
        self.message = message
        self.topic = topic
        prefix = f"[{topic}] " if topic else ""
        super().__init__(f"{prefix}{kind}: {message}" if message else f"{prefix}{kind}")


@dataclass
class Query:
    """An incoming call, as it arrived: what a parameter annotated `Query` gets."""

    key: str
    """The key it was called on."""
    parameters: dict[str, str] = field(default_factory=dict)
    """The selector's parameters, such as an auth token."""
    payload: bytes | memoryview | None = None
    """Bytes by default, a read-only memoryview with `buffer=True`, or `None` when absent."""
    encoding: str | None = None
    attachment: bytes | None = None


def parse_parameters(text: str) -> dict[str, str]:
    """`a=1;b=2` as `{"a": "1", "b": "2"}`."""
    out = {}
    for part in text.split(";"):
        if part:
            name, _, value = part.partition("=")
            out[name] = value
    return out


def format_parameters(parameters: str | dict[str, str] | None) -> str:
    if parameters is None:
        return ""
    if isinstance(parameters, str):
        return parameters
    return ";".join(f"{k}={v}" for k, v in parameters.items())


_END = object()


class Reply:
    """One reply to a call: its `payload` (bytes), `encoding` and `attachment`.

    A raw method returns or yields replies. An `after_call` reads them. `Reply.encode(value)` and
    `reply.decode()` write and read a value the usual way.
    """

    def __init__(
        self,
        payload: bytes = b"",
        encoding: str = BYTES,
        attachment: bytes | None = None,
        *,
        _hint: Any = Any,
    ):
        self.payload = bytes(payload)
        self.encoding = encoding
        self.attachment = attachment
        self._hint = _hint

    @classmethod
    def encode(cls, value: Any) -> Reply:
        """A reply carrying `value`, encoded the usual way."""
        return cls(_core.yaml_dump(to_value(value)), YAML)

    def decode(self) -> Any:
        """The value this reply carries, decoded the usual way."""
        if self.encoding != YAML:
            raise ValueError(f"a {self.encoding} reply isn't encoded the usual way")
        return from_value(_core.yaml_load(self.payload), self._hint)

    @classmethod
    def _from_sample(cls, sample: _core.Sample, hint: Any = Any) -> Reply:
        return cls(sample.payload, sample.encoding, sample.attachment, _hint=hint)

    def _sample(self) -> _core.Sample:
        return _core.Sample(self.payload, self.encoding, self.attachment)

    def __repr__(self) -> str:
        return f"Reply({self.payload[:32]!r}, encoding={self.encoding!r})"


class Call:
    """What a `before_call` sends the call with, exactly once."""

    def __init__(
        self,
        bound: BoundRemoteMethod,
        key_args: dict[str, str],
        raw_replies: bool,
        direct: bool = False,
    ):
        self._bound = bound
        self._key_args = key_args
        self._direct = direct
        self._raw_replies = raw_replies
        self.request = None

    def _once(self):
        if self.request is not None:
            raise RuntimeError("a before_call sends its call once")

    async def send_args(self, args: dict[str, Any]) -> None:
        self.send_args_sync(args)

    def send_args_sync(self, args: dict[str, Any]) -> None:
        """Send the call with these arguments, by name, encoded the usual way."""
        self._once()
        self.request = self._bound._send(args, raw_replies=self._raw_replies, direct=self._direct)

    async def send(
        self,
        payload: bytes = b"",
        *,
        parameters: str | dict[str, str] | None = None,
        encoding: str = BYTES,
        attachment: bytes | None = None,
    ) -> None:
        self.send_sync(payload, parameters=parameters, encoding=encoding, attachment=attachment)

    def send_sync(
        self,
        payload: bytes = b"",
        *,
        parameters: str | dict[str, str] | None = None,
        encoding: str = BYTES,
        attachment: bytes | None = None,
    ) -> None:
        """Send the call as these bytes, with these selector parameters."""
        self._once()
        sample = _core.Sample(bytes(payload), encoding, attachment)
        self.request = self._bound._send_raw(
            self._key_args, sample, format_parameters(parameters), self._raw_replies, self._direct
        )


def _is_query(hint) -> bool:
    if hint is Query:
        return True
    origin = typing.get_origin(hint)
    if origin is typing.Union or origin is types.UnionType:
        return Query in typing.get_args(hint)
    return False


class RemoteMethod:
    """A method that runs on the object's owner. See the module docs.

    `guard` (on by default) starts its key with `@`, `<topic>/@<key>`, which zenoh's wildcards
    never match, so only a call that names the method reaches it (`**/@arm`, not `**`). With
    `guard=False` the key is `<topic>/<key>`, and every query that matches it reaches the method,
    `**` included; a wildcard can't fill a placeholder, so a key template's part is still written
    out. The schema records it as `x-unguarded: true`.
    """

    def __init__(
        self,
        func: Callable,
        *,
        key: str | None = None,
        timeout: float | None = None,
        raw: bool = False,
        buffer: bool = False,
        generator: bool | None = None,
        guard: bool = True,
    ):
        functools.update_wrapper(self, func)  # first: it copies the function's __dict__
        self.func = func
        self.name = func.__name__
        self.key = key
        self.timeout = timeout
        self.raw = raw
        self.buffer = buffer
        self.guard = guard
        self.before_call_func: Callable | None = None
        self.after_call_func: Callable | None = None
        if raw:
            if inspect.iscoroutinefunction(func) or (
                generator
                and not (inspect.isgeneratorfunction(func) or inspect.isasyncgenfunction(func))
            ):
                raise TypeError(
                    f"{func.__qualname__}: return a Reply or use a generator or async generator"
                )
            self.is_generator = bool(generator)
        else:
            self.is_generator = inspect.isgeneratorfunction(func) or inspect.isasyncgenfunction(
                func
            )
        self.is_async = inspect.iscoroutinefunction(func) or inspect.isasyncgenfunction(func)

    # The hooks: `@m.before_call` and `@m.after_call` keep the attribute bound to `m`.
    def before_call(self, func: Callable) -> RemoteMethod:
        """Run `func(self, call, *args)` on the caller to send the call."""
        self.__dict__.pop("_signature", None)
        self.__dict__.pop("_positional", None)
        self.before_call_func = func
        return self

    def after_call(self, func: Callable) -> RemoteMethod:
        """Run `func(self, replies)` on the caller: it yields what the caller gets."""
        self.__dict__.pop("_result_hint", None)
        self.after_call_func = func
        return self

    def __set_name__(self, owner, name):
        self.name = name

    @overload
    def __get__(self, obj: None, objtype: type) -> RemoteMethod: ...
    @overload
    def __get__(self, obj: object, objtype: type) -> BoundRemoteMethod: ...
    def __get__(self, obj, objtype=None):
        if obj is None:
            return self
        return BoundRemoteMethod(self, obj)

    def __call__(self, obj, *args, **kwargs):
        return BoundRemoteMethod(self, obj)(*args, **kwargs)

    # --- what callers see ---------------------------------------------------------------------

    def caller_signature(self) -> tuple[Callable, int]:
        """The function whose parameters callers pass, and how many leading ones they don't."""
        if self.before_call_func is not None:
            return self.before_call_func, 2  # self, call
        return self.func, 2 if self.raw else 1  # self (and the raw method's query)

    def query_params(self, func: Callable) -> set[str]:
        """The parameters of `func` that get the incoming `Query`."""
        if func is self.before_call_func:
            return set()
        hints = hints_of(func)
        return {name for name, hint in hints.items() if name != "return" and _is_query(hint)}

    def placeholders(self) -> list[str]:
        return _PLACEHOLDER.findall(self.key or "")

    @functools.cached_property
    def _signature(self) -> inspect.Signature:
        func, skip = self.caller_signature()
        sig = inspect.signature(func)
        params = list(sig.parameters.values())[skip:]
        omit = self.query_params(func)
        return sig.replace(parameters=[p for p in params if p.name not in omit])

    @functools.cached_property
    def _positional(self):
        params = self._signature.parameters
        if all(p.kind in (p.POSITIONAL_ONLY, p.POSITIONAL_OR_KEYWORD) for p in params.values()):
            return tuple(params)
        return None

    @functools.cached_property
    def _owner_parameters(self):
        params = list(inspect.signature(self.func).parameters)[2 if self.raw else 1 :]
        hints = hints_of(self.func)
        return [(name, hints.get(name, Any)) for name in params]

    def return_hint(self) -> Any:
        return self._result_hint

    @functools.cached_property
    def _result_hint(self) -> Any:
        """What each value a caller gets is: the method's return type, or what it yields."""
        if self.after_call_func is not None:
            hint = hints_of(self.after_call_func).get("return", Any)
            return _yielded(hint)
        if self.raw:
            return Any  # YAML replies decoded, others as their payload
        hint = hints_of(self.func).get("return", Any)
        return _yielded(hint) if self.is_generator else hint

    # --- on the owner -------------------------------------------------------------------------

    def serve(self, obj: SyncableObject, call: _core.Call) -> None:
        """Answer one incoming call. Runs inline during delivery."""
        session = obj.synq_session
        node = session.node
        run = session._watchdog.run
        label = f"{obj.synq_absolute_path}: {self.name}"
        try:
            query = _query(call, buffer=self.buffer) if self.raw else None
            kwargs = self._owner_args(call, query)
            args = (obj, query) if self.raw else (obj,)
            if inspect.isgeneratorfunction(self.func):
                # Each next() gets its own budget, including the final return.
                with contextlib.closing(self.func(*args, **kwargs)) as values:
                    while (value := run(label, next, values, _END)) is not _END:
                        self._reply(node, call, value)
            else:
                result = run(label, self.func, *args, **kwargs)
                if inspect.isawaitable(result):
                    result = run(label, run_sync, _awaited(result))
                self._reply(node, call, result)
            node.finish(call.query)
        except Exception as e:
            _reply_error(node, call, e)

    def _reply(self, node, call, value):
        if self.raw:
            _reply_raw(node, call, value)
        else:
            node.reply(call.query, to_value(value))

    async def aserve(self, obj: SyncableObject, call: _core.Call) -> None:
        """Answer one incoming call to an `async def` method, on the session's loop."""
        node = obj.synq_session.node
        try:
            query = _query(call, buffer=self.buffer) if self.raw else None
            kwargs = self._owner_args(call, query)
            if self.raw:
                async with contextlib.aclosing(self.func(obj, query, **kwargs)) as replies:
                    async for reply in replies:
                        _reply_raw(node, call, reply)
            elif self.is_generator:
                async for value in self.func(obj, **kwargs):
                    node.reply(call.query, to_value(value))
            else:
                node.reply(call.query, to_value(await self.func(obj, **kwargs)))
            node.finish(call.query)
        except Exception as e:
            _reply_error(node, call, e)

    def _owner_args(self, call: _core.Call, query: Query | None = None) -> dict[str, Any]:
        params = self._owner_parameters
        if not params and (query is None or query.encoding != YAML):
            return {}
        given = dict(call.args) if isinstance(call.args, dict) else {}
        if query is not None and query.encoding == YAML:
            decoded = _core.yaml_load(bytes(query.payload))
            if isinstance(decoded, dict):
                given = decoded
        given.update(call.key_args)
        kwargs = {}
        for name, hint in params:
            if _is_query(hint):
                if query is None:
                    query = _query(call)
                kwargs[name] = query
            elif name in given:
                try:
                    kwargs[name] = from_value(given[name], hint)
                except BadValue as e:
                    raise TypeError(f"argument `{name}`: {e}") from None
        return kwargs

    def run_local(self, obj, args, kwargs):
        """The owner calling its own remote method: run it directly."""
        if self.raw:
            raise TypeError(f"{self.name} is a raw remote method: only a query can call it")
        for name in self.query_params(self.func):
            kwargs.setdefault(name, None)
        result = self.func(obj, *args, **kwargs)
        if inspect.iscoroutine(result):
            return run_sync(result)
        return result


def _reply_raw(node, call: _core.Call, reply) -> None:
    if not isinstance(reply, Reply):
        raise TypeError(f"a raw remote method returns or yields Replies, not {reply!r}")
    node.reply_raw(call.query, reply._sample())


def _reply_error(node, call: _core.Call, error: Exception) -> None:
    # The object may have closed meanwhile, or the node.
    with contextlib.suppress(_core.SynqError):
        node.reply_error(call.query, type(error).__name__, str(error))


def _yielded(hint) -> Any:
    args = typing.get_args(hint)
    return args[0] if args else Any


def _query(call: _core.Call, *, buffer: bool = False) -> Query:
    payload = call.payload
    return Query(
        key=call.key,
        parameters=parse_parameters(call.parameters),
        payload=None if payload is None else (payload.payload_view if buffer else payload.payload),
        encoding=None if payload is None else payload.encoding,
        attachment=None if payload is None else payload.attachment,
    )


async def _awaited(awaitable):
    return await awaitable


class _CallRunner:
    """One reusable loop per thread. Never install it as the thread's default loop."""

    def __init__(self):
        self.runner = asyncio.Runner(loop_factory=asyncio.new_event_loop)
        # Runner captures a default context at initialization. Don't pin the first caller's.
        self.loop = contextvars.Context().run(self.runner.get_loop)

    def __del__(self):
        # Only idle loops are cached. Runner.close() may start an executor shutdown
        # thread after Python has already stopped accepting new threads.
        self.loop.close()


_calls = threading.local()


def _run_call(coroutine):
    """Run one complete call on this thread, with a fresh task and context each time."""
    worker = getattr(_calls, "worker", None)
    if worker is None:
        worker = _calls.worker = _CallRunner()
    try:
        return worker.loop.run_until_complete(coroutine)
    finally:
        # Don't carry tasks, timers or queued callbacks over to the next request.
        # asyncio has no public idle check. Retire unfamiliar loop implementations.
        loop = worker.loop
        if (
            asyncio.all_tasks(loop)
            or getattr(loop, "_ready", True)
            or getattr(loop, "_scheduled", True)
        ):
            del _calls.worker
            worker.runner.close()


def _iterate(values) -> Iterator:
    """A caller can suspend this iterator between replies, so it needs its own loop."""
    loop = asyncio.new_event_loop()
    try:
        while True:
            try:
                yield loop.run_until_complete(values.__anext__())
            except StopAsyncIteration:
                return
    finally:
        loop.run_until_complete(values.aclose())
        loop.close()


# --- the hook loop ----------------------------------------------------------------------------


class _BackgroundLoop:
    def __init__(self, name: str):
        self.name = name
        self.lock = threading.Lock()
        self.loop = None

    def __call__(self) -> asyncio.AbstractEventLoop:
        with self.lock:
            if self.loop is None:
                self.loop = asyncio.new_event_loop()
                threading.Thread(target=self.loop.run_forever, name=self.name, daemon=True).start()
            return self.loop


# Blocking callers may be waiting for an async owner in this process.
hook_loop = _BackgroundLoop("SpiriSynq hooks")
service_loop = _BackgroundLoop("SpiriSynq async")


def run_sync(coroutine):
    """Run a coroutine to the end, from code that isn't async: on this thread, in an event loop
    of its own, unless this thread is running one already."""
    if _running_loop() is not None:
        return asyncio.run_coroutine_threadsafe(coroutine, hook_loop()).result()
    loop = asyncio.new_event_loop()
    try:
        return loop.run_until_complete(coroutine)
    finally:
        loop.close()


def iterate_sync(agen) -> Iterator:
    """An async generator's values, from code that isn't async: on the thread iterating, as
    `run_sync` runs a coroutine."""
    if _running_loop() is None:
        yield from _iterate(agen)
        return
    loop = hook_loop()
    try:
        while True:
            try:
                yield asyncio.run_coroutine_threadsafe(agen.__anext__(), loop).result()
            except StopAsyncIteration:
                return
    finally:
        asyncio.run_coroutine_threadsafe(agen.aclose(), loop).result()


# --- on the caller ----------------------------------------------------------------------------


class BoundRemoteMethod:
    """A remote method of one object. Call it, or `as_async(...)` it."""

    def __init__(self, method: RemoteMethod, obj: SyncableObject):
        self._method = method
        self._obj = obj
        functools.update_wrapper(self, method.func)

    def __call__(self, *args, **kwargs):
        m, obj = self._method, self._obj
        if obj.synq_authoritive:
            return m.run_local(obj, args, kwargs)
        # A nested call during delivery must keep serving incoming work while it waits.
        direct = threading.get_ident() != obj.synq_session._delivery_ident
        after = self._python_hook("after_call_func")
        if m.before_call_func is None and after is None:
            request = self._send(self._bind(args, kwargs), raw_replies=True, direct=direct)
            results = self._plain(request)
        elif after is None:
            request = self._start(args, kwargs, direct=direct)
            if inspect.isawaitable(request):
                request = _run_call(request) if _running_loop() is None else run_sync(request)
            results = self._plain(request)
        elif not m.is_generator and _running_loop() is None:
            return _run_call(_aone(self._aresults(args, kwargs)))
        else:
            results = iterate_sync(self._aresults(args, kwargs))
        if m.is_generator:
            return results
        return _one(list(results))

    def as_async(self, *args, **kwargs):
        """An awaitable for the result, or an async iterator for a generator method."""
        m, obj = self._method, self._obj
        if obj.synq_authoritive:
            if m.raw:
                raise TypeError(f"{m.name} is a raw remote method: only a query can call it")
            for name in m.query_params(m.func):
                kwargs.setdefault(name, None)
            if m.is_generator:
                return _local_agen(m.func(obj, *args, **kwargs))
            return _local_await(m.func, obj, args, kwargs)
        results = self._aresults(args, kwargs)
        if m.is_generator:
            return results
        return _aone(results)

    def pipe(self, *args, **kwargs):
        """Call chaining isn't in this release."""
        raise NotImplementedError("call chaining with .pipe() isn't in this release")

    # --- sending ------------------------------------------------------------------------------

    def _timeout_ms(self) -> int | None:
        timeout = self._method.timeout or self._obj.synq_session.call_timeout
        return None if timeout is None else int(timeout * 1000)

    def _send(self, args: dict[str, Any], *, raw_replies: bool, direct: bool):
        node, obj = self._obj.synq_session.node, self._obj
        values = {k: to_value(v) for k, v in args.items()}
        return node.call(
            obj._synq_id,
            self._method.name,
            values,
            raw_replies=raw_replies,
            direct=direct,
            timeout_ms=self._timeout_ms(),
        )

    def _send_raw(self, key_args, sample, parameters, raw_replies, direct):
        node, obj = self._obj.synq_session.node, self._obj
        return node.call_raw(
            obj._synq_id,
            self._method.name,
            key_args,
            sample,
            raw_replies=raw_replies,
            direct=direct,
            parameters=parameters,
            timeout_ms=self._timeout_ms(),
        )

    def _bind(self, args, kwargs) -> dict[str, Any]:
        names = self._method._positional
        if not kwargs and names is not None and len(names) == len(args):
            return dict(zip(names, args, strict=True))
        bound = self._method._signature.bind(*args, **kwargs)
        bound.apply_defaults()
        return dict(bound.arguments)

    def _python_hook(self, slot: str):
        hook = getattr(self._method, slot)
        if hook is None:
            return None
        from SpiriSynq.wasm import WasmFunction

        return None if isinstance(hook, WasmFunction) else hook

    def _start(self, args, kwargs, *, direct=False):
        """Send the call, through a Python `before_call` if there is one. Its request."""
        m = self._method
        bound = self._bind(args, kwargs)
        raw_replies = True
        before = self._python_hook("before_call_func")
        if before is None:
            return self._send(bound, raw_replies=raw_replies, direct=direct)
        key_args = {k: bound[k] for k in m.placeholders() if k in bound}
        call = Call(self, key_args, raw_replies, direct)
        result = before(self._obj, call, **bound)
        if inspect.isawaitable(result):
            return self._finish_hook(call, result)
        return self._sent(call)

    async def _finish_hook(self, call, result):
        await result
        return self._sent(call)

    async def _astart(self, args, kwargs):
        request = self._start(args, kwargs)
        return await request if inspect.isawaitable(request) else request

    def _sent(self, call):
        if call.request is None:
            raise RuntimeError(
                f"{self._method.name}'s before_call returned without sending the call"
            )
        return call.request

    def _decode(self, value, error, hint):
        if error is not None:
            raise RpcException(error[0], error[1], topic=self._obj.synq_absolute_path)
        if isinstance(value, _core.Sample):
            if value.encoding != YAML:
                return value.payload
            value = _core.yaml_load(value.payload)
        try:
            return from_value(value, hint)
        except BadValue as e:
            raise RpcException("BadValue", str(e), topic=self._obj.synq_absolute_path) from None

    def _plain(self, request) -> Iterator:
        hint = self._method.return_hint()
        session = self._obj.synq_session
        for value, error in session.replies(request, self._wait()):
            yield self._decode(value, error, hint)

    def _wait(self) -> float | None:
        timeout = self._method.timeout or self._obj.synq_session.call_timeout
        return None if timeout is None else timeout + 5.0

    async def _aresults(self, args, kwargs) -> AsyncIterator:
        """The values the caller gets, from async code."""
        request = await self._astart(args, kwargs)
        session = self._obj.synq_session
        after = self._python_hook("after_call_func")
        hint = self._method.return_hint()
        if after is None:
            async for value, error in session.areplies(request, self._wait()):
                yield self._decode(value, error, hint)
            return
        reply_hint = _reply_hint(self._method)

        async def replies():
            async for value, error in session.areplies(request, self._wait()):
                if error is not None:
                    raise RpcException(error[0], error[1], topic=self._obj.synq_absolute_path)
                # A Python after_call's replies are always raw: the core decodes none.
                yield Reply._from_sample(value, reply_hint)

        async for result in after(self._obj, replies()):
            yield result


def _reply_hint(method: RemoteMethod) -> Any:
    """What `reply.decode()` gives in an `after_call`: the method's own return type."""
    if method.raw:
        return Any
    hint = hints_of(method.func).get("return", Any)
    return _yielded(hint) if method.is_generator else hint


def _one(values: list):
    if len(values) != 1:
        raise RuntimeError(f"expected one result, got {len(values)}")
    return values[0]


async def _aone(results: AsyncIterator):
    return _one([v async for v in results])


async def _local_agen(values):
    if inspect.isasyncgen(values):
        async for v in values:
            yield v
    else:
        for v in values:
            yield v


async def _local_await(func, obj, args, kwargs):
    if inspect.iscoroutinefunction(func):
        return await func(obj, *args, **kwargs)
    return await asyncio.to_thread(func, obj, *args, **kwargs)


# --- the decorators ---------------------------------------------------------------------------


def remote_method(
    func: Callable | None = None,
    *,
    key: str | None = None,
    timeout: float | None = None,
    guard: bool = True,
):
    """Make a method run on the object's owner. `@remote_method` or `@remote_method(key=...,
    timeout=..., guard=...)`. Its key is `<topic>/@<key>`, which no wildcard matches, so only a
    call that names it reaches it; with `guard=False` it's `<topic>/<key>`, and wildcards such as
    `**` reach it too."""
    if func is not None:
        return RemoteMethod(func)
    return lambda f: RemoteMethod(f, key=key, timeout=timeout, guard=guard)


def remote_method_raw(
    func: Callable | None = None,
    *,
    key: str | None = None,
    timeout: float | None = None,
    generator: bool = False,
    buffer: bool = False,
    guard: bool = True,
):
    """A remote method that gets the raw `Query` and returns or yields replies. With
    `generator=True`, callers get a stream of values, not one. `guard` is as for
    `remote_method`. Set `buffer=True` to receive a read-only memoryview in `query.payload`."""
    if func is not None:
        return RemoteMethod(func, raw=True, buffer=buffer)
    return lambda f: RemoteMethod(
        f, key=key, timeout=timeout, raw=True, generator=generator, guard=guard, buffer=buffer
    )
