#!/usr/bin/env python3
"""Verify and update workspace crate version consistency across vaeljs."""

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

EXPECTED_PACKAGES: tuple[str, ...] = (
    "vaeljs-module-policy",
    "vaeljs-dts",
    "vaeljs-builtins",
    "vaeljs-std",
    "vaeljs-sqlite",
    "vaeljs-dbapi",
    "vaeljs-messaging-core",
    "vaeljs-manifest",
    "vaeljs-node-core",
    "vaeljs-remote",
    "vaeljs-lsp",
    "vaeljs-npm",
    "vaeljs-ffi",
    "vaeljs-lite-core",
    "vaeljs-lite",
    "vaeljs-napi",
    "vaeljs-core",
    "vaeljs",
)
EXPECTED_SET: frozenset[str] = frozenset(EXPECTED_PACKAGES)

SEMVER_RE = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)"
    r"(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$"
)
SECTION_RE = re.compile(r"^\s*\[([^\[\]]+)\]\s*(?:#.*)?$")
VERSION_KV_RE = re.compile(r'^(\s*version\s*=\s*)"([^"]*)"(.*)$')
INLINE_VERSION_RE = re.compile(r'(\bversion\s*=\s*)"([^"]*)"')


def repo_root_from_script() -> pathlib.Path:
    return pathlib.Path(__file__).resolve().parent.parent


def load_toml(path: pathlib.Path) -> dict[str, Any]:
    try:
        with path.open("rb") as f:
            return tomllib.load(f)
    except FileNotFoundError as exc:
        raise ValueError(f"missing manifest: {path}") from exc
    except tomllib.TOMLDecodeError as exc:
        raise ValueError(f"invalid TOML in {path}: {exc}") from exc


def iter_dep_tables(manifest: dict[str, Any]) -> list[tuple[str, dict[str, Any]]]:
    tables: list[tuple[str, dict[str, Any]]] = []
    for section in ("dependencies", "dev-dependencies", "build-dependencies"):
        tbl = manifest.get(section)
        if isinstance(tbl, dict):
            tables.append((section, tbl))
    target_tbl = manifest.get("target")
    if isinstance(target_tbl, dict):
        for cfg, cfg_tbl in target_tbl.items():
            if not isinstance(cfg_tbl, dict):
                continue
            for section in ("dependencies", "dev-dependencies", "build-dependencies"):
                tbl = cfg_tbl.get(section)
                if isinstance(tbl, dict):
                    tables.append((f"target.{cfg}.{section}", tbl))
    return tables


