#!/usr/bin/env python3
"""Prepare and verify an isolated workspace for the vjs-lite CycloneDX SBOM,
and normalize CycloneDX serialNumber metadata via ensure-cdx-serial."""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import tomllib
import uuid
from typing import Any

EXCLUDED_MEMBERS: frozenset[str] = frozenset(
    {
        "vaeljs",
        "vaeljs-core",
        "vaeljs-dbapi",
        "vaeljs-lsp",
        "vaeljs-messaging-core",
        "vaeljs-napi",
    }
)

FORBIDDEN_CRATE_RE = re.compile(
    # `libloading`/`libffi` are intentionally part of the default native Lite
    # graph through `vaeljs-ffi` (`node:ffi`), as are `rusqlite`/`libsqlite3-sys`
    # through `vaeljs-sqlite` (`node:sqlite`). `vaeljs-napi`, V8, tokio, hyper,
    # prost, and the database crates remain forbidden.
    r"^(?:tokio|tokio-macros|v8|deno_v8|deno_core|hyper|prost|sqlx|neotales-dbapi|neotales-migration|vaeljs-dbapi|vaeljs-napi)(?:-|$)"
)
TOKIO_DEP_RE = re.compile(r"^(?:tokio|tokio-macros)(?:-|$)")

SUPPORTED_DBAPI_SECTIONS: frozenset[str] = frozenset(
    {"package", "features", "dependencies", "dev-dependencies", "build-dependencies"}
)
CDX_SERIAL_RE = re.compile(
    r"^urn:uuid:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
)
VALID_CDX_NAMES: frozenset[str] = frozenset({"vjs", "vjs-lite"})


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


def ensure_cdx_serial(
    cdx_json_path: pathlib.Path,
    name: str,
    tag: str,
    commit: str,
) -> str:
    """Ensure CycloneDX JSON SBOM has a valid top-level serialNumber."""
    if name not in VALID_CDX_NAMES:
        raise ValueError(f"unsupported SBOM name {name!r}; expected one of {sorted(VALID_CDX_NAMES)}")
    if not tag.strip():
        raise ValueError("tag must be non-empty")
    if not commit.strip():
        raise ValueError("commit must be non-empty")

    raw_text = cdx_json_path.read_text(encoding="utf-8")
    data = json.loads(raw_text)
    if not isinstance(data, dict):
        raise ValueError(f"{cdx_json_path}: CycloneDX SBOM must be a JSON object")
    if data.get("bomFormat") != "CycloneDX":
        raise ValueError(
            f"{cdx_json_path}: expected bomFormat == 'CycloneDX', got {data.get('bomFormat')!r}"
        )
    spec_version = data.get("specVersion")
    if not isinstance(spec_version, str) or not spec_version.strip():
        raise ValueError(f"{cdx_json_path}: missing or empty specVersion")

    existing_serial = data.get("serialNumber")
    if isinstance(existing_serial, str) and CDX_SERIAL_RE.fullmatch(existing_serial):
        return existing_serial

    deterministic_uuid = uuid.uuid5(
        uuid.NAMESPACE_URL, f"https://vaeljs.com/sbom/{name}/{tag}/{commit}"
    )
    serial = f"urn:uuid:{deterministic_uuid}"

    updated: dict[str, Any] = {}
    for key, val in data.items():
        if key == "serialNumber":
            continue
        updated[key] = val
        if key == "specVersion":
            updated["serialNumber"] = serial
    if "serialNumber" not in updated:
        updated["serialNumber"] = serial

    payload = json.dumps(updated, indent=2) + "\n"
    st_mode = stat.S_IMODE(cdx_json_path.stat().st_mode)
    tmp_path: pathlib.Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="w",
            encoding="utf-8",
            dir=cdx_json_path.parent,
            prefix=f".{cdx_json_path.name}.",
            suffix=".tmp",
            delete=False,
        ) as tmp_file:
            tmp_path = pathlib.Path(tmp_file.name)
            tmp_file.write(payload)
            tmp_file.flush()
            os.fsync(tmp_file.fileno())
        os.chmod(tmp_path, st_mode)
        os.replace(tmp_path, cdx_json_path)
    except BaseException:
        if tmp_path is not None and tmp_path.exists():
            tmp_path.unlink(missing_ok=True)
        raise

    return serial


def _expect_raises(fn: Any, needle: str, label: str) -> None:
    try:
        fn()
    except ValueError as exc:
        if needle not in str(exc):
            raise AssertionError(f"{label}: expected {needle!r} in {str(exc)!r}") from exc
        return
    raise AssertionError(f"{label}: expected ValueError containing {needle!r}")


