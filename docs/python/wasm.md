# WASM in Python

[Writing code in WASM](../guide/wasm.md) covers what WASM code is for and how it travels. This
page covers writing it in Python: as Python, compiled with mamba or run in MicroPython, or as
WebAssembly instructions written with Python syntax.

SpiriSynq reads the function's source when the class is defined. A function that uses variables
from around it, or imports what its interpreter doesn't provide, raises then.

:::{admonition} Not in 1.0.0rc1
:class: warning

The mamba compiler isn't built yet, so in 1.0.0rc1 `@wasm.python` always ships the function's
source for MicroPython, and `@wasm.mamba` and `@wasm.asm` raise `NotImplementedError`. To write
WebAssembly by hand, use `@wasm.wat`: it takes the text of a WebAssembly module that exports the
method's name, as `@wasm.lua` takes Lua.
:::

`@wasm.python` takes an ordinary Python function. SpiriSynq runs it one of two ways:

- **Compiled**, with mamba: SpiriSynq compiles the function to WebAssembly when the class is
  defined. It needs no interpreter, starts instantly and runs fast, but only a typed subset of
  Python compiles.
- **Interpreted**, with MicroPython: SpiriSynq ships the function's source, and runs it in
  MicroPython, a small Python interpreter it bundles. It handles most of Python, with a
  small standard library.

The examples on this page use three more fields on the battery: `serial: str`, such as
`"BAT-2024-00172"`; `firmware: str`, the battery's firmware report as JSON; and
`cell_voltages: list[float]`.

## How the choice is made

`@wasm.python` tries mamba first. If the function compiles, it ships compiled; if not, it ships as
source for MicroPython. Trying costs a few milliseconds, once, when the class is defined. A fully
annotated function that sticks to mamba's subset gets its speed without asking for it.

To choose yourself, use `@wasm.mamba` or `@wasm.micropython` instead:

- `@wasm.mamba` raises when the class is defined if the function doesn't compile, with the reason.
  Use it on a method that must stay fast, so a change that falls out of the subset is caught at
  once, not by a slower dashboard.
- `@wasm.micropython` never tries mamba.

`Battery.percent.wasm_runtime` says which one a method got: `"mamba"` or `"micropython"`.

The two can differ in one way: where an `int` overflows 64 bits, mamba raises, and MicroPython
carries on with a bigger integer, as Python does. A method where that can happen should use
`@wasm.micropython`.

(mamba)=
## Compiled: Mamba

:::{admonition} Not in 1.0.0rc1
:class: warning

`@wasm.mamba` raises `NotImplementedError` in 1.0.0rc1. This section describes it as it will be.
:::

The battery's `percent` and `minutes_left`, and a property that adds up the bytes of the serial
number, as a simple checksum:

```python
    @property
    @wasm.mamba
    def percent(self) -> float:
        return 100 * self.charge_mah / self.capacity_mah

    @wasm.mamba
    def minutes_left(self, draw_a: float) -> float:
        return (self.charge_mah / 1000) / draw_a * 60

    @property
    @wasm.mamba
    def serial_checksum(self) -> int:
        total: int = 0
        for b in self.serial.encode():
            total += b
        return total
```

Mamba is ordinary Python, minus everything that needs an interpreter at run time. A mamba
function can use:

- the parameters, annotated, and local variables, annotated where their type isn't obvious from
  the value;
- `int`, `float` and `bool`, with Python's arithmetic and comparisons, and `str`, `bytes` and lists
  of numbers, which it can index, slice, measure with `len` and loop over; `str.encode()` gives a
  string's UTF-8 bytes;
- `if`, `while` and `for`, including `for i in range(...)`, with `break` and `continue`;
- the object's fields, read and set as `self.field`;
- other functions on the class that are also mamba;
- `raise`, with a message, which reaches the caller as an exception.

It can't use classes, closures, `dict`, `try`, imports or the standard library. `int` is a
64-bit integer, and `float` a 64-bit float. An `int` that overflows 64 bits raises, where Python
would carry on.

A construct mamba can't compile, or one where the compiled code would give a different answer from
Python, is refused when the class is defined, with an error that names the line and says why. If
a mamba function compiles, it gives the same answer as the same function run as Python.

With `@wasm.python`, a refused function isn't an error: it runs in MicroPython instead.

## Interpreted: MicroPython

MicroPython runs whatever mamba can't compile: code that uses the standard library, `dict`,
`try`, or no annotations. These need regular expressions, JSON and dictionaries, so they run in
MicroPython, whether they're marked `@wasm.python` or, as here, `@wasm.micropython`:

```python
    @property
    @wasm.micropython
    def manufactured_year(self) -> int:
        import re

        m = re.match(r"BAT-(\d+)-\d+$", self.serial)
        if m is None:
            raise ValueError("serial number not recognised: " + self.serial)
        return int(m.group(1))

    @property
    @wasm.micropython
    def firmware_version(self) -> tuple[int, ...] | None:
        import json

        try:
            info = json.loads(self.firmware)
        except ValueError:
            return None
        return tuple(int(p) for p in info["version"].split("."))

    @wasm.micropython
    def weakest_cells(self, count: int) -> dict[int, float]:
        ranked = sorted(enumerate(self.cell_voltages), key=lambda c: c[1])
        return {i: v for i, v in ranked[:count]}
```

```python
mirror.manufactured_year     # 2024
mirror.firmware_version      # (2, 3, 1)
mirror.weakest_cells(2)      # {3: 3.52, 1: 3.69}
```

Imports go inside the function, because SpiriSynq ships the function, not your module.

### What MicroPython has