def verify_manifests(root: pathlib.Path, *, check_metadata: bool = True) -> list[str]:
    errors: list[str] = []

    root_manifest_path = root / "Cargo.toml"
    try:
        root_toml = load_toml(root_manifest_path)
    except ValueError as exc:
        return [str(exc)]

    ws = root_toml.get("workspace")
    if not isinstance(ws, dict):
        return [f"{root_manifest_path}: missing [workspace] table"]

    members = ws.get("members")
    if not isinstance(members, list):
        errors.append(f"{root_manifest_path}: missing [workspace].members list")
        members_list: list[str] = []
    else:
        members_list = [str(m) for m in members]
        if len(members_list) != len(set(members_list)):
            errors.append(f"{root_manifest_path}: duplicate entries in [workspace].members")
        if set(members_list) != EXPECTED_SET:
            missing = sorted(EXPECTED_SET - set(members_list))
            extra = sorted(set(members_list) - EXPECTED_SET)
            errors.append(
                f"{root_manifest_path}: [workspace].members mismatch "
                f"(missing={missing}, extra={extra})"
            )

    ws_pkg = ws.get("package")
    if not isinstance(ws_pkg, dict):
        errors.append(f"{root_manifest_path}: missing [workspace.package] table")
        return errors

    version = ws_pkg.get("version")
    if not isinstance(version, str) or not version:
        errors.append(f"{root_manifest_path}: [workspace.package].version must be a non-empty string")
        return errors
    if not SEMVER_RE.match(version):
        errors.append(f"{root_manifest_path}: invalid SemVer version {version!r}")

    if ws_pkg.get("publish") is not True:
        errors.append(
            f"{root_manifest_path}: [workspace.package].publish must be true, got {ws_pkg.get('publish')!r}"
        )

    ws_deps = ws.get("dependencies")
    if not isinstance(ws_deps, dict):
        errors.append(f"{root_manifest_path}: missing [workspace.dependencies] table")
    else:
        expected_pin = f"={version}"
        for dep_name, dep_spec in ws_deps.items():
            is_internal_name = dep_name in EXPECTED_SET
            has_path = isinstance(dep_spec, dict) and "path" in dep_spec
            if not (is_internal_name or has_path):
                continue
            if not isinstance(dep_spec, dict):
                errors.append(
                    f"{root_manifest_path}: [workspace.dependencies].{dep_name} must be an inline table with path and exact version"
                )
                continue
            if dep_name not in EXPECTED_SET:
                errors.append(
                    f"{root_manifest_path}: unexpected internal path dependency {dep_name!r} in [workspace.dependencies]"
                )
                continue
            if dep_spec.get("path") != dep_name:
                errors.append(
                    f"{root_manifest_path}: [workspace.dependencies].{dep_name}.path must be {dep_name!r}, "
                    f"got {dep_spec.get('path')!r}"
                )
            if dep_spec.get("version") != expected_pin:
                errors.append(
                    f"{root_manifest_path}: [workspace.dependencies].{dep_name}.version must be {expected_pin!r}, "
                    f"got {dep_spec.get('version')!r}"
                )

    for pkg_name in EXPECTED_PACKAGES:
        pkg_dir = root / pkg_name
        manifest_path = pkg_dir / "Cargo.toml"
        try:
            pkg_toml = load_toml(manifest_path)
        except ValueError as exc:
            errors.append(str(exc))
            continue

        pkg = pkg_toml.get("package")
        if not isinstance(pkg, dict):
            errors.append(f"{manifest_path}: missing [package] table")
            continue

        if pkg.get("name") != pkg_name:
            errors.append(f"{manifest_path}: [package].name must be {pkg_name!r}, got {pkg.get('name')!r}")
        if pkg.get("version") != {"workspace": True}:
            errors.append(f"{manifest_path}: must set version.workspace = true, got {pkg.get('version')!r}")
        if pkg.get("publish") != {"workspace": True}:
            errors.append(f"{manifest_path}: must set publish.workspace = true, got {pkg.get('publish')!r}")
        if pkg.get("readme") != "README.md":
            errors.append(f"{manifest_path}: must set readme = \"README.md\", got {pkg.get('readme')!r}")

        for doc_file in ("README.md", "LICENSE.md"):
            doc_path = pkg_dir / doc_file
            if not doc_path.is_file():
                errors.append(f"{doc_path}: missing required crate file")
            elif doc_path.stat().st_size == 0:
                errors.append(f"{doc_path}: required crate file is empty")

        for section_name, dep_table in iter_dep_tables(pkg_toml):
            for dep_key, dep_val in dep_table.items():
                real_name = dep_val.get("package", dep_key) if isinstance(dep_val, dict) else dep_key
                has_path = isinstance(dep_val, dict) and "path" in dep_val
                if real_name not in EXPECTED_SET and not has_path:
                    continue
                if not isinstance(dep_val, dict) or dep_val.get("workspace") is not True:
                    errors.append(
                        f"{manifest_path} [{section_name}].{dep_key}: sibling dependency must use workspace = true"
                    )
                    continue
                if "version" in dep_val:
                    errors.append(
                        f"{manifest_path} [{section_name}].{dep_key}: hardcoded inline version pin is forbidden"
                    )
                if "path" in dep_val:
                    errors.append(
                        f"{manifest_path} [{section_name}].{dep_key}: hardcoded inline path is forbidden"
                    )

    wasm_manifest_path = root / "vaeljs-playground-wasm" / "Cargo.toml"
    try:
        wasm_toml = load_toml(wasm_manifest_path)
    except ValueError as exc:
        errors.append(str(exc))
    else:
        wasm_deps = wasm_toml.get("dependencies")
        lite_core_dep = wasm_deps.get("vaeljs-lite-core") if isinstance(wasm_deps, dict) else None
        if not isinstance(lite_core_dep, dict):
            errors.append(f"{wasm_manifest_path}: missing [dependencies].vaeljs-lite-core table")
        else:
            if lite_core_dep.get("path") != "../vaeljs-lite-core":
                errors.append(
                    f"{wasm_manifest_path}: vaeljs-lite-core path must be '../vaeljs-lite-core', "
                    f"got {lite_core_dep.get('path')!r}"
                )
            if lite_core_dep.get("version") not in (version, f"={version}"):
                errors.append(
                    f"{wasm_manifest_path}: vaeljs-lite-core version must be {version!r} or '={version}', "
                    f"got {lite_core_dep.get('version')!r}"
                )

    if check_metadata:
        cmd = [
            "cargo",
            "metadata",
            "--offline",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
            str(root_manifest_path),
        ]
        try:
            proc = subprocess.run(cmd, check=True, capture_output=True, text=True)
        except subprocess.CalledProcessError as exc:
            stderr = (exc.stderr or "").strip()
            errors.append(f"cargo metadata --offline failed (exit {exc.returncode}): {stderr}")
            return errors

        meta = json.loads(proc.stdout)
        ws_ids = set(meta.get("workspace_members", []))
        ws_pkgs = [p for p in meta.get("packages", []) if p.get("id") in ws_ids]
        meta_names = {p.get("name") for p in ws_pkgs}
        if meta_names != EXPECTED_SET:
            missing = sorted(EXPECTED_SET - meta_names)
            extra = sorted(meta_names - EXPECTED_SET)
            errors.append(
                f"cargo metadata workspace package set mismatch (missing={missing}, extra={extra})"
            )
        for p in ws_pkgs:
            if p.get("version") != version:
                errors.append(
                    f"cargo metadata: {p.get('name')} resolved to version {p.get('version')!r}, expected {version!r}"
                )
            if p.get("publish") == []:
                errors.append(
                    f"cargo metadata: {p.get('name')} has publish = false (publish == []), expected publishable"
                )

    return errors