def _test_ensure_cdx_serial(tmp_dir: pathlib.Path) -> int:
    sample_cdx = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "components": [{"name": "vaeljs", "version": "0.1.0"}],
    }

    # 1. Inject deterministic serialNumber when omitted and verify idempotency.
    cdx_a = tmp_dir / "vjs.cdx.json"
    cdx_b = tmp_dir / "vjs-copy.cdx.json"
    cdx_a.write_text(json.dumps(sample_cdx, indent=2) + "\n", encoding="utf-8")
    cdx_b.write_text(json.dumps(sample_cdx, indent=2) + "\n", encoding="utf-8")

    rc = main(
        [
            "ensure-cdx-serial",
            str(cdx_a),
            "--name",
            "vjs",
            "--tag",
            "v0.0.0-alpha.8",
            "--commit",
            "deadbeef1234",
        ]
    )
    assert rc == 0, f"ensure-cdx-serial CLI failed with {rc}"
    first_bytes = cdx_a.read_text(encoding="utf-8")
    assert first_bytes.endswith("\n"), "output JSON must end with trailing newline"

    parsed = json.loads(first_bytes)
    serial = parsed.get("serialNumber")
    assert isinstance(serial, str) and CDX_SERIAL_RE.fullmatch(serial), (
        f"invalid generated serialNumber: {serial!r}"
    )
    keys = list(parsed.keys())
    assert keys.index("serialNumber") == keys.index("specVersion") + 1, (
        f"serialNumber not placed immediately after specVersion: {keys}"
    )

    # Re-running on the already-updated file and on a fresh copy produces byte-identical output.
    ensure_cdx_serial(cdx_a, "vjs", "v0.0.0-alpha.8", "deadbeef1234")
    assert cdx_a.read_text(encoding="utf-8") == first_bytes, "second run was not byte-identical"
    ensure_cdx_serial(cdx_b, "vjs", "v0.0.0-alpha.8", "deadbeef1234")
    assert cdx_b.read_text(encoding="utf-8") == first_bytes, "independent run was not byte-identical"

    # Different name / tag / commit must produce distinct UUIDs.
    serial_lite = ensure_cdx_serial(
        _write_json(tmp_dir / "diff-name.cdx.json", sample_cdx),
        "vjs-lite",
        "v0.0.0-alpha.8",
        "deadbeef1234",
    )
    serial_tag = ensure_cdx_serial(
        _write_json(tmp_dir / "diff-tag.cdx.json", sample_cdx),
        "vjs",
        "v0.0.0-alpha.9",
        "deadbeef1234",
    )
    serial_commit = ensure_cdx_serial(
        _write_json(tmp_dir / "diff-commit.cdx.json", sample_cdx),
        "vjs",
        "v0.0.0-alpha.8",
        "cafebabe5678",
    )
    assert len({serial, serial_lite, serial_tag, serial_commit}) == 4, (
        "distinct (name, tag, commit) inputs collided"
    )

    # 2. Preserve an existing valid serialNumber (lowercase urn:uuid: prefix, mixed-case hex) verbatim.
    preserved_serial = "urn:uuid:12345678-1234-4234-8234-1234567890AB"
    preserved_path = tmp_dir / "preserved.cdx.json"
    preserved_text = (
        json.dumps(
            {
                "bomFormat": "CycloneDX",
                "specVersion": "1.5",
                "serialNumber": preserved_serial,
                "version": 1,
            },
            indent=2,
        )
        + "\n"
    )
    preserved_path.write_text(preserved_text, encoding="utf-8")
    returned = ensure_cdx_serial(preserved_path, "vjs", "v0.0.0-alpha.8", "deadbeef1234")
    assert returned == preserved_serial, f"expected {preserved_serial!r}, got {returned!r}"
    assert preserved_path.read_text(encoding="utf-8") == preserved_text, (
        "existing valid serialNumber file was modified"
    )

    # 3. Replace invalid serialNumber (and uppercase URN:UUID: prefix) with deterministic UUIDv5.
    invalid_serial_path = _write_json(
        tmp_dir / "invalid-serial.cdx.json",
        {**sample_cdx, "serialNumber": "not-a-urn-uuid"},
    )
    replaced = ensure_cdx_serial(invalid_serial_path, "vjs", "v0.0.0-alpha.8", "deadbeef1234")
    assert replaced == serial, f"expected replacement {serial!r}, got {replaced!r}"
    assert invalid_serial_path.read_text(encoding="utf-8") == first_bytes, (
        "replaced invalid serialNumber file was not byte-identical to canonical output"
    )

    uppercase_urn_path = _write_json(
        tmp_dir / "uppercase-urn.cdx.json",
        {**sample_cdx, "serialNumber": "URN:UUID:12345678-1234-4234-8234-1234567890ab"},
    )
    replaced_upper = ensure_cdx_serial(
        uppercase_urn_path, "vjs", "v0.0.0-alpha.8", "deadbeef1234"
    )
    assert replaced_upper == serial, f"expected replacement {serial!r}, got {replaced_upper!r}"
    assert uppercase_urn_path.read_text(encoding="utf-8") == first_bytes, (
        "replaced uppercase URN file was not byte-identical to canonical output"
    )
    assert [p for p in tmp_dir.iterdir() if p.name.endswith(".tmp")] == [], (
        "leftover .tmp files found after atomic writes"
    )

    # 4. Fail closed on malformed/missing CycloneDX metadata.
    missing_bom = _write_json(tmp_dir / "missing-bom.cdx.json", {"specVersion": "1.5"})
    _expect_raises(
        lambda: ensure_cdx_serial(missing_bom, "vjs", "v0.0.0-alpha.8", "deadbeef1234"),
        "bomFormat",
        "missing bomFormat",
    )
    wrong_bom = _write_json(
        tmp_dir / "wrong-bom.cdx.json", {"bomFormat": "SPDX", "specVersion": "1.5"}
    )
    _expect_raises(
        lambda: ensure_cdx_serial(wrong_bom, "vjs", "v0.0.0-alpha.8", "deadbeef1234"),
        "bomFormat",
        "non-CycloneDX bomFormat",
    )
    missing_spec = _write_json(tmp_dir / "missing-spec.cdx.json", {"bomFormat": "CycloneDX"})
    _expect_raises(
        lambda: ensure_cdx_serial(missing_spec, "vjs", "v0.0.0-alpha.8", "deadbeef1234"),
        "specVersion",
        "missing specVersion",
    )
    empty_spec = _write_json(
        tmp_dir / "empty-spec.cdx.json", {"bomFormat": "CycloneDX", "specVersion": "  "}
    )
    _expect_raises(
        lambda: ensure_cdx_serial(empty_spec, "vjs", "v0.0.0-alpha.8", "deadbeef1234"),
        "specVersion",
        "empty specVersion",
    )
    non_obj = tmp_dir / "non-obj.cdx.json"
    non_obj.write_text("[]\n", encoding="utf-8")
    _expect_raises(
        lambda: ensure_cdx_serial(non_obj, "vjs", "v0.0.0-alpha.8", "deadbeef1234"),
        "JSON object",
        "non-object JSON",
    )
    return 9