MicroPython implements most of the Python language, and a small standard library:

- These modules are available: `array`, `binascii`, `cmath`, `collections`, `hashlib`, `heapq`,
  `json`, `math`, `random`, `re` and `struct`. Nothing else can be imported.
- Modules are smaller than CPython's. `re`, for example, has no counted repetition: write
  `\d\d\d\d` or `\d+`, not `\d{4}`.
- Some newer syntax and built-in methods are missing, such as `dict | dict`.
- `int` grows as large as it needs to, as in CPython.

The full list is in MicroPython's
[differences from CPython](https://docs.micropython.org/en/latest/genrst/index.html).

A method that runs in MicroPython runs there in Python processes too, never in CPython. So if it
works in your tests, it works the same way on every mirror.

(micropython-version)=
### Checking the version

SpiriSynq bundles one version of MicroPython, and newer releases of SpiriSynq bundle newer ones. A
method that depends on the version can check `sys.implementation.version`, MicroPython's own
version, and raise or adapt:

```python
    @wasm.micropython
    def summary(self) -> str:
        import sys

        if sys.implementation.version < (1, 27):
            raise RuntimeError("needs MicroPython 1.27 or newer")
        ...
```


## WebAssembly text: `@wasm.asm`

:::{admonition} Not in 1.0.0rc1
:class: warning

`@wasm.asm` raises `NotImplementedError` in 1.0.0rc1; `@wasm.wat` takes WebAssembly text as a string. This section describes `@wasm.asm` as it will be.
:::

`@wasm.asm` lets you write a method in WebAssembly instructions directly, inside a Python
function, the way MicroPython's `@micropython.asm_thumb` lets you write ARM assembly. It goes
anywhere `@wasm.python` does. Like mamba, it needs no interpreter, so it is tiny, starts instantly
and runs fast. Mamba covers most of what you'd write this way; use `@wasm.asm` when you want
control over every instruction.

Here is the battery's `percent` property (see [Methods and properties](../guide/methods.md)) in WebAssembly:

```python
    @property
    @wasm.asm
    def percent(self) -> float:
        f64.const(100)
        field.get("charge_mah")
        f64.mul()
        field.get("capacity_mah")
        f64.div()
```

The function body is never run as Python. SpiriSynq reads its source when the class is defined
and turns each line into one WebAssembly instruction, written as in the WebAssembly text format
with Python call syntax: `f64.div` is written `f64.div()`, and `f64.const 100` is written
`f64.const(100)`. The names `field`, `local`, `call`, `i32`, `i64`, `f32` and `f64` don't need
importing; they only exist for SpiriSynq to read.

WebAssembly works on a stack. Each instruction takes its operands off the stack and pushes its
result. Above, `f64.const(100)` and `field.get("charge_mah")` push two
numbers, and `f64.mul()` replaces them with their product. Whatever is left on the stack at the end is the
return value.

### Numbers

`int` is a WebAssembly `i64`, `float` an `f64`, and `bool` an `i32`.

- `field.get("charge_mah")` pushes a field. `field.set("charge_limit_percent")` takes the top of
  the stack and assigns it to the field.
- `local.get("draw_a")` pushes a parameter, by name.
- `local.new("total", f64)` declares a local variable; `local.get` and `local.set` use it.

The battery's `minutes_left` method:

```python
    @wasm.asm
    def minutes_left(self, draw_a: float) -> float:
        field.get("charge_mah")
        f64.const(1000)
        f64.div()
        local.get("draw_a")
        f64.div()
        f64.const(60)
        f64.mul()
```

### Bytes, strings and lists

WebAssembly only has numbers, so anything else lives in memory, the way Extism passes data. For
a `bytes`, `str` or `list` field, `field.get` pushes the address of a block of Extism memory
holding it: the bytes as they are, a string as UTF-8, a list of numbers packed little-endian.
Extism's own functions read and write those blocks, called with `call(...)`:

| Function | Does |
| --- | --- |
| `call("length")` | Takes an address, pushes the block's length in bytes. |
| `call("load_u8")`, `call("load_u64")` | Take an address, push the byte or 64-bit word there. |
| `call("alloc")` | Takes a length, pushes the address of a new block. |
| `call("store_u8")`, `call("store_u64")` | Take an address and a value, and store it. |

To return a `bytes`, `str` or `list`, leave the address of a block on the stack.

Here is mamba's `serial_checksum`, from [Compiled: mamba](#mamba), written instruction by
instruction:

```python
    @property
    @wasm.asm
    def serial_checksum(self) -> int:
        local.new("serial", i64)
        local.new("i", i64)
        local.new("total", i64)

        field.get("serial")       # the address of the string's block
        local.set("serial")

        with block():
            with loop():
                # stop when i reaches the length
                local.get("i")
                local.get("serial")
                call("length")
                i64.ge_u()
                br_if(1)

                # total += the byte at serial + i
                local.get("total")
                local.get("serial")
                local.get("i")
                i64.add()
                call("load_u8")
                i64.extend_i32_u()
                i64.add()
                local.set("total")

                # i += 1, and go round again
                local.get("i")
                i64.const(1)
                i64.add()
                local.set("i")
                br(0)

        local.get("total")
```

`with block():` and `with loop():` are WebAssembly's blocks; `if` is written `with if_():`,
because `if` is a Python keyword. `br(n)` and `br_if(n)` branch as in WebAssembly: out of a
block, or back to the start of a loop. Comments and blank lines are ignored.

SpiriSynq checks the instructions when the class is defined. An unknown instruction, or a stack
that doesn't end with exactly the return value, raises an error that names the line.