def rewrite_root_cargo_toml(content: str, new_version: str) -> str:
    lines = content.splitlines(keepends=True)
    out: list[str] = []
    section = ""
    updated_ws_version = False
    updated_path_deps = 0

    for line in lines:
        sec_match = SECTION_RE.match(line)
        if sec_match:
            section = sec_match.group(1).strip()
            out.append(line)
            continue

        stripped = line.lstrip()
        if not stripped or stripped.startswith("#"):
            out.append(line)
            continue

        if section == "workspace.package":
            m = VERSION_KV_RE.match(line)
            if m:
                suffix = m.group(3)
                newline = "\n" if line.endswith("\n") else ""
                if suffix.endswith("\n"):
                    suffix = suffix[:-1]
                out.append(f'{m.group(1)}"{new_version}"{suffix}{newline}')
                updated_ws_version = True
                continue

        if section == "workspace.dependencies":
            if re.search(r'\bpath\s*=\s*"', line) and INLINE_VERSION_RE.search(line):
                key_match = re.match(r"^\s*([A-Za-z0-9_-]+)\s*=", line)
                if key_match and key_match.group(1) in EXPECTED_SET:
                    new_line, count = INLINE_VERSION_RE.subn(
                        rf'\1"={new_version}"', line, count=1
                    )
                    if count == 1:
                        updated_path_deps += 1
                    out.append(new_line)
                    continue

        out.append(line)

    if not updated_ws_version:
        raise ValueError("failed to locate [workspace.package] version in root Cargo.toml")
    if updated_path_deps == 0:
        raise ValueError("failed to locate any internal path dependency in [workspace.dependencies]")
    return "".join(out)


