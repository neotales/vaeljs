#!/usr/bin/env python3
"""Stage, verify, and check npm registry state for @vaeljs/types."""

from __future__ import annotations

import argparse
import hashlib
import http.client
import io
import json
import os
import pathlib
import posixpath
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request
from typing import Any

PACKAGE_NAME = "@vaeljs/types"
DEFAULT_REGISTRY = "https://registry.npmjs.org"
USER_AGENT = "vaeljs-npm-types-packager/1.0 (+https://github.com/vaelworks/vaeljs)"
HTTP_TIMEOUT_SECONDS = 30
HTTP_MAX_ATTEMPTS = 3
MAX_METADATA_BYTES = 16 * 1024 * 1024
MAX_TARBALL_BYTES = 32 * 1024 * 1024
MAX_TARBALL_MEMBER_BYTES = 4 * 1024 * 1024
MAX_TARBALL_UNCOMPRESSED_BYTES = 32 * 1024 * 1024
DISPOSABLE_LIB = "esnext.disposable"

SEMVER_RE = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)"
    r"(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$"
)
PRERELEASE_TAG_RE = re.compile(r"^(alpha|beta|rc)\.(0|[1-9]\d*)$")
REF_PATH_RE = re.compile(r'^///\s*<reference\s+path="([^"]+)"\s*/>\s*$')
REF_LIB_RE = re.compile(r'^///\s*<reference\s+lib="([^"]+)"\s*/>\s*$')
DECLARE_MODULE_RE = re.compile(r'(?m)^\s*declare\s+module\s+"([^"]+)"\s*\{')
EXPORT_DEFAULT_RE = re.compile(r"\bexport\s+default\b")
EXPORT_AS_DEFAULT_RE = re.compile(r"\bexport\s*\{[^}]*\bas\s+default\b")
AMBIENT_WEB_GLOBAL_NAMES = (
    "console",
    "Vael",
    "ReadableStream",
    "ReadableStreamBYOBRequest",
    "ReadableStreamDefaultController",
    "ReadableStreamDefaultReader",
    "WritableStream",
    "WritableStreamDefaultController",
    "WritableStreamDefaultWriter",
    "TransformStream",
    "TransformStreamDefaultController",
    "ByteLengthQueuingStrategy",
    "CountQueuingStrategy",
    "crypto",
    "Crypto",
    "SubtleCrypto",
    "CryptoKey",
    "TextEncoder",
    "TextDecoder",
    "atob",
    "btoa",
    "URL",
    "URLSearchParams",
    "URLPattern",
    "Blob",
    "File",
    "FormData",
    "Event",
    "CustomEvent",
    "EventTarget",
    "AbortController",
    "AbortSignal",
    "DOMException",
    "structuredClone",
    "queueMicrotask",
    "setTimeout",
    "clearTimeout",
    "setInterval",
    "clearInterval",
    "performance",
    "PerformanceEntry",
    "PerformanceMark",
    "PerformanceMeasure",
    "PerformanceObserver",
    "Headers",
    "Request",
    "Response",
    "fetch",
    "MessageChannel",
    "MessagePort",
    "BroadcastChannel",
    "MessageEvent",
    "WebSocket",
    "TextEncoderStream",
    "TextDecoderStream",
    "ErrorEvent",
    "CloseEvent",
    "CompressionStream",
    "DecompressionStream",
    "Navigator",
    "navigator",
    "Performance",
    "PerformanceObserverEntryList",
    "PerformanceResourceTiming",
    "reportError",
)
_AMBIENT_NAMES_PATTERN = "|".join(re.escape(name) for name in AMBIENT_WEB_GLOBAL_NAMES)
AMBIENT_CONST_BLOCK_RE = re.compile(
    rf'/\*\*(?:(?!\*/).)*?\*/\s*declare\s+(?:const|function)\s+(?:{_AMBIENT_NAMES_PATTERN})\b[^;]*;',
    re.DOTALL,
)
AMBIENT_CONST_LINE_RE = re.compile(
    rf'(?m)^\s*declare\s+(?:const|function)\s+(?:{_AMBIENT_NAMES_PATTERN})\b[^;]*;\s*$'
)
TOPLEVEL_TYPE_PREFIX_RE = re.compile(r"(?:interface|type)(?=\s+[A-Za-z_$][\w$]*\b)")
TOPLEVEL_DECLARE_RE = re.compile(r"(?m)^\s*declare\b")
AMBIENT_DECLARE_KW_RE = re.compile(
    r"\bdeclare\s+(?:var|let|const|function|class|enum|namespace|module|global|abstract)\b"
)


def repo_root_from_script() -> pathlib.Path:
    return pathlib.Path(__file__).resolve().parent.parent


def dist_tag(version: str) -> str:
    """Validate strict SemVer and return the npm dist-tag (fail-closed)."""
    match = SEMVER_RE.fullmatch(version)
    if match is None:
        raise ValueError(f"invalid SemVer version: {version!r}")
    prerelease = match.group(4)
    if prerelease is None:
        return "latest"
    pre_match = PRERELEASE_TAG_RE.fullmatch(prerelease)
    if pre_match is None:
        raise ValueError(
            f"unsupported prerelease tag in {version!r}; expected alpha.N, beta.N, or rc.N"
        )
    return pre_match.group(1)


def read_workspace_version(root: pathlib.Path) -> str:
    """Read and validate [workspace.package].version from root/Cargo.toml."""
    cargo_toml = root / "Cargo.toml"
    try:
        with cargo_toml.open("rb") as f:
            data = tomllib.load(f)
    except FileNotFoundError as exc:
        raise ValueError(f"missing Cargo.toml at {cargo_toml}") from exc
    except tomllib.TOMLDecodeError as exc:
        raise ValueError(f"invalid TOML in {cargo_toml}: {exc}") from exc

    ws = data.get("workspace")
    if not isinstance(ws, dict):
        raise ValueError(f"{cargo_toml}: missing [workspace] table")
    ws_pkg = ws.get("package")
    if not isinstance(ws_pkg, dict):
        raise ValueError(f"{cargo_toml}: missing [workspace.package] table")
    version = ws_pkg.get("version")
    if not isinstance(version, str) or not version:
        raise ValueError(f"{cargo_toml}: [workspace.package].version must be a non-empty string")
    dist_tag(version)
    return version


def _subpath_from_specifier(specifier: str, expected_prefix: str) -> str:
    if not specifier.startswith(f"{expected_prefix}:"):
        raise ValueError(
            f"expected {expected_prefix}:* specifier, got {specifier!r}"
        )
    mod_name = specifier[len(expected_prefix) + 1 :]
    if not mod_name or mod_name.startswith("/") or ".." in mod_name.split("/"):
        raise ValueError(f"invalid module specifier {specifier!r}")
    return f"{expected_prefix}/{mod_name}"


def _relative_posix(target: pathlib.Path, start_dir: pathlib.Path) -> str:
    return pathlib.PurePosixPath(
        os.path.relpath(target, start=start_dir).replace(os.sep, "/")
    ).as_posix()


