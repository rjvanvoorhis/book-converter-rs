#!/usr/bin/env python3
"""Enforces the crate dependency-direction rules from CLAUDE.md:

    bin -> adapter-* -> app -> domain

- every crate is named `domain`, `app`, `bin`, or `adapter-<name>`
- `domain` has no workspace dependencies, and only `thiserror`/`uuid` externally
- `app` may only depend on `domain` within the workspace
- `adapter-*` crates may only depend on `app`/`domain`, never each other or `bin`
- `bin` may depend on anything

Pure stdlib (`tomllib`, Python 3.11+) so it runs standalone via `python3 -I`.
"""

from __future__ import annotations

import sys
import tomllib
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
DOMAIN_ALLOWED_EXTERNAL = {"thiserror", "uuid"}


class Crate:
    def __init__(self, name: str, manifest_path: Path, members: set[str], external: set[str]):
        self.name = name
        self.manifest_path = manifest_path
        self.members = members  # workspace-member crates this crate depends on
        self.external = external  # non-workspace (crates.io) dependencies

    def kind(self) -> str:
        if self.name in ("domain", "app", "bin"):
            return self.name
        if self.name.startswith("adapter-"):
            return "adapter"
        return "invalid"

    def label(self) -> str:
        return f"{self.name} ({self.manifest_path.relative_to(REPO_ROOT)})"


def load_toml(path: Path) -> dict:
    with path.open("rb") as f:
        return tomllib.load(f)


def resolve_workspace_paths(root_manifest: dict) -> dict[str, Path]:
    """Maps each `[workspace.dependencies]` key that is a path dependency
    (e.g. `domain = { path = "crates/domain" }`) to the directory it points
    at, so per-crate `foo.workspace = true` deps can be resolved too."""
    paths = {}
    for name, spec in root_manifest.get("workspace", {}).get("dependencies", {}).items():
        if isinstance(spec, dict) and "path" in spec:
            paths[name] = (REPO_ROOT / spec["path"]).resolve()
    return paths


def crate_deps(
    manifest: dict,
    manifest_dir: Path,
    workspace_paths: dict[str, Path],
    path_to_name: dict[Path, str],
) -> tuple[set[str], set[str]]:
    """Splits a crate's dependency tables into (workspace-member crate
    names, external crate names). Covers `dependencies`, `dev-dependencies`,
    and `build-dependencies` -- a forbidden edge shouldn't get a pass just
    because it's test-only."""
    members: set[str] = set()
    external: set[str] = set()

    for table_name in ("dependencies", "dev-dependencies", "build-dependencies"):
        for dep_name, spec in manifest.get(table_name, {}).items():
            resolved_path: Path | None = None
            if isinstance(spec, dict) and spec.get("path"):
                resolved_path = (manifest_dir / spec["path"]).resolve()
            elif isinstance(spec, dict) and spec.get("workspace") and dep_name in workspace_paths:
                resolved_path = workspace_paths[dep_name]

            if resolved_path is not None and resolved_path in path_to_name:
                members.add(path_to_name[resolved_path])
            else:
                external.add(dep_name)

    return members, external


def check(crate: Crate) -> list[str]:
    kind = crate.kind()
    label = crate.label()

    if kind == "invalid":
        return [f"{label}: crate name must be `domain`, `app`, `bin`, or `adapter-<name>`"]

    if kind == "domain":
        violations = []
        if crate.members:
            violations.append(
                f"{label}: domain must have no workspace dependencies, "
                f"found: {', '.join(sorted(crate.members))}"
            )
        extra = crate.external - DOMAIN_ALLOWED_EXTERNAL
        if extra:
            violations.append(
                f"{label}: domain may only depend on "
                f"{'/'.join(sorted(DOMAIN_ALLOWED_EXTERNAL))} externally "
                f"(adding more needs an explicit discussion first); "
                f"found: {', '.join(sorted(extra))}"
            )
        return violations

    if kind == "app":
        illegal = crate.members - {"domain"}
        if illegal:
            return [
                f"{label}: app may only depend on domain within the workspace; "
                f"found: {', '.join(sorted(illegal))}"
            ]
        return []

    if kind == "adapter":
        illegal = crate.members - {"app", "domain"}
        if not illegal:
            return []
        other_adapters = {d for d in illegal if d.startswith("adapter-")}
        violations = []
        if other_adapters:
            violations.append(
                f"{label}: adapters never depend on each other "
                f"(found: {', '.join(sorted(other_adapters))}) -- "
                "add or reuse a port in `app` instead"
            )
        rest = illegal - other_adapters
        if rest:
            violations.append(
                f"{label}: adapters may only depend on app/domain within the "
                f"workspace; found: {', '.join(sorted(rest))}"
            )
        return violations

    # kind == "bin": the composition root may depend on anything.
    return []


def main() -> int:
    root_manifest = load_toml(REPO_ROOT / "Cargo.toml")
    workspace_paths = resolve_workspace_paths(root_manifest)

    manifest_paths = sorted(REPO_ROOT.glob("crates/*/Cargo.toml"))
    if not manifest_paths:
        print("no crates found under crates/*/Cargo.toml", file=sys.stderr)
        return 1

    manifests = {p: load_toml(p) for p in manifest_paths}
    path_to_name = {p.parent.resolve(): m["package"]["name"] for p, m in manifests.items()}

    crates = []
    for manifest_path, manifest in manifests.items():
        name = manifest["package"]["name"]
        members, external = crate_deps(
            manifest, manifest_path.parent, workspace_paths, path_to_name
        )
        crates.append(Crate(name, manifest_path, members, external))

    violations = [v for crate in crates for v in check(crate)]

    names = ", ".join(sorted(c.name for c in crates))
    print(f"checked {len(crates)} crate(s): {names}")

    if violations:
        print(f"\n{len(violations)} dependency-direction violation(s):")
        for v in violations:
            print(f"  - {v}")
        return 1

    print("dependency direction OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