def rewrite_wasm_cargo_toml(content: str, new_version: str) -> str:
    lines = content.splitlines(keepends=True)
    out: list[str] = []
    section = ""
    updated = False

    for line in lines:
        sec_match = SECTION_RE.match(line)
        if sec_match:
            section = sec_match.group(1).strip()
            out.append(line)
            continue

        if section == "dependencies" and re.match(r"^\s*vaeljs-lite-core\s*=", line):
            new_line, count = INLINE_VERSION_RE.subn(rf'\1"{new_version}"', line, count=1)
            if count != 1:
                raise ValueError("failed to rewrite vaeljs-lite-core version in vaeljs-playground-wasm/Cargo.toml")
            out.append(new_line)
            updated = True
            continue

        out.append(line)

    if not updated:
        raise ValueError("failed to locate vaeljs-lite-core dependency in vaeljs-playground-wasm/Cargo.toml")
    return "".join(out)


def set_version(root: pathlib.Path, new_version: str) -> None:
    if not SEMVER_RE.match(new_version):
        raise ValueError(f"invalid SemVer version: {new_version!r}")

    root_path = root / "Cargo.toml"
    wasm_path = root / "vaeljs-playground-wasm" / "Cargo.toml"

    old_root_text = root_path.read_text(encoding="utf-8")
    old_wasm_text = wasm_path.read_text(encoding="utf-8")

    old_root_toml = tomllib.loads(old_root_text)
    old_ws_deps = old_root_toml.get("workspace", {}).get("dependencies", {})
    old_external_deps = {
        k: v
        for k, v in old_ws_deps.items()
        if k not in EXPECTED_SET and not (isinstance(v, dict) and "path" in v)
    }

    new_root_text = rewrite_root_cargo_toml(old_root_text, new_version)
    new_wasm_text = rewrite_wasm_cargo_toml(old_wasm_text, new_version)

    new_root_toml = tomllib.loads(new_root_text)
    new_ws_deps = new_root_toml.get("workspace", {}).get("dependencies", {})
    new_external_deps = {
        k: v
        for k, v in new_ws_deps.items()
        if k not in EXPECTED_SET and not (isinstance(v, dict) and "path" in v)
    }
    if old_external_deps != new_external_deps:
        raise ValueError("internal guard: external dependencies changed unexpectedly during rewrite")

    root_path.write_text(new_root_text, encoding="utf-8")
    wasm_path.write_text(new_wasm_text, encoding="utf-8")


def _make_fixture_repo(base: pathlib.Path, version: str = "0.0.0-alpha.3") -> pathlib.Path:
    root = base / "repo"
    root.mkdir(parents=True)

    members_toml = ",\n".join(f'    "{name}"' for name in EXPECTED_PACKAGES)
    ws_deps_lines = [
        f'{name} = {{ version = "={version}", path = "{name}" }}'
        for name in EXPECTED_PACKAGES
        if name not in ("vaeljs", "vaeljs-lite")
    ]
    ws_deps_lines.append('neotales-age = "=0.0.0-alpha.1"')
    ws_deps_lines.append('neotales-ssh = "=0.0.0-alpha.2"')
    ws_deps_lines.append('serde = { version = "1", features = ["derive"] }')

    (root / "Cargo.toml").write_text(
        "[workspace]\n"
        'resolver = "3"\n'
        f"members = [\n{members_toml},\n]\n"
        'exclude = ["vaeljs-playground-wasm"]\n\n'
        "[workspace.package]\n"
        f'version = "{version}"\n'
        "publish = true\n"
        'edition = "2024"\n\n'
        "[workspace.dependencies]\n"
        + "\n".join(ws_deps_lines)
        + "\n",
        encoding="utf-8",
    )

    for pkg in EXPECTED_PACKAGES:
        pkg_dir = root / pkg
        pkg_dir.mkdir()
        (pkg_dir / "README.md").write_text(f"# {pkg}\n", encoding="utf-8")
        (pkg_dir / "LICENSE.md").write_text("MIT\n", encoding="utf-8")
        extra_dep = ""
        if pkg == "vaeljs-manifest":
            extra_dep = "\n[dependencies]\nvaeljs-module-policy.workspace = true\n"
        elif pkg == "vaeljs-core":
            extra_dep = "\n[dev-dependencies]\nvaeljs-dts.workspace = true\n"
        (pkg_dir / "Cargo.toml").write_text(
            "[package]\n"
            f'name = "{pkg}"\n'
            "version.workspace = true\n"
            "publish.workspace = true\n"
            'edition.workspace = true\n'
            'readme = "README.md"\n'
            + extra_dep,
            encoding="utf-8",
        )

    wasm_dir = root / "vaeljs-playground-wasm"
    wasm_dir.mkdir()
    (wasm_dir / "Cargo.toml").write_text(
        "[package]\n"
        'name = "vaeljs-playground-wasm"\n'
        f'version = "{version}"\n'
        "publish = false\n\n"
        "[workspace]\n\n"
        "[dependencies]\n"
        f'vaeljs-lite-core = {{ version = "{version}", path = "../vaeljs-lite-core" }}\n',
        encoding="utf-8",
    )
    return root