def _parse_reference_lines(
    index_path: pathlib.Path, *, allow_non_ref: bool = False
) -> tuple[list[str], list[str]]:
    if not index_path.is_file():
        raise ValueError(f"missing declaration entrypoint: {index_path}")
    path_refs: list[str] = []
    lib_refs: list[str] = []
    for lineno, raw_line in enumerate(
        index_path.read_text(encoding="utf-8").splitlines(), start=1
    ):
        line = raw_line.strip()
        if not line:
            continue
        path_match = REF_PATH_RE.fullmatch(line)
        if path_match is not None:
            path_refs.append(path_match.group(1))
            continue
        lib_match = REF_LIB_RE.fullmatch(line)
        if lib_match is not None:
            lib_refs.append(lib_match.group(1))
            continue
        if allow_non_ref:
            continue
        raise ValueError(f"{index_path}:{lineno}: unexpected non-reference line: {raw_line!r}")
    if not path_refs:
        raise ValueError(f"{index_path}: no triple-slash path reference directives found")
    return path_refs, lib_refs


def generate_profile_indexes(profile_dir: pathlib.Path) -> None:
    """Update index.d.ts and emit vael-only.d.ts, vael-modules.d.ts, and node-modules.d.ts."""
    index_path = profile_dir / "index.d.ts"
    path_refs, lib_refs = _parse_reference_lines(index_path)

    globals_refs: list[str] = []
    vael_refs: list[str] = []
    node_refs: list[str] = []

    for ref in path_refs:
        if ref == "./globals.d.ts":
            globals_refs.append(ref)
        elif ref.startswith("./vael/"):
            vael_refs.append(ref)
        elif ref.startswith("./node/"):
            node_refs.append(ref)
        else:
            raise ValueError(f"{index_path}: unexpected reference path {ref!r}")

    if len(globals_refs) < 1:
        raise ValueError(f"{index_path}: expected at least 1 ./globals.d.ts reference")
    if len(vael_refs) < 30:
        raise ValueError(
            f"{index_path}: expected >= 30 ./vael/ references, found {len(vael_refs)}"
        )
    if len(node_refs) < 25:
        raise ValueError(
            f"{index_path}: expected >= 25 ./node/ references, found {len(node_refs)}"
        )

    lib_header = f'/// <reference lib="{DISPOSABLE_LIB}" />\n'
    all_libs = [lib_header]
    for lib in lib_refs:
        if lib != DISPOSABLE_LIB:
            all_libs.append(f'/// <reference lib="{lib}" />\n')

    index_lines = [*all_libs, *(f'/// <reference path="{r}" />\n' for r in path_refs)]
    index_path.write_text("".join(index_lines), encoding="utf-8")

    vael_only_lines = [
        lib_header,
        *(f'/// <reference path="{r}" />\n' for r in globals_refs),
        *(f'/// <reference path="{r}" />\n' for r in vael_refs),
    ]
    (profile_dir / "vael-only.d.ts").write_text("".join(vael_only_lines), encoding="utf-8")

    vael_modules_lines = [
        lib_header,
        *(f'/// <reference path="{r}" />\n' for r in vael_refs),
    ]
    (profile_dir / "vael-modules.d.ts").write_text("".join(vael_modules_lines), encoding="utf-8")

    node_modules_lines = [
        lib_header,
        *(f'/// <reference path="{r}" />\n' for r in node_refs),
    ]
    (profile_dir / "node-modules.d.ts").write_text("".join(node_modules_lines), encoding="utf-8")


def _strip_ts(text: str, *, strip_strings: bool = False) -> str:
    """Strip TS comments (and optionally string/template literals), preserving line breaks."""
    out: list[str] = []
    i = 0
    n = len(text)
    while i < n:
        ch = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
        if ch == "/" and nxt == "/":
            i += 2
            while i < n and text[i] != "\n":
                i += 1
            out.append(" ")
            continue
        if ch == "/" and nxt == "*":
            i += 2
            newlines = 0
            while i < n:
                if text[i] == "*" and i + 1 < n and text[i + 1] == "/":
                    i += 2
                    break
                if text[i] == "\n":
                    newlines += 1
                i += 1
            out.append("\n" * newlines if newlines else " ")
            continue
        if ch in ('"', "'", "`"):
            quote = ch
            start = i
            i += 1
            while i < n:
                c = text[i]
                if c == "\\":
                    i += 2
                    continue
                if c == quote:
                    i += 1
                    break
                i += 1
            if strip_strings:
                newlines = text[start:i].count("\n")
                out.append("\n" * newlines if newlines else '""')
            else:
                out.append(text[start:i])
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def _has_default_export(content: str) -> bool:
    code_only = _strip_ts(content, strip_strings=True)
    return (
        EXPORT_DEFAULT_RE.search(code_only) is not None
        or EXPORT_AS_DEFAULT_RE.search(code_only) is not None
    )


def _export_toplevel_types(text: str) -> tuple[str, int]:
    """Prefix any top-level `interface` or `type` declaration with `export `."""
    out: list[str] = []
    i = 0
    n = len(text)
    brace_depth = 0
    at_line_start = True
    converted = 0

    while i < n:
        ch = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
        if ch == "/" and nxt == "/":
            start = i
            i += 2
            while i < n and text[i] != "\n":
                i += 1
            out.append(text[start:i])
            continue
        if ch == "/" and nxt == "*":
            start = i
            i += 2
            while i < n:
                if text[i] == "*" and i + 1 < n and text[i + 1] == "/":
                    i += 2
                    break
                i += 1
            out.append(text[start:i])
            continue
        if ch in ('"', "'", "`"):
            quote = ch
            start = i
            i += 1
            while i < n:
                c = text[i]
                if c == "\\":
                    i += 2
                    continue
                if c == quote:
                    i += 1
                    break
                i += 1
            out.append(text[start:i])
            at_line_start = False
            continue
        if ch == "\n":
            out.append(ch)
            at_line_start = True
            i += 1
            continue
        if ch in (" ", "\t", "\r"):
            out.append(ch)
            i += 1
            continue
        if ch == "{":
            brace_depth += 1
            at_line_start = False
            out.append(ch)
            i += 1
            continue
        if ch == "}":
            brace_depth = max(0, brace_depth - 1)
            at_line_start = False
            out.append(ch)
            i += 1
            continue
        if brace_depth == 0 and at_line_start:
            m = TOPLEVEL_TYPE_PREFIX_RE.match(text, i)
            if m is not None:
                out.append("export ")
                out.append(m.group(0))
                i = m.end()
                converted += 1
                at_line_start = False
                continue
        at_line_start = False
        out.append(ch)
        i += 1

    return "".join(out), converted


