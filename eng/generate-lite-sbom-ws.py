#!/usr/bin/env python3
"""Prepare and verify an isolated workspace for the vjs-lite CycloneDX SBOM."""

from __future__ import annotations

import argparse
import json
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from typing import Any

EXCLUDED_MEMBERS: frozenset[str] = frozenset(
    {
        "vaeljs",
        "vaeljs-core",
        "vaeljs-dbapi",
        "vaeljs-lsp",
        "vaeljs-messaging-core",
    }
)

FORBIDDEN_CRATE_RE = re.compile(
    r"^(?:tokio|tokio-macros|v8|deno_v8|deno_core|sqlx|neotales-dbapi|neotales-migration|vaeljs-dbapi)(?:-|$)"
)
TOKIO_DEP_RE = re.compile(r"^(?:tokio|tokio-macros)(?:-|$)")

SUPPORTED_DBAPI_SECTIONS: frozenset[str] = frozenset(
    {"package", "features", "dependencies", "dev-dependencies", "build-dependencies"}
)


def repo_root_from_script() -> pathlib.Path:
    return pathlib.Path(__file__).resolve().parent.parent


def _toml_val(val: Any) -> str:
    if isinstance(val, dict):
        items = ", ".join(f"{k} = {_toml_val(inner)}" for k, inner in val.items())
        return f"{{ {items} }}"
    return json.dumps(val)


def _resolve_workspace_dep(
    name: str,
    spec: Any,
    ws_deps: dict[str, Any],
) -> Any:
    if isinstance(spec, dict) and spec.get("workspace"):
        if name not in ws_deps:
            raise ValueError(f"missing [workspace.dependencies].{name} for vaeljs-dbapi")
        base = ws_deps[name]
        merged: dict[str, Any] = {"version": base} if isinstance(base, str) else dict(base)
        for key, val in spec.items():
            if key == "workspace":
                continue
            if key == "features" and "features" in merged:
                merged["features"] = list(dict.fromkeys([*merged["features"], *val]))
            else:
                merged[key] = val
        return merged
    return spec


def _materialize_dbapi_manifest(
    src_manifest: pathlib.Path,
    ws_pkg: dict[str, Any],
    ws_deps: dict[str, Any],
) -> str:
    with src_manifest.open("rb") as f:
        dbapi = tomllib.load(f)

    unexpected_sections = set(dbapi.keys()) - SUPPORTED_DBAPI_SECTIONS
    if unexpected_sections:
        raise ValueError(
            f"unexpected sections in {src_manifest}: {sorted(unexpected_sections)}"
        )

    lines: list[str] = ["[package]\n"]
    for key, val in dbapi["package"].items():
        if isinstance(val, dict) and val.get("workspace"):
            if key not in ws_pkg:
                raise ValueError(f"missing [workspace.package].{key} for vaeljs-dbapi")
            val = ws_pkg[key]
        lines.append(f"{key} = {_toml_val(val)}\n")

    for section in ("features", "dependencies", "dev-dependencies", "build-dependencies"):
        if section in dbapi:
            lines.append(f"\n[{section}]\n")
            for key, val in dbapi[section].items():
                if section != "features":
                    val = _resolve_workspace_dep(key, val, ws_deps)
                lines.append(f"{key} = {_toml_val(val)}\n")

    return "".join(lines)


