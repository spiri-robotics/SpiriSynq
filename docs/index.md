---
orphan: false
---

# SpiriSynq

:::{admonition} Document control
:class: note

| | |
| --- | --- |
| Document number | **{{ document_number }}** |
| Revision | **{{ revision }}** |
| Status | {{ document_status }} |
| Effective date | {{ effective_date }} |
| Issued by | Spiri Robotics |

{{ distribution_statement }}
:::

Keeps Python dataclass instances in sync across processes, machines and languages over Zenoh

:::{admonition} These docs describe SpiriSynq 1.0
:class: note

SpiriSynq 1.0 moves the protocol into a Rust core, with each language as a binding on top. The
guide describes 1.0 as a user of each language sees it: choose a language in any example's tabs,
and every page follows. These pages were written ahead of the code, as the specification it had
to meet: the parts that aren't in 1.0.0rc1 yet, and the few that aren't designed yet, say so. The
TypeScript binding isn't built yet at all: its tabs are its specification.
:::

```{toctree}
:maxdepth: 2

overview
design
```

```{toctree}
:maxdepth: 2
:numbered:
:caption: Guide

guide/getting_started
guide/objects
guide/nested_objects
guide/liveliness
guide/methods
guide/remote_methods
guide/callbacks
guide/wasm
guide/sharing_types
```

```{toctree}
:maxdepth: 2
:caption: Languages

languages
python/wasm
python/migration
```

```{toctree}
:maxdepth: 2
:caption: Reference

type_identity
protocol
cli
```

```{toctree}
:maxdepth: 1
:caption: Document control

revisions
```