def _build_esm_globals_text(
    src_globals: pathlib.Path,
    vael_modules_rel: str,
) -> str:
    raw = src_globals.read_text(encoding="utf-8")
    stripped = AMBIENT_CONST_BLOCK_RE.sub("\n", raw)
    stripped = AMBIENT_CONST_LINE_RE.sub("", stripped)
    exported, _ = _export_toplevel_types(stripped)
    for required_iface in ("VaelConsole", "VaelBuiltInModuleMap", "VaelGlobal"):
        if not re.search(rf"(?m)^\s*export\s+interface\s+{required_iface}\b", exported):
            raise ValueError(
                f"{src_globals}: missing top-level interface {required_iface}"
            )
    comment_stripped = _strip_ts(exported, strip_strings=True)
    if TOPLEVEL_DECLARE_RE.search(comment_stripped) or AMBIENT_DECLARE_KW_RE.search(
        comment_stripped
    ):
        raise ValueError(
            f"{src_globals}: unexpected ambient declare statement remains in ESM globals"
        )
    return f'/// <reference path="{vael_modules_rel}" />\n\n{exported.strip()}\n'


def generate_esm_profile(out_dir: pathlib.Path, profile: str) -> list[str]:
    """Generate esm/<profile>/*.d.ts re-export wrappers and return sorted module subpaths."""
    profile_dir = out_dir / profile
    esm_profile_dir = out_dir / "esm" / profile
    esm_profile_dir.mkdir(parents=True, exist_ok=True)

    vael_modules_target = profile_dir / "vael-modules.d.ts"
    node_modules_target = profile_dir / "node-modules.d.ts"

    globals_out = esm_profile_dir / "globals.d.ts"
    globals_rel = _relative_posix(vael_modules_target, globals_out.parent)
    globals_out.write_text(
        _build_esm_globals_text(profile_dir / "globals.d.ts", globals_rel),
        encoding="utf-8",
    )

    subpaths: list[str] = []
    for namespace, ref_target in (("vael", vael_modules_target), ("node", node_modules_target)):
        ns_dir = profile_dir / namespace
        if not ns_dir.is_dir():
            raise ValueError(f"missing {profile}/{namespace} directory: {ns_dir}")
        for dts_file in sorted(ns_dir.rglob("*.d.ts")):
            content = dts_file.read_text(encoding="utf-8")
            comment_stripped = _strip_ts(content, strip_strings=False)
            specs = DECLARE_MODULE_RE.findall(comment_stripped)
            if len(specs) != 1:
                raise ValueError(
                    f"{dts_file}: expected exactly 1 `declare module` declaration, found {len(specs)}: {specs!r}"
                )
            spec = specs[0]
            subpath = _subpath_from_specifier(spec, namespace)
            has_default = _has_default_export(content)

            out_file = esm_profile_dir / f"{subpath}.d.ts"
            out_file.parent.mkdir(parents=True, exist_ok=True)
            rel_ref = _relative_posix(ref_target, out_file.parent)
            lines = [
                f'/// <reference path="{rel_ref}" />\n',
                f'export * from "{spec}";\n',
            ]
            if has_default:
                lines.append(f'export {{ default }} from "{spec}";\n')
            out_file.write_text("".join(lines), encoding="utf-8")
            subpaths.append(subpath)

    return sorted(subpaths)


def build_package_json(
    version: str,
    v8_subpaths: list[str],
    lite_subpaths: list[str],
) -> dict[str, Any]:
    """Build deterministic ESM package.json metadata for @vaeljs/types."""
    dist_tag(version)

    raw_exports: dict[str, Any] = {
        ".": {"types": "./v8/index.d.ts"},
        "./v8": {"types": "./v8/index.d.ts"},
        "./lite": {"types": "./lite/index.d.ts"},
        "./vael": {"types": "./v8/vael-only.d.ts"},
        "./v8/vael": {"types": "./v8/vael-only.d.ts"},
        "./lite/vael": {"types": "./lite/vael-only.d.ts"},
        "./vael/modules": {"types": "./v8/vael-modules.d.ts"},
        "./v8/vael/modules": {"types": "./v8/vael-modules.d.ts"},
        "./lite/vael/modules": {"types": "./lite/vael-modules.d.ts"},
        "./globals": {"types": "./esm/v8/globals.d.ts"},
        "./v8/globals": {"types": "./esm/v8/globals.d.ts"},
        "./lite/globals": {"types": "./esm/lite/globals.d.ts"},
        "./v8/*.d.ts": "./v8/*.d.ts",
        "./lite/*.d.ts": "./lite/*.d.ts",
        "./esm/*.d.ts": "./esm/*.d.ts",
        "./package.json": "./package.json",
    }
    raw_types_versions: dict[str, list[str]] = {
        "v8": ["v8/index.d.ts"],
        "lite": ["lite/index.d.ts"],
        "vael": ["v8/vael-only.d.ts"],
        "v8/vael": ["v8/vael-only.d.ts"],
        "lite/vael": ["lite/vael-only.d.ts"],
        "vael/modules": ["v8/vael-modules.d.ts"],
        "v8/vael/modules": ["v8/vael-modules.d.ts"],
        "lite/vael/modules": ["lite/vael-modules.d.ts"],
        "globals": ["esm/v8/globals.d.ts"],
        "v8/globals": ["esm/v8/globals.d.ts"],
        "lite/globals": ["esm/lite/globals.d.ts"],
    }

    for subpath in v8_subpaths:
        target = f"./esm/v8/{subpath}.d.ts"
        raw_exports[f"./{subpath}"] = {"types": target}
        raw_exports[f"./v8/{subpath}"] = {"types": target}
        tv_target = [f"esm/v8/{subpath}.d.ts"]
        raw_types_versions[subpath] = tv_target
        raw_types_versions[f"v8/{subpath}"] = tv_target

    for subpath in lite_subpaths:
        target = f"./esm/lite/{subpath}.d.ts"
        raw_exports[f"./lite/{subpath}"] = {"types": target}
        raw_types_versions[f"lite/{subpath}"] = [f"esm/lite/{subpath}.d.ts"]

    exports = {k: raw_exports[k] for k in sorted(raw_exports.keys())}
    types_versions = {k: raw_types_versions[k] for k in sorted(raw_types_versions.keys())}

    return {
        "name": PACKAGE_NAME,
        "version": version,
        "type": "module",
        "description": "TypeScript declarations for the VaelJS (vjs and vjs-lite) JavaScript and TypeScript runtime",
        "license": "MIT",
        "homepage": "https://vaeljs.com",
        "repository": {
            "type": "git",
            "url": "git+https://github.com/vaelworks/vaeljs.git",
        },
        "bugs": {
            "url": "https://github.com/vaelworks/vaeljs/issues",
        },
        "keywords": [
            "vaeljs",
            "vjs",
            "vjs-lite",
            "typescript",
            "types",
            "d.ts",
            "runtime",
        ],
        "sideEffects": False,
        "types": "./v8/index.d.ts",
        "exports": exports,
        "typesVersions": {"*": types_versions},
        "files": ["v8/", "lite/", "esm/", "README.md", "LICENSE.md"],
        "publishConfig": {
            "access": "public",
            "provenance": True,
        },
    }


