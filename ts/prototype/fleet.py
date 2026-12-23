"""Types declared in Python, for `generated.ts`: `make ts-prototype` exports their schemas and
generates TypeScript modules from them, which `generated.ts` uses."""

from dataclasses import dataclass, field
from typing import Literal

from SpiriSynq.remote_callables import remote_method
from SpiriSynq.syncable_objects import SyncableObject


@dataclass
class Camera(SyncableObject):
    synq_type_id = "6c0f3a52-8d7e-4b1a-9f26-3e5d7c1b8a40:1"
    exposure: float = 0.01


@dataclass
class Rover(SyncableObject):
    synq_type_id = "6c0f3a52-8d7e-4b1a-9f26-3e5d7c1b8a41:1"
    speed: float = 1.5
    mode: Literal["drive", "park"] = "park"
    tags: list[str] = field(default_factory=list)
    camera: Camera | None = None

    @remote_method
    def set_limit(self, percent: int, hard: bool = False) -> int:
        return percent


@dataclass
class Dock(SyncableObject):
    synq_type_id = "6c0f3a52-8d7e-4b1a-9f26-3e5d7c1b8a42:1"
    docked: "Truck | None" = None


@dataclass
class Truck(SyncableObject):
    synq_type_id = "6c0f3a52-8d7e-4b1a-9f26-3e5d7c1b8a43:1"
    home: Dock | None = None
    camera: Camera | None = None
