"""Declarative Domain Pack loader (`domains/*.toml`)."""

from pathlib import Path
import tomllib
from pydantic import BaseModel, Field


class DomainBorderSeed(BaseModel):
    id: str
    label: str
    unit: str
    hard_limit: bool = True


class DomainDimensionSeed(BaseModel):
    id: str
    label: str
    description: str = ""


class DomainPack(BaseModel):
    id: str
    name: str
    summary: str
    local_only_default: bool = False
    framing: dict[str, str] = Field(default_factory=dict)
    default_borders: list[DomainBorderSeed] = Field(default_factory=list)
    morphological_seed_dimensions: list[DomainDimensionSeed] = Field(default_factory=list)
    scouts: dict[str, list[str]] = Field(default_factory=dict)
    compilers: dict[str, str] = Field(default_factory=dict)


def load_domain_packs(domains_dir: Path | None = None) -> dict[str, DomainPack]:
    root = domains_dir or (Path(__file__).resolve().parents[2] / "domains")
    packs: dict[str, DomainPack] = {}
    if not root.exists():
        return packs
    for path in sorted(root.glob("*.toml")):
        raw = tomllib.loads(path.read_text(encoding="utf-8"))
        pack = DomainPack.model_validate(raw)
        packs[pack.id] = pack
    return packs