def _resolve_within(
    base_dir: pathlib.Path,
    rel_target: str,
    label: str,
    *,
    boundary_dir: pathlib.Path | None = None,
) -> pathlib.Path:
    if not isinstance(rel_target, str) or not rel_target:
        raise ValueError(f"{label}: target must be a non-empty string, got {rel_target!r}")
    base_resolved = base_dir.resolve()
    boundary_resolved = base_resolved if boundary_dir is None else boundary_dir.resolve()
    candidate = (base_resolved / rel_target).resolve()
    try:
        candidate.relative_to(boundary_resolved)
    except ValueError as exc:
        raise ValueError(f"{label}: path escapes {boundary_resolved}: {rel_target!r}") from exc
    if not candidate.is_file():
        raise ValueError(f"{label}: target does not exist as a file: {rel_target!r}")
    return candidate


def _collect_export_targets(value: Any, prefix: str) -> list[tuple[str, str]]:
    if isinstance(value, str):
        return [(prefix, value)]
    if isinstance(value, dict):
        targets: list[tuple[str, str]] = []
        for key, inner in value.items():
            targets.extend(_collect_export_targets(inner, f"{prefix}.{key}"))
        return targets
    raise ValueError(f"{prefix}: unexpected exports value {value!r}")


def verify_staged(out_dir: pathlib.Path) -> dict[str, int]:
    """Verify staged npm types directory invariants (fail-closed)."""
    if not out_dir.is_dir():
        raise ValueError(f"staged directory does not exist: {out_dir}")

    for required in ("package.json", "README.md", "LICENSE.md"):
        req_path = out_dir / required
        if req_path.is_symlink() or not req_path.is_file():
            raise ValueError(f"missing required staged file: {req_path}")

    pkg = json.loads((out_dir / "package.json").read_text(encoding="utf-8"))
    if pkg.get("name") != PACKAGE_NAME:
        raise ValueError(f"package.json name mismatch: {pkg.get('name')!r}")
    if pkg.get("type") != "module":
        raise ValueError(f"package.json type must be 'module', got {pkg.get('type')!r}")
    dist_tag(str(pkg.get("version", "")))

    if "types" not in pkg:
        raise ValueError("package.json missing 'types'")
    _resolve_within(out_dir, pkg["types"], "package.json#types")

    exports = pkg.get("exports")
    if not isinstance(exports, dict) or not exports:
        raise ValueError("package.json missing 'exports' mapping")
    for export_key, export_val in exports.items():
        for label, target in _collect_export_targets(export_val, f"exports[{export_key!r}]"):
            if "*" in export_key or "*" in target:
                if not isinstance(target, str) or not target.startswith("./") or not target.endswith("/*.d.ts"):
                    raise ValueError(f"{label}: invalid wildcard export target {target!r}")
                prefix_dir = target[2 : -len("/*.d.ts")]
                if prefix_dir not in ("v8", "lite", "esm") or not (out_dir / prefix_dir).is_dir():
                    raise ValueError(f"{label}: wildcard export directory missing: {target!r}")
                continue
            _resolve_within(out_dir, target, label)

    types_versions = pkg.get("typesVersions")
    if not isinstance(types_versions, dict) or "*" not in types_versions:
        raise ValueError("package.json missing typesVersions['*']")
    for tv_key, tv_targets in types_versions["*"].items():
        if not isinstance(tv_targets, list) or not tv_targets:
            raise ValueError(f"typesVersions['*'][{tv_key!r}] must be a non-empty list")
        for tv_target in tv_targets:
            _resolve_within(out_dir, tv_target, f"typesVersions['*'][{tv_key!r}]")

    for profile in ("v8", "lite"):
        profile_dir = out_dir / profile
        if not profile_dir.is_dir():
            raise ValueError(f"missing staged profile directory: {profile_dir}")
        for entry_name in ("index.d.ts", "vael-only.d.ts", "vael-modules.d.ts", "node-modules.d.ts"):
            entry_path = profile_dir / entry_name
            path_refs, lib_refs = _parse_reference_lines(entry_path)
            if DISPOSABLE_LIB not in lib_refs:
                raise ValueError(
                    f"{profile}/{entry_name}: missing /// <reference lib=\"{DISPOSABLE_LIB}\" />"
                )
            globals_seen = 0
            vael_seen = 0
            node_seen = 0
            for ref in path_refs:
                resolved = _resolve_within(
                    profile_dir, ref, f"{profile}/{entry_name}"
                )
                if not resolved.name.endswith(".d.ts"):
                    raise ValueError(
                        f"{profile}/{entry_name}: reference target is not .d.ts: {ref!r}"
                    )
                if ref == "./globals.d.ts":
                    globals_seen += 1
                elif ref.startswith("./vael/"):
                    vael_seen += 1
                elif ref.startswith("./node/"):
                    node_seen += 1
                else:
                    raise ValueError(
                        f"{profile}/{entry_name}: unexpected reference path {ref!r}"
                    )
            if entry_name == "index.d.ts" and (globals_seen < 1 or vael_seen < 30 or node_seen < 25):
                raise ValueError(
                    f"{profile}/index.d.ts invariant failed "
                    f"(globals={globals_seen}, vael={vael_seen}, node={node_seen})"
                )
            if entry_name == "vael-only.d.ts" and (globals_seen < 1 or vael_seen < 30 or node_seen != 0):
                raise ValueError(
                    f"{profile}/vael-only.d.ts invariant failed "
                    f"(globals={globals_seen}, vael={vael_seen}, node={node_seen})"
                )
            if entry_name == "vael-modules.d.ts" and (globals_seen != 0 or vael_seen < 30 or node_seen != 0):
                raise ValueError(
                    f"{profile}/vael-modules.d.ts invariant failed "
                    f"(globals={globals_seen}, vael={vael_seen}, node={node_seen})"
                )
            if entry_name == "node-modules.d.ts" and (globals_seen != 0 or vael_seen != 0 or node_seen < 25):
                raise ValueError(
                    f"{profile}/node-modules.d.ts invariant failed "
                    f"(globals={globals_seen}, vael={vael_seen}, node={node_seen})"
                )

        esm_profile_dir = out_dir / "esm" / profile
        esm_globals = esm_profile_dir / "globals.d.ts"
        if not esm_globals.is_file():
            raise ValueError(f"missing esm/{profile}/globals.d.ts")
        esm_globals_text = esm_globals.read_text(encoding="utf-8")
        for required_iface in ("VaelConsole", "VaelBuiltInModuleMap", "VaelGlobal"):
            if f"export interface {required_iface}" not in esm_globals_text:
                raise ValueError(
                    f"esm/{profile}/globals.d.ts missing 'export interface {required_iface}'"
                )
        esm_globals_stripped = _strip_ts(esm_globals_text, strip_strings=True)
        if TOPLEVEL_DECLARE_RE.search(esm_globals_stripped) or AMBIENT_DECLARE_KW_RE.search(
            esm_globals_stripped
        ):
            raise ValueError(
                f"esm/{profile}/globals.d.ts must not declare ambient statements"
            )

        for esm_file in sorted(esm_profile_dir.rglob("*.d.ts")):
            rel_esm = esm_file.relative_to(esm_profile_dir).as_posix()
            path_refs, _ = _parse_reference_lines(esm_file, allow_non_ref=True)
            for ref in path_refs:
                resolved = _resolve_within(
                    esm_file.parent,
                    ref,
                    f"esm/{profile}/{rel_esm}",
                    boundary_dir=out_dir,
                )
                if not resolved.name.endswith(".d.ts"):
                    raise ValueError(f"esm/{profile}/{rel_esm}: non-.d.ts reference {ref!r}")
                if rel_esm == "globals.d.ts" or rel_esm.startswith("vael/"):
                    if resolved != (profile_dir / "vael-modules.d.ts").resolve():
                        raise ValueError(
                            f"esm/{profile}/{rel_esm}: must reference {profile}/vael-modules.d.ts, got {ref!r}"
                        )
                elif rel_esm.startswith("node/"):
                    if resolved != (profile_dir / "node-modules.d.ts").resolve():
                        raise ValueError(
                            f"esm/{profile}/{rel_esm}: must reference {profile}/node-modules.d.ts, got {ref!r}"
                        )

    allowed_root_files = {"package.json", "README.md", "LICENSE.md"}
    allowed_root_dirs = {"v8", "lite", "esm"}
    for child in out_dir.iterdir():
        if child.is_symlink():
            raise ValueError(f"unexpected symlink in staged directory: {child}")
        if child.is_dir():
            if child.name not in allowed_root_dirs:
                raise ValueError(f"unexpected top-level directory in staged output: {child.name}")
        elif child.is_file():
            if child.name not in allowed_root_files:
                raise ValueError(f"unexpected top-level file in staged output: {child.name}")
        else:
            raise ValueError(f"unexpected filesystem entry in staged output: {child}")

    counts: dict[str, int] = {"v8": 0, "lite": 0, "esm": 0, "total": 3}
    for subdir in ("v8", "lite", "esm"):
        subdir_path = out_dir / subdir
        for item in subdir_path.rglob("*"):
            if item.is_symlink():
                raise ValueError(f"unexpected symlink in {subdir}: {item}")
            if item.is_dir():
                continue
            if not item.is_file():
                raise ValueError(f"unexpected non-file entry in {subdir}: {item}")
            if not item.name.endswith(".d.ts") or ".test." in item.name:
                rel = item.relative_to(out_dir).as_posix()
                raise ValueError(f"unexpected file in staged output: {rel}")
            counts[subdir] += 1
            counts["total"] += 1

    return counts