def run_self_test(real_root: pathlib.Path) -> int:
    # 1. Verify real workspace cleanly.
    real_errors = verify_manifests(real_root, check_metadata=True)
    if real_errors:
        print("SELF-TEST FAIL: real workspace verification failed:", file=sys.stderr)
        for err in real_errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    with tempfile.TemporaryDirectory(prefix="vaeljs-ver-selftest-") as tmp:
        tmp_path = pathlib.Path(tmp)

        # 2. Clean fixture passes TOML checks.
        fx = _make_fixture_repo(tmp_path)
        assert not verify_manifests(fx, check_metadata=False), "clean fixture must pass"

        # 3. --set updates root Cargo.toml + playground wasm and preserves neotales-* pins.
        set_version(fx, "0.1.0-beta.2")
        assert not verify_manifests(fx, check_metadata=False), "post-set fixture must pass"
        fx_root_toml = load_toml(fx / "Cargo.toml")
        assert fx_root_toml["workspace"]["package"]["version"] == "0.1.0-beta.2"
        assert fx_root_toml["workspace"]["dependencies"]["neotales-age"] == "=0.0.0-alpha.1"
        assert fx_root_toml["workspace"]["dependencies"]["neotales-ssh"] == "=0.0.0-alpha.2"
        assert fx_root_toml["workspace"]["dependencies"]["vaeljs-core"]["version"] == "=0.1.0-beta.2"
        fx_wasm_toml = load_toml(fx / "vaeljs-playground-wasm" / "Cargo.toml")
        assert fx_wasm_toml["dependencies"]["vaeljs-lite-core"]["version"] == "0.1.0-beta.2"

        # 4. Negative: missing README.md.
        bad_readme = tmp_path / "bad_readme"
        shutil.copytree(fx, bad_readme)
        (bad_readme / "vaeljs-dts" / "README.md").unlink()
        errs = verify_manifests(bad_readme, check_metadata=False)
        assert any("README.md" in e for e in errs), f"expected README.md error, got {errs}"

        # 5. Negative: missing LICENSE.md.
        bad_license = tmp_path / "bad_license"
        shutil.copytree(fx, bad_license)
        (bad_license / "vaeljs-dts" / "LICENSE.md").unlink()
        errs = verify_manifests(bad_license, check_metadata=False)
        assert any("LICENSE.md" in e for e in errs), f"expected LICENSE.md error, got {errs}"

        # 6. Negative: hardcoded sibling version pin.
        bad_pin = tmp_path / "bad_pin"
        shutil.copytree(fx, bad_pin)
        (bad_pin / "vaeljs-manifest" / "Cargo.toml").write_text(
            "[package]\n"
            'name = "vaeljs-manifest"\n'
            "version.workspace = true\n"
            "publish.workspace = true\n"
            'readme = "README.md"\n\n'
            "[dependencies]\n"
            'vaeljs-module-policy = { workspace = true, version = "=0.1.0-beta.2" }\n',
            encoding="utf-8",
        )
        errs = verify_manifests(bad_pin, check_metadata=False)
        assert any("hardcoded inline version pin" in e for e in errs), f"expected inline pin error, got {errs}"

        # 7. Negative: workspace.dependencies pin drift.
        bad_ws_dep = tmp_path / "bad_ws_dep"
        shutil.copytree(fx, bad_ws_dep)
        txt = (bad_ws_dep / "Cargo.toml").read_text(encoding="utf-8")
        (bad_ws_dep / "Cargo.toml").write_text(
            txt.replace('vaeljs-dts = { version = "=0.1.0-beta.2"', 'vaeljs-dts = { version = "=0.0.9"'),
            encoding="utf-8",
        )
        errs = verify_manifests(bad_ws_dep, check_metadata=False)
        assert any("vaeljs-dts.version" in e for e in errs), f"expected ws dep drift error, got {errs}"

        # 8. Negative: wasm drift.
        bad_wasm = tmp_path / "bad_wasm"
        shutil.copytree(fx, bad_wasm)
        wtxt = (bad_wasm / "vaeljs-playground-wasm" / "Cargo.toml").read_text(encoding="utf-8")
        (bad_wasm / "vaeljs-playground-wasm" / "Cargo.toml").write_text(
            wtxt.replace('version = "0.1.0-beta.2"', 'version = "0.0.1"'),
            encoding="utf-8",
        )
        errs = verify_manifests(bad_wasm, check_metadata=False)
        assert any("vaeljs-playground-wasm" in e for e in errs), f"expected wasm drift error, got {errs}"

        # 9. Negative: missing publish.workspace = true.
        bad_pub = tmp_path / "bad_pub"
        shutil.copytree(fx, bad_pub)
        ptxt = (bad_pub / "vaeljs-std" / "Cargo.toml").read_text(encoding="utf-8")
        (bad_pub / "vaeljs-std" / "Cargo.toml").write_text(
            ptxt.replace("publish.workspace = true", "publish = false"),
            encoding="utf-8",
        )
        errs = verify_manifests(bad_pub, check_metadata=False)
        assert any("publish.workspace = true" in e for e in errs), f"expected publish.workspace error, got {errs}"

    print("version-consistency.py self-test: PASS (9/9 checks)")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Verify or update vaeljs workspace crate versions.")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--verify", action="store_true", help="Verify version and manifest consistency.")
    mode.add_argument("--set", metavar="VERSION", help="Set workspace version and internal pins to VERSION.")
    mode.add_argument("--self-test", action="store_true", help="Run offline verification and rewrite self-tests.")
    parser.add_argument("--root", type=pathlib.Path, default=None, help="Override repository root path.")
    args = parser.parse_args(argv)

    root = (args.root or repo_root_from_script()).resolve()

    if args.self_test:
        return run_self_test(root)

    if args.set:
        try:
            set_version(root, args.set)
        except ValueError as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 1
        errors = verify_manifests(root, check_metadata=False)
        if errors:
            print("ERROR: post-update manifest check failed:", file=sys.stderr)
            for err in errors:
                print(f"  - {err}", file=sys.stderr)
            return 1
        print(
            f"Updated workspace version to {args.set} in Cargo.toml and vaeljs-playground-wasm/Cargo.toml.\n"
            "Next: run `cargo update --workspace` (if updating Cargo.lock) and `python3 eng/version-consistency.py --verify`."
        )
        return 0

    errors = verify_manifests(root, check_metadata=True)
    if errors:
        print("ERROR: version consistency verification failed:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    root_toml = load_toml(root / "Cargo.toml")
    version = root_toml["workspace"]["package"]["version"]
    print(f"version-consistency: OK (version={version}, packages={len(EXPECTED_PACKAGES)})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