def prepare_workspace(root: pathlib.Path, dest_dir: pathlib.Path) -> dict[str, Any]:
    """Create the isolated vjs-lite workspace in dest_dir."""
    root_toml = root / "Cargo.toml"
    root_lock = root / "Cargo.lock"
    raw_toml = root_toml.read_text(encoding="utf-8")

    out_lines: list[str] = []
    inserted_exclude = False
    for line in raw_toml.splitlines(keepends=True):
        if line.lstrip().startswith("exclude = ["):
            line = re.sub(r'^(\s*exclude\s*=\s*\[)', r'\1"vaeljs-dbapi", ', line)
            inserted_exclude = True
        member_match = re.match(r'^\s*"([^"]+)",\s*$', line)
        if member_match and member_match.group(1) in EXCLUDED_MEMBERS:
            continue
        out_lines.append(line)

    if not inserted_exclude:
        raise ValueError("could not locate `exclude = [...]` line in root Cargo.toml")

    isolated_toml = "".join(out_lines)
    parsed = tomllib.loads(isolated_toml)
    ws = parsed["workspace"]
    members: list[str] = ws["members"]
    default_members: list[str] = ws["default-members"]

    if "vaeljs-lite" not in members:
        raise ValueError("vaeljs-lite missing from isolated workspace members")
    leaked_members = sorted(set(members) & EXCLUDED_MEMBERS)
    if leaked_members:
        raise ValueError(f"excluded crates still in members: {leaked_members}")
    leaked_defaults = sorted(set(default_members) & EXCLUDED_MEMBERS)
    if leaked_defaults:
        raise ValueError(f"excluded crates still in default-members: {leaked_defaults}")
    if "vaeljs-dbapi" not in ws.get("exclude", []):
        raise ValueError("vaeljs-dbapi must be in isolated workspace.exclude")
    if "patch" in parsed:
        raise ValueError("[patch] section must not remain in isolated Cargo.toml")

    dest_dir.mkdir(parents=True, exist_ok=True)
    (dest_dir / "Cargo.toml").write_text(isolated_toml, encoding="utf-8")
    shutil.copy2(root_lock, dest_dir / "Cargo.lock")

    for crate in [*members, "vaeljs-dbapi"]:
        src_crate = root / crate
        dst_crate = dest_dir / crate
        if dst_crate.exists():
            shutil.rmtree(dst_crate)
        shutil.copytree(
            src_crate,
            dst_crate,
            symlinks=True,
            ignore=shutil.ignore_patterns("target"),
        )

    materialized_dbapi = _materialize_dbapi_manifest(
        root / "vaeljs-dbapi" / "Cargo.toml",
        ws["package"],
        ws["dependencies"],
    )
    (dest_dir / "vaeljs-dbapi" / "Cargo.toml").write_text(
        materialized_dbapi, encoding="utf-8"
    )
    return {"members": members, "default_members": default_members}


def _lock_packages(lock_path: pathlib.Path) -> set[tuple[str, str, str | None, str | None]]:
    with lock_path.open("rb") as f:
        data = tomllib.load(f)
    pkgs = data.get("package", [])
    return {
        (p["name"], p["version"], p.get("source"), p.get("checksum"))
        for p in pkgs
    }


def assert_lockfile_subset(root_lock: pathlib.Path, lite_lock: pathlib.Path) -> int:
    root_pkgs = _lock_packages(root_lock)
    lite_pkgs = _lock_packages(lite_lock)
    if not lite_pkgs:
        raise ValueError(f"isolated lockfile has no packages: {lite_lock}")
    unexpected = lite_pkgs - root_pkgs
    if unexpected:
        sample = sorted(unexpected)[:5]
        raise ValueError(
            f"isolated vjs-lite Cargo.lock diverged from root Cargo.lock: {sample}"
        )
    return len(lite_pkgs)


def assert_graph_isolated(meta: dict[str, Any]) -> int:
    packages_by_id = {pkg["id"]: pkg["name"] for pkg in meta.get("packages", [])}
    nodes = (meta.get("resolve") or {}).get("nodes")
    if not nodes:
        raise ValueError("cargo metadata resolve.nodes is empty or missing")

    forbidden_found: set[str] = set()
    deno_error_tokio_deps: set[str] = set()

    for node in nodes:
        node_id = node["id"]
        pkg_name = packages_by_id.get(node_id, node_id)
        if FORBIDDEN_CRATE_RE.match(pkg_name):
            forbidden_found.add(pkg_name)
        if pkg_name == "deno_error":
            for dep_id in node.get("dependencies", []):
                dep_name = packages_by_id.get(dep_id, dep_id)
                if TOKIO_DEP_RE.match(dep_name):
                    deno_error_tokio_deps.add(dep_name)

    if forbidden_found:
        raise ValueError(
            f"forbidden crate(s) in isolated vjs-lite resolve graph: {sorted(forbidden_found)}"
        )
    if deno_error_tokio_deps:
        raise ValueError(
            f"deno_error pulled tokio dependency(ies) in vjs-lite resolve graph: {sorted(deno_error_tokio_deps)}"
        )
    return len(nodes)


def verify_workspace(
    root: pathlib.Path,
    dest_dir: pathlib.Path,
    platform: str | None = None,
    offline: bool = False,
) -> tuple[int, int]:
    """Verify Cargo.lock subset and graph isolation for the prepared workspace."""
    assert_lockfile_subset(root / "Cargo.lock", dest_dir / "Cargo.lock")

    # Note: do not pass `--locked` here because `prepare_workspace` copies the
    # full root `Cargo.lock` (including excluded workspace members); `cargo metadata`
    # prunes those excluded crates from `dest_dir/Cargo.lock`, and the second
    # `assert_lockfile_subset` check below verifies no crate was added or upgraded.
    cmd = [
        "cargo",
        "metadata",
        "--manifest-path",
        str(dest_dir / "Cargo.toml"),
        "--format-version",
        "1",
    ]
    if offline:
        cmd.append("--offline")
    if platform:
        cmd.extend(["--filter-platform", platform])

    proc = subprocess.run(cmd, check=False, capture_output=True, text=True)
    if proc.returncode != 0:
        stderr = (proc.stderr or "").strip()
        mode = " --offline" if offline else ""
        raise RuntimeError(
            f"cargo metadata{mode} failed (exit {proc.returncode}): {stderr}"
        )

    lock_count = assert_lockfile_subset(root / "Cargo.lock", dest_dir / "Cargo.lock")
    meta = json.loads(proc.stdout)
    node_count = assert_graph_isolated(meta)
    return lock_count, node_count