def _run_emit_types(root: pathlib.Path, profile: str, out_dir: pathlib.Path) -> None:
    cmd = [
        "cargo",
        "run",
        "--locked",
        "-p",
        "vaeljs-dts",
        "--example",
        "emit_types",
        "--",
        "--profile",
        profile,
        "--out-dir",
        str(out_dir),
    ]
    proc = subprocess.run(cmd, cwd=root, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise RuntimeError(
            f"emit_types failed for profile {profile} (exit {proc.returncode}):\n"
            f"{proc.stdout}{proc.stderr}".strip()
        )


def stage(
    root: pathlib.Path,
    out_dir: pathlib.Path,
    version: str | None = None,
    *,
    clean: bool = False,
) -> dict[str, int]:
    """Stage @vaeljs/types into out_dir and verify all invariants."""
    resolved_version = read_workspace_version(root) if version is None else version
    dist_tag(resolved_version)

    readme_src = root / "eng" / "npm-types" / "README.md"
    license_src = root / "LICENSE.md"
    if not readme_src.is_file():
        raise ValueError(f"missing package README source: {readme_src}")
    if not license_src.is_file():
        raise ValueError(f"missing LICENSE source: {license_src}")

    if out_dir.exists():
        if not out_dir.is_dir():
            raise ValueError(f"out_dir exists and is not a directory: {out_dir}")
        if any(out_dir.iterdir()):
            if not clean:
                raise ValueError(
                    f"out_dir {out_dir} exists and is non-empty; pass --clean to overwrite"
                )
            shutil.rmtree(out_dir)

    out_dir.mkdir(parents=True, exist_ok=True)

    profile_subpaths: dict[str, list[str]] = {}
    for profile in ("v8", "lite"):
        profile_dir = out_dir / profile
        _run_emit_types(root, profile, profile_dir)
        generate_profile_indexes(profile_dir)
        profile_subpaths[profile] = generate_esm_profile(out_dir, profile)

    pkg_json_text = (
        json.dumps(
            build_package_json(
                resolved_version,
                profile_subpaths["v8"],
                profile_subpaths["lite"],
            ),
            indent=2,
        )
        + "\n"
    )
    (out_dir / "package.json").write_text(pkg_json_text, encoding="utf-8")
    shutil.copy2(license_src, out_dir / "LICENSE.md")
    shutil.copy2(readme_src, out_dir / "README.md")

    return verify_staged(out_dir)


def _http_get_bytes(
    url: str, *, max_bytes: int | None = None
) -> tuple[int, bytes]:
    parsed = urllib.parse.urlsplit(url)
    if parsed.scheme not in ("https", "http"):
        raise ValueError(f"unsupported URL scheme in {url!r}")

    last_err: Exception | None = None
    for attempt in range(1, HTTP_MAX_ATTEMPTS + 1):
        req = urllib.request.Request(
            url,
            headers={
                "User-Agent": USER_AGENT,
                "Accept": "application/json, application/octet-stream",
            },
            method="GET",
        )
        try:
            with urllib.request.urlopen(req, timeout=HTTP_TIMEOUT_SECONDS) as resp:
                content_len = resp.headers.get("Content-Length")
                if max_bytes is not None and content_len is not None:
                    try:
                        if int(content_len) > max_bytes:
                            raise ValueError(
                                f"response from {url} exceeds max size {max_bytes} bytes "
                                f"(Content-Length={content_len})"
                            )
                    except ValueError as exc:
                        if "exceeds max size" in str(exc):
                            raise
                if max_bytes is None:
                    return resp.status, resp.read()
                chunks: list[bytes] = []
                total = 0
                while True:
                    chunk = resp.read(65536)
                    if not chunk:
                        break
                    total += len(chunk)
                    if total > max_bytes:
                        raise ValueError(
                            f"response from {url} exceeded max size {max_bytes} bytes"
                        )
                    chunks.append(chunk)
                return resp.status, b"".join(chunks)
        except urllib.error.HTTPError as exc:
            if exc.code == 404:
                return 404, b""
            if (exc.code == 429 or 500 <= exc.code < 600) and attempt < HTTP_MAX_ATTEMPTS:
                last_err = exc
                time.sleep(attempt)
                continue
            raise ValueError(f"HTTP {exc.code} fetching {url}: {exc.reason}") from exc
        except (
            http.client.HTTPException,
            urllib.error.URLError,
            TimeoutError,
            OSError,
        ) as exc:
            last_err = exc
            if attempt < HTTP_MAX_ATTEMPTS:
                time.sleep(attempt)
                continue
            raise ValueError(f"network error fetching {url}: {exc}") from exc

    raise ValueError(f"failed fetching {url}: {last_err}")


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _staged_file_hashes(staged_dir: pathlib.Path) -> dict[str, str]:
    hashes: dict[str, str] = {}
    for item in sorted(staged_dir.rglob("*")):
        if not item.is_file():
            continue
        rel = item.relative_to(staged_dir).as_posix()
        if rel == "package.json":
            continue
        hashes[rel] = _sha256_bytes(item.read_bytes())
    return hashes


def compare_tarball_against_staged(
    tarball_bytes: bytes, staged_dir: pathlib.Path, expected_version: str
) -> list[str]:
    """Compare an npm .tgz tarball in memory against staged_dir; return diff errors."""
    errors: list[str] = []
    staged_pkg = json.loads((staged_dir / "package.json").read_text(encoding="utf-8"))
    if staged_pkg.get("version") != expected_version:
        errors.append(
            f"staged package.json version {staged_pkg.get('version')!r} != {expected_version!r}"
        )

    staged_hashes = _staged_file_hashes(staged_dir)
    tar_hashes: dict[str, str] = {}
    seen_rel: set[str] = set()
    tar_pkg: dict[str, Any] | None = None
    total_uncompressed = 0

    with tarfile.open(fileobj=io.BytesIO(tarball_bytes), mode="r:gz") as tf:
        for member in tf.getmembers():
            if member.isdir():
                continue
            if not member.isreg():
                errors.append(f"unexpected non-regular tar entry: {member.name!r}")
                continue
            raw_name = member.name
            if (
                not raw_name
                or "\\" in raw_name
                or raw_name.startswith("/")
                or ".." in raw_name.split("/")
            ):
                errors.append(f"invalid tar entry path: {member.name!r}")
                continue
            norm = posixpath.normpath(raw_name)
            if norm in (".", "..") or norm.startswith("/") or not norm.startswith("package/"):
                errors.append(f"tar entry outside package/: {member.name!r}")
                continue
            rel = norm[len("package/") :]
            if not rel or ".." in rel.split("/"):
                errors.append(f"invalid tar entry path: {member.name!r}")
                continue
            if rel in seen_rel:
                errors.append(f"duplicate tar entry: {rel!r}")
                continue
            seen_rel.add(rel)

            if member.size < 0 or member.size > MAX_TARBALL_MEMBER_BYTES:
                errors.append(
                    f"tar entry {member.name!r} exceeds per-member limit "
                    f"({member.size} > {MAX_TARBALL_MEMBER_BYTES} bytes)"
                )
                continue
            remaining = MAX_TARBALL_UNCOMPRESSED_BYTES - total_uncompressed
            if member.size > remaining:
                errors.append(
                    f"tarball uncompressed size exceeds {MAX_TARBALL_UNCOMPRESSED_BYTES} bytes "
                    f"at {member.name!r}"
                )
                break

            extracted = tf.extractfile(member)
            if extracted is None:
                errors.append(f"cannot read tar entry: {member.name!r}")
                continue
            read_cap = min(MAX_TARBALL_MEMBER_BYTES, remaining)
            payload = extracted.read(read_cap + 1)
            if len(payload) > read_cap:
                errors.append(
                    f"tar entry {member.name!r} uncompressed stream exceeded {read_cap} bytes"
                )
                break
            total_uncompressed += len(payload)

            if rel == "package.json":
                try:
                    tar_pkg = json.loads(payload.decode("utf-8"))
                except (UnicodeDecodeError, json.JSONDecodeError) as exc:
                    errors.append(f"invalid package/package.json in tarball: {exc}")
                continue
            allowed_root = rel in ("README.md", "LICENSE.md")
            allowed_dts = (
                (rel.startswith("v8/") or rel.startswith("lite/") or rel.startswith("esm/"))
                and rel.endswith(".d.ts")
                and ".test." not in rel
            )
            if not (allowed_root or allowed_dts):
                errors.append(f"unexpected non-declaration file in tarball: {rel}")
                continue
            tar_hashes[rel] = _sha256_bytes(payload)

    if tar_pkg is None:
        errors.append("missing package/package.json in published tarball")
    else:
        for field in (
            "name",
            "version",
            "type",
            "types",
            "exports",
            "typesVersions",
            "sideEffects",
            "files",
            "license",
        ):
            if tar_pkg.get(field) != staged_pkg.get(field):
                errors.append(
                    f"package.json.{field} mismatch: published={tar_pkg.get(field)!r} "
                    f"!= staged={staged_pkg.get(field)!r}"
                )

    staged_keys = set(staged_hashes.keys())
    tar_keys = set(tar_hashes.keys())
    for missing in sorted(staged_keys - tar_keys):
        errors.append(f"missing from published tarball: {missing}")
    for extra in sorted(tar_keys - staged_keys):
        errors.append(f"extra file in published tarball: {extra}")
    for rel in sorted(staged_keys & tar_keys):
        if staged_hashes[rel] != tar_hashes[rel]:
            errors.append(
                f"SHA-256 mismatch for {rel}: published={tar_hashes[rel]} "
                f"!= staged={staged_hashes[rel]}"
            )

    return errors


def check_registry(
    staged_dir: pathlib.Path,
    version: str,
    *,
    registry: str = DEFAULT_REGISTRY,
) -> str:
    """Return 'publish' if version is absent, 'skip' if identical, or raise ValueError on drift."""
    dist_tag(version)
    verify_staged(staged_dir)

    encoded_pkg = urllib.parse.quote(PACKAGE_NAME, safe="")
    meta_url = f"{registry.rstrip('/')}/{encoded_pkg}"
    status, body = _http_get_bytes(meta_url, max_bytes=MAX_METADATA_BYTES)
    if status == 404:
        return "publish"
    if status != 200:
        raise ValueError(f"unexpected HTTP {status} fetching {meta_url}")

    try:
        metadata = json.loads(body.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ValueError(f"invalid registry JSON from {meta_url}: {exc}") from exc

    versions = metadata.get("versions")
    if not isinstance(versions, dict) or version not in versions:
        return "publish"

    ver_entry = versions[version]
    if not isinstance(ver_entry, dict):
        raise ValueError(f"malformed version entry for {version!r} in registry metadata")
    dist = ver_entry.get("dist")
    if not isinstance(dist, dict) or not isinstance(dist.get("tarball"), str):
        raise ValueError(f"missing dist.tarball for {PACKAGE_NAME}@{version}")

    tarball_url = dist["tarball"]
    registry_scheme = urllib.parse.urlsplit(registry).scheme.lower()
    tarball_scheme = urllib.parse.urlsplit(tarball_url).scheme.lower()
    if registry_scheme == "https" and tarball_scheme != "https":
        raise ValueError(
            f"refusing non-HTTPS tarball URL {tarball_url!r} from HTTPS registry {registry!r}"
        )

    tar_status, tarball_bytes = _http_get_bytes(tarball_url, max_bytes=MAX_TARBALL_BYTES)
    if tar_status != 200:
        raise ValueError(f"unexpected HTTP {tar_status} fetching tarball {tarball_url}")
    if not tarball_bytes:
        raise ValueError(f"empty tarball response from {tarball_url}")
    diffs = compare_tarball_against_staged(tarball_bytes, staged_dir, version)
    if diffs:
        details = "\n  - ".join(diffs)
        raise ValueError(
            f"{PACKAGE_NAME}@{version} already exists on registry with differing contents:\n  - {details}"
        )
    return "skip"


def _make_tgz_bytes(
    staged_dir: pathlib.Path,
    *,
    overrides: dict[str, bytes] | None = None,
    extra_entries: list[tuple[str, bytes]] | None = None,
) -> bytes:
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as tf:
        for item in sorted(staged_dir.rglob("*")):
            if not item.is_file():
                continue
            rel = item.relative_to(staged_dir).as_posix()
            data = overrides[rel] if overrides and rel in overrides else item.read_bytes()
            info = tarfile.TarInfo(name=f"package/{rel}")
            info.size = len(data)
            tf.addfile(info, io.BytesIO(data))
        for tar_name, data in extra_entries or ():
            info = tarfile.TarInfo(name=tar_name)
            info.size = len(data)
            tf.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def run_self_test(root: pathlib.Path) -> None:
    """Run deterministic self-tests covering dist_tag, ESM staging, and negative checks."""
    expected_tags = {
        "0.0.0-alpha.7": "alpha",
        "1.2.3-beta.0": "beta",
        "1.0.0-rc.1": "rc",
        "1.0.0": "latest",
    }
    for ver, expected in expected_tags.items():
        actual = dist_tag(ver)
        if actual != expected:
            raise AssertionError(f"dist_tag({ver!r}) == {actual!r}, expected {expected!r}")

    invalid_versions = (
        "1.0.0-canary.1",
        "1.0.0-alpha",
        "not-a-version",
        "",
        "01.0.0",
        "1.02.0",
        "1.0.03",
        "1.0.0-alpha.01",
        "1.0.0+meta",
    )
    for bad in invalid_versions:
        try:
            dist_tag(bad)
        except ValueError:
            pass
        else:
            raise AssertionError(f"dist_tag({bad!r}) unexpectedly succeeded")

    # Comment-aware default export detection tests.
    if _has_default_export("// export default foo\nexport const x = 1;\n"):
        raise AssertionError("line comment unexpectedly triggered _has_default_export")
    if _has_default_export("/* export default foo */\nconst s = 'export default bar';\n"):
        raise AssertionError("block comment or string unexpectedly triggered _has_default_export")
    if not _has_default_export("declare const foo: number;\nexport { foo as default };\n"):
        raise AssertionError("export { foo as default } failed to trigger _has_default_export")

    ws_version = read_workspace_version(root)
    with tempfile.TemporaryDirectory(prefix="vaeljs-npm-types-test-") as tmp:
        # Synthetic _build_esm_globals_text tests (extra helper interface + rogue ambient declare).
        synth_globals = pathlib.Path(tmp) / "synth-globals.d.ts"
        synth_globals.write_text(
            "/** header */\n"
            "interface VaelConsole { log(): void; }\n"
            "interface VaelBuiltInModuleMap {}\n"
            "interface VaelGlobal { readonly engine: 'vael'; }\n"
            "interface Helper { ok: boolean; }\n"
            "type HelperAlias = string;\n"
            "/** console */\n"
            "declare const console: VaelConsole;\n"
            "/** Vael */\n"
            "declare const Vael: VaelGlobal;\n",
            encoding="utf-8",
        )
        synth_esm = _build_esm_globals_text(synth_globals, "../../v8/vael-modules.d.ts")
        if "export interface Helper" not in synth_esm or "export type HelperAlias" not in synth_esm:
            raise AssertionError("synthetic _build_esm_globals_text did not export Helper/HelperAlias")

        rogue_globals = pathlib.Path(tmp) / "rogue-globals.d.ts"
        rogue_globals.write_text(
            synth_globals.read_text(encoding="utf-8") + "declare function rogue(): void;\n",
            encoding="utf-8",
        )
        try:
            _build_esm_globals_text(rogue_globals, "../../v8/vael-modules.d.ts")
        except ValueError:
            pass
        else:
            raise AssertionError("_build_esm_globals_text unexpectedly allowed declare function rogue()")

        stage_dir = pathlib.Path(tmp) / "pkg"
        counts = stage(root, stage_dir, version=ws_version)

        staged_pkg = json.loads((stage_dir / "package.json").read_text(encoding="utf-8"))
        for expected_exp, expected_target in (
            ("./v8/vael", "./v8/vael-only.d.ts"),
            ("./vael/modules", "./v8/vael-modules.d.ts"),
            ("./v8/vael/modules", "./v8/vael-modules.d.ts"),
            ("./lite/vael/modules", "./lite/vael-modules.d.ts"),
        ):
            if staged_pkg["exports"].get(expected_exp) != {"types": expected_target}:
                raise AssertionError(
                    f"package.json exports[{expected_exp!r}] != {{'types': {expected_target!r}}}"
                )
        for expected_tv, expected_tv_target in (
            ("v8/vael", ["v8/vael-only.d.ts"]),
            ("vael/modules", ["v8/vael-modules.d.ts"]),
            ("v8/vael/modules", ["v8/vael-modules.d.ts"]),
            ("lite/vael/modules", ["lite/vael-modules.d.ts"]),
        ):
            if staged_pkg["typesVersions"]["*"].get(expected_tv) != expected_tv_target:
                raise AssertionError(
                    f"package.json typesVersions['*'][{expected_tv!r}] != {expected_tv_target!r}"
                )

        # Verify ESM module generation specifics (globals, vael-modules, node-modules, export default).
        for profile in ("v8", "lite"):
            esm_globals = (stage_dir / "esm" / profile / "globals.d.ts").read_text(
                encoding="utf-8"
            )
            if f'/// <reference path="../../{profile}/vael-modules.d.ts" />' not in esm_globals:
                raise AssertionError(f"esm/{profile}/globals.d.ts missing vael-modules reference")
            if "declare const console" in esm_globals or "declare const Vael" in esm_globals:
                raise AssertionError(f"esm/{profile}/globals.d.ts leaked ambient declare const")
            for iface in ("VaelConsole", "VaelBuiltInModuleMap", "VaelGlobal"):
                if f"export interface {iface}" not in esm_globals:
                    raise AssertionError(f"esm/{profile}/globals.d.ts missing export interface {iface}")

        fs_promises_esm = stage_dir / "esm" / "v8" / "node" / "fs" / "promises.d.ts"
        fs_promises_text = fs_promises_esm.read_text(encoding="utf-8")
        if '/// <reference path="../../../../v8/node-modules.d.ts" />' not in fs_promises_text:
            raise AssertionError("esm/v8/node/fs/promises.d.ts missing node-modules.d.ts reference")
        if 'export * from "node:fs/promises";' not in fs_promises_text:
            raise AssertionError("esm/v8/node/fs/promises.d.ts missing node:fs/promises export")
        if 'export { default } from "node:fs/promises";' not in fs_promises_text:
            raise AssertionError("esm/v8/node/fs/promises.d.ts missing default re-export")

        exec_esm = stage_dir / "esm" / "v8" / "vael" / "exec.d.ts"
        exec_text = exec_esm.read_text(encoding="utf-8")
        if '/// <reference path="../../../v8/vael-modules.d.ts" />' not in exec_text:
            raise AssertionError("esm/v8/vael/exec.d.ts missing vael-modules.d.ts reference")
        if "export { default }" in exec_text:
            raise AssertionError("esm/v8/vael/exec.d.ts should not emit export { default }")

        # Staging again without --clean into a non-empty directory must fail closed.
        try:
            stage(root, stage_dir, version=ws_version, clean=False)
        except ValueError:
            pass
        else:
            raise AssertionError("stage() into non-empty dir without --clean unexpectedly succeeded")

        # Matching tarball comparison must succeed with zero diffs.
        matching_tgz = _make_tgz_bytes(stage_dir)
        diffs = compare_tarball_against_staged(matching_tgz, stage_dir, ws_version)
        if diffs:
            raise AssertionError(f"expected zero diffs on matching tarball, got: {diffs}")

        # Mutated tarball comparison must fail closed.
        readme_bytes = (stage_dir / "README.md").read_bytes()
        mutated_tgz = _make_tgz_bytes(
            stage_dir, overrides={"README.md": readme_bytes + b"\nmutated\n"}
        )
        mutated_diffs = compare_tarball_against_staged(mutated_tgz, stage_dir, ws_version)
        if not mutated_diffs:
            raise AssertionError("mutated tarball comparison unexpectedly reported zero diffs")

        # Negative compare_tarball_against_staged checks:
        # (a) path traversal package/../evil.d.ts
        trav_tgz = _make_tgz_bytes(
            stage_dir, extra_entries=[("package/../evil.d.ts", b"export {};\n")]
        )
        trav_diffs = compare_tarball_against_staged(trav_tgz, stage_dir, ws_version)
        if not trav_diffs:
            raise AssertionError("compare_tarball_against_staged allowed path traversal")

        # (b) duplicate file entry package/README.md
        dup_tgz = _make_tgz_bytes(
            stage_dir, extra_entries=[("package/README.md", readme_bytes)]
        )
        dup_diffs = compare_tarball_against_staged(dup_tgz, stage_dir, ws_version)
        if not any("duplicate" in d for d in dup_diffs):
            raise AssertionError(
                f"compare_tarball_against_staged missed duplicate README.md: {dup_diffs}"
            )

        # (c) oversized uncompressed member
        big_tgz = _make_tgz_bytes(
            stage_dir, overrides={"README.md": b"x" * (MAX_TARBALL_MEMBER_BYTES + 1)}
        )
        big_diffs = compare_tarball_against_staged(big_tgz, stage_dir, ws_version)
        if not any("per-member limit" in d for d in big_diffs):
            raise AssertionError(
                f"compare_tarball_against_staged missed oversized member: {big_diffs}"
            )

        # (d) typesVersions drift in package.json
        drifted_pkg = json.loads((stage_dir / "package.json").read_text(encoding="utf-8"))
        drifted_pkg["typesVersions"]["*"]["vael"] = ["v8/index.d.ts"]
        drift_tgz = _make_tgz_bytes(
            stage_dir,
            overrides={"package.json": (json.dumps(drifted_pkg, indent=2) + "\n").encode("utf-8")},
        )
        drift_diffs = compare_tarball_against_staged(drift_tgz, stage_dir, ws_version)
        if not any("package.json.typesVersions mismatch" in d for d in drift_diffs):
            raise AssertionError(
                f"compare_tarball_against_staged missed typesVersions drift: {drift_diffs}"
            )

        # Injecting a stray .js file must fail verify_staged().
        stray_js = stage_dir / "v8" / "stray.js"
        stray_js.write_text("export {};\n", encoding="utf-8")
        try:
            verify_staged(stage_dir)
        except ValueError:
            pass
        else:
            raise AssertionError("verify_staged() unexpectedly allowed a stray .js file")

    print(
        f"PASS: build-npm-types self-test "
        f"(version={ws_version}, v8={counts['v8']} .d.ts, lite={counts['lite']} .d.ts, "
        f"esm={counts['esm']} .d.ts, total={counts['total']} files)"
    )


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Stage, verify, and check npm registry state for @vaeljs/types."
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run self-tests against the workspace and exit",
    )
    sub = parser.add_subparsers(dest="command")

    p_tag = sub.add_parser("dist-tag", help="Print the npm dist-tag for a SemVer version")
    p_tag.add_argument("version", help="SemVer version string")

    p_stage = sub.add_parser("stage", help="Stage @vaeljs/types into an output directory")
    p_stage.add_argument("out_dir", type=pathlib.Path, help="Output directory")
    p_stage.add_argument("--version", default=None, help="Override workspace package version")
    p_stage.add_argument(
        "--clean",
        action="store_true",
        help="Remove existing non-empty out_dir before staging",
    )

    p_check = sub.add_parser(
        "check-registry",
        help="Compare staged package against npm registry (prints 'publish' or 'skip')",
    )
    p_check.add_argument("staged_dir", type=pathlib.Path, help="Staged package directory")
    p_check.add_argument("version", help="Expected SemVer version")
    p_check.add_argument(
        "--registry",
        default=DEFAULT_REGISTRY,
        help=f"npm registry base URL (default: {DEFAULT_REGISTRY})",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    root = repo_root_from_script()

    if args.self_test:
        if args.command is not None:
            print("ERROR: --self-test cannot be combined with a subcommand", file=sys.stderr)
            return 2
        try:
            run_self_test(root)
        except Exception as exc:  # noqa: BLE001
            print(f"FAIL: {exc}", file=sys.stderr)
            return 1
        return 0

    if args.command == "dist-tag":
        try:
            print(dist_tag(args.version))
        except ValueError as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 2
        return 0

    if args.command == "stage":
        try:
            counts = stage(
                root,
                args.out_dir,
                version=args.version,
                clean=args.clean,
            )
        except Exception as exc:  # noqa: BLE001
            print(f"ERROR: {exc}", file=sys.stderr)
            return 1
        print(
            f"Staged {PACKAGE_NAME} into {args.out_dir} "
            f"(v8={counts['v8']} .d.ts, lite={counts['lite']} .d.ts, "
            f"esm={counts['esm']} .d.ts, total={counts['total']} files)"
        )
        return 0

    if args.command == "check-registry":
        try:
            action = check_registry(
                args.staged_dir,
                args.version,
                registry=args.registry,
            )
        except Exception as exc:  # noqa: BLE001
            print(f"ERROR: {exc}", file=sys.stderr)
            return 1
        print(action)
        return 0

    parser.print_help(sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