def _write_json(path: pathlib.Path, obj: Any) -> pathlib.Path:
    path.write_text(json.dumps(obj, indent=2) + "\n", encoding="utf-8")
    return path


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

        synthetic_hyper_prost = {
            "packages": [
                {"id": "hyper 1.0.0", "name": "hyper"},
                {"id": "prost-build 0.14.0", "name": "prost-build"},
            ],
            "resolve": {
                "nodes": [
                    {"id": "hyper 1.0.0", "dependencies": []},
                    {"id": "prost-build 0.14.0", "dependencies": []},
                ]
            },
        }
        _expect_raises(
            lambda: assert_graph_isolated(synthetic_hyper_prost),
            "forbidden crate(s)",
            "hyper/prost forbidden crate detection",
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

        cdx_checks = _test_ensure_cdx_serial(pathlib.Path(tmp))

    print(
        f"generate-lite-sbom-ws: PASS ({len(info['members'])} members, "
        f"{lock_count} lock pkgs, {node_count} resolved nodes, 3 negative checks, {cdx_checks} cdx-serial checks)"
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

    serial_p = subparsers.add_parser(
        "ensure-cdx-serial",
        help="Ensure a CycloneDX JSON SBOM has a valid top-level serialNumber.",
    )
    serial_p.add_argument("cdx_json_path", type=pathlib.Path)
    serial_p.add_argument(
        "--name",
        required=True,
        choices=sorted(VALID_CDX_NAMES),
        help="Artifact name component for deterministic UUIDv5 derivation.",
    )
    serial_p.add_argument(
        "--tag",
        required=True,
        help="Release tag for deterministic UUIDv5 derivation.",
    )
    serial_p.add_argument(
        "--commit",
        required=True,
        help="Commit SHA for deterministic UUIDv5 derivation.",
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

    if args.command == "ensure-cdx-serial":
        serial = ensure_cdx_serial(
            args.cdx_json_path.resolve(),
            name=args.name,
            tag=args.tag,
            commit=args.commit,
        )
        print(f"generate-lite-sbom-ws: serialNumber={serial} ({args.cdx_json_path})")
        return 0

    parser.print_help(sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