def _expect_raises(fn: Any, needle: str, label: str) -> None:
    try:
        fn()
    except ValueError as exc:
        if needle not in str(exc):
            raise AssertionError(f"{label}: expected {needle!r} in {str(exc)!r}") from exc
        return
    raise AssertionError(f"{label}: expected ValueError containing {needle!r}")


def run_self_test(root: pathlib.Path, offline: bool = False) -> int:
    with tempfile.TemporaryDirectory(prefix="vaeljs-lite-sbom-selftest-") as tmp:
        dest = pathlib.Path(tmp) / "lite-ws"
        info = prepare_workspace(root, dest)
        lock_count, node_count = verify_workspace(
            root, dest, platform="x86_64-unknown-linux-gnu", offline=offline
        )

        # Verify negative/failure detection paths against synthetic perturbations.
        synthetic_forbidden = {
            "packages": [{"id": "tokio 1.0.0", "name": "tokio"}],
            "resolve": {"nodes": [{"id": "tokio 1.0.0", "dependencies": []}]},
        }
        _expect_raises(
            lambda: assert_graph_isolated(synthetic_forbidden),
            "forbidden crate(s)",
            "forbidden crate detection",
        )

        synthetic_deno_error = {
            "packages": [
                {"id": "deno_error 0.7.0", "name": "deno_error"},
                {"id": "tokio-util 0.7.0", "name": "tokio-util"},
            ],
            "resolve": {
                "nodes": [
                    {"id": "deno_error 0.7.0", "dependencies": ["tokio-util 0.7.0"]},
                ]
            },
        }
        _expect_raises(
            lambda: assert_graph_isolated(synthetic_deno_error),
            "deno_error pulled tokio",
            "deno_error tokio dep detection",
        )

        diverged_lock = pathlib.Path(tmp) / "diverged.lock"
        diverged_lock.write_text(
            '[[package]]\nname = "bogus-crate"\nversion = "9.9.9"\n',
            encoding="utf-8",
        )
        _expect_raises(
            lambda: assert_lockfile_subset(root / "Cargo.lock", diverged_lock),
            "diverged from root Cargo.lock",
            "Cargo.lock divergence detection",
        )

    print(
        f"generate-lite-sbom-ws: PASS ({len(info['members'])} members, "
        f"{lock_count} lock pkgs, {node_count} resolved nodes, 3 negative checks)"
    )
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Prepare and verify an isolated vjs-lite workspace for CycloneDX SBOM generation."
    )
    parser.add_argument(
        "--root",
        type=pathlib.Path,
        default=None,
        help="Override repository root path.",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run workspace preparation and isolation verification in a temporary directory.",
    )
    parser.add_argument(
        "--offline",
        action="store_true",
        help="Pass --offline to cargo metadata (for airgapped environments).",
    )
    subparsers = parser.add_subparsers(dest="command")

    prep_p = subparsers.add_parser(
        "prepare", help="Create isolated vjs-lite workspace in <dest_dir>."
    )
    prep_p.add_argument("dest_dir", type=pathlib.Path)

    verify_p = subparsers.add_parser(
        "verify", help="Verify Cargo.lock subset and isolated dependency graph."
    )
    verify_p.add_argument("dest_dir", type=pathlib.Path)
    verify_p.add_argument(
        "--platform",
        default=None,
        help="Optional cargo metadata --filter-platform target triple.",
    )
    verify_p.add_argument(
        "--offline",
        action="store_true",
        default=argparse.SUPPRESS,
        help="Pass --offline to cargo metadata (for airgapped environments).",
    )

    args = parser.parse_args(argv)
    root = (args.root or repo_root_from_script()).resolve()

    if args.self_test:
        return run_self_test(root, offline=args.offline)

    if args.command == "prepare":
        info = prepare_workspace(root, args.dest_dir.resolve())
        print(
            f"generate-lite-sbom-ws: prepared {len(info['members'])} members in {args.dest_dir}"
        )
        return 0

    if args.command == "verify":
        lock_count, node_count = verify_workspace(
            root,
            args.dest_dir.resolve(),
            platform=args.platform,
            offline=args.offline,
        )
        print(
            f"generate-lite-sbom-ws: verified ({lock_count} lock pkgs, {node_count} resolved nodes)"
        )
        return 0

    parser.print_help(sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
