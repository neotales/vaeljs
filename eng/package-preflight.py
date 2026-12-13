#!/usr/bin/env python3
"""Preflight ordering, include-path containment, failure classification, and rate-limit parsing for vaeljs crates.io publishing."""

from __future__ import annotations

import argparse
import contextlib
import datetime
import email.utils
import io
import json
import math
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time
import tomllib
from typing import Any

# Canonical 18-crate topological publish order (normal, build, and versioned dev deps).
PACKAGES: tuple[str, ...] = (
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
PACKAGE_SET: frozenset[str] = frozenset(PACKAGES)
PACKAGE_INDEX: dict[str, int] = {name: idx for idx, name in enumerate(PACKAGES)}

ANSI_CSI_RE = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]")
ANSI_OSC_RE = re.compile(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")

NO_MATCH_RE = re.compile(r"no matching package named `([^`]+)` found")
SELECT_REQ_RE = re.compile(r'failed to select a version for the requirement `([^\s`]+)\s*=\s*"([^"]+)"`')
SELECT_PLAIN_RE = re.compile(r"failed to select a version for `([^`]+)`")
VERSIONS_MEET_RE = re.compile(r"versions that meet the requirements `([^`]+)`")
LOCATION_SEARCHED_RE = re.compile(r"(?im)^\s*location searched:\s*(.+?)\s*$")
REQUIRED_BY_RE = re.compile(r"(?im)^\s*(?:\.\.\.\s*)?required by package\s+`([^\s`]+)\s+v([^\s`]+)")
ERROR_LINE_RE = re.compile(r"^\s*error(?:\[[^\]]*\])?:(.*)$", re.IGNORECASE)

ALLOWED_ERROR_PREFIXES: tuple[str, ...] = (
    "failed to prepare local package for uploading",
    "no matching package named `",
    "failed to select a version for the requirement `",
    "failed to select a version for `",
)

CORE_FATAL_FAILURE_MARKERS: tuple[str, ...] = (
    "failed to verify package tarball",
    "could not compile",
    "aborting due to",
    "failed to parse manifest",
    "failed to load manifest",
    "no matching package for override",
)

TRANSIENT_NETWORK_RE = re.compile(
    r"(?i)(?:\bspurious\s+network\s+error\b|\bhttp(?:/[0-9.]+)?\s+50[0234]\b|"
    r"\bstatus(?:\s+code)?[:\s]+50[0234]\b|"
    r"\b50[0234]\s+(?:internal\s+server\s+error|bad\s+gateway|service\s+unavailable|gateway\s+timeout)\b|"
    r"\bconnection\s+reset\b|\btimed\s+out\b|"
    r"\btls\b[^\n]*(?:reset|handshake|unexpected\s+eof))"
)

RATE_LIMIT_DETECT_RE = re.compile(
    r"(?i)(?:\bhttp(?:/[0-9.]+)?\s+429\b|\bstatus(?:\s+code)?[:\s]+429\b|\b429\s+too\s+many\s+requests\b|"
    r"\brate[\s_-]*limit(?:ed|ing)?\b|\btoo\s+many\s+requests\b|\b(?:please\s+)?try\s+again\s+(?:after|in)\b|"
    r"\bretry-after\s*:)"
)
RETRY_AFTER_DATE_RE = re.compile(
    r"(?i)(?:(?:please\s+)?try\s+again\s+after\s+|retry-after\s*:\s*)"
    r"((?:[A-Za-z]{3},\s*)?\d{1,2}\s+[A-Za-z]{3}\s+\d{4}\s+\d{2}:\d{2}:\d{2}\s+(?:GMT|UTC|[+-]\d{4}))"
)
RETRY_AFTER_ISO_RE = re.compile(
    r"(?i)(?:(?:please\s+)?try\s+again\s+after\s+|retry-after\s*:\s*)"
    r"(\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:[Zz]|[+-]\d{2}:?\d{2}))"
)
RETRY_IN_DURATION_RE = re.compile(
    r"(?i)\btry\s+again\s+in\s+(\d+(?:\.\d+)?)\s*"
    r"(seconds?|secs?|s|minutes?|mins?|m|hours?|hrs?|h)\b"
)
RETRY_AFTER_SECONDS_RE = re.compile(
    r"(?i)\bretry-after\s*:\s*(\d+(?:\.\d+)?)\s*(?:seconds?|secs?|s)?(?=$|[\s.,;)\]}])"
)
DURATION_UNIT_SECONDS: dict[str, int] = {
    "s": 1,
    "sec": 1,
    "secs": 1,
    "second": 1,
    "seconds": 1,
    "m": 60,
    "min": 60,
    "mins": 60,
    "minute": 60,
    "minutes": 60,
    "h": 3600,
    "hr": 3600,
    "hrs": 3600,
    "hour": 3600,
    "hours": 3600,
}


def repo_root_from_script() -> pathlib.Path:
    return pathlib.Path(__file__).resolve().parent.parent


def strip_ansi(text: str) -> str:
    cleaned = ANSI_OSC_RE.sub("", text)
    return ANSI_CSI_RE.sub("", cleaned)


def load_workspace_version(root: pathlib.Path) -> str:
    with (root / "Cargo.toml").open("rb") as f:
        data = tomllib.load(f)
    version = data.get("workspace", {}).get("package", {}).get("version")
    if not isinstance(version, str) or not version:
        raise ValueError("missing [workspace.package].version in Cargo.toml")
    return version


def check_order(root: pathlib.Path) -> list[str]:
    errors: list[str] = []
    if len(PACKAGES) != len(PACKAGE_SET):
        errors.append("PACKAGES contains duplicate crate names")
        return errors

    cmd = [
        "cargo",
        "metadata",
        "--offline",
        "--no-deps",
        "--format-version",
        "1",
        "--manifest-path",
        str(root / "Cargo.toml"),
    ]
    try:
        proc = subprocess.run(cmd, check=True, capture_output=True, text=True)
    except subprocess.CalledProcessError as exc:
        stderr = (exc.stderr or "").strip()
        return [f"cargo metadata --offline failed (exit {exc.returncode}): {stderr}"]

    meta: dict[str, Any] = json.loads(proc.stdout)
    ws_ids = set(meta.get("workspace_members", []))
    ws_pkgs = [p for p in meta.get("packages", []) if p.get("id") in ws_ids]
    ws_names = {p["name"] for p in ws_pkgs}

    if ws_names != PACKAGE_SET:
        missing = sorted(PACKAGE_SET - ws_names)
        extra = sorted(ws_names - PACKAGE_SET)
        errors.append(
            f"workspace package set does not match PACKAGES (missing={missing}, extra={extra})"
        )
        return errors

    for pkg in ws_pkgs:
        pkg_name = pkg["name"]
        pkg_idx = PACKAGE_INDEX[pkg_name]
        for dep in pkg.get("dependencies", []):
            dep_name = dep.get("name")
            if dep_name not in PACKAGE_SET:
                continue
            kind = dep.get("kind")  # None (normal), "build", or "dev"
            req = dep.get("req")
            if kind == "dev" and (not req or req == "*"):
                continue
            if kind not in (None, "build", "dev"):
                errors.append(f"{pkg_name}: unexpected dependency kind {kind!r} for {dep_name}")
                continue
            dep_idx = PACKAGE_INDEX[dep_name]
            if dep_idx >= pkg_idx:
                errors.append(
                    f"topological order violation: {pkg_name} (#{pkg_idx + 1}) "
                    f"{kind or 'normal'}-depends on {dep_name} (#{dep_idx + 1})"
                )

    return errors


def classify_publish_failure(
    raw_output: str,
    package: str,
    status: int,
    workspace_version: str,
) -> tuple[bool, str]:
    if status == 0:
        return (False, "publish exited with status 0 (not a failure)")

    if package not in PACKAGE_SET:
        return (False, f"unknown package {package!r} not in PACKAGES")

    cleaned = strip_ansi(raw_output)
    lowered = cleaned.lower()

    if RATE_LIMIT_DETECT_RE.search(cleaned):
        return (False, "rate-limit response detected (handle via --parse-rate-limit, not index lag)")

    for marker in CORE_FATAL_FAILURE_MARKERS:
        if marker in lowered:
            return (False, f"fatal failure marker detected: {marker!r}")

    transient_m = TRANSIENT_NETWORK_RE.search(cleaned)
    if transient_m:
        return (True, f"transient_network: {transient_m.group(0).strip()}")

    if "failed to update registry" in lowered:
        return (False, "fatal failure marker detected: 'failed to update registry'")

    for line in cleaned.splitlines():
        err_m = ERROR_LINE_RE.match(line)
        if err_m:
            msg = err_m.group(1).strip().lower()
            if not any(msg.startswith(prefix) for prefix in ALLOWED_ERROR_PREFIXES):
                return (False, f"non-index error line detected: {line.strip()}")

    locations = LOCATION_SEARCHED_RE.findall(cleaned)
    if not locations:
        return (False, "missing 'location searched: crates.io index' in error output")
    for loc in locations:
        if loc.strip() != "crates.io index":
            return (False, f"non-crates.io lookup detected: location searched = {loc.strip()!r}")

    pkg_idx = PACKAGE_INDEX[package]
    prior_siblings = set(PACKAGES[:pkg_idx])
    expected_exact = f"={workspace_version}"

    matched_siblings: list[str] = []

    for dep_name in NO_MATCH_RE.findall(cleaned):
        if dep_name not in prior_siblings:
            return (
                False,
                f"missing package {dep_name!r} is not an earlier workspace sibling of {package!r}",
            )
        matched_siblings.append(dep_name)

    for dep_name, req in SELECT_REQ_RE.findall(cleaned):
        if dep_name not in prior_siblings:
            return (
                False,
                f"unselected package {dep_name!r} is not an earlier workspace sibling of {package!r}",
            )
        if req not in (expected_exact, workspace_version):
            return (
                False,
                f"requirement mismatch for {dep_name!r}: got {req!r}, expected {expected_exact!r}",
            )
        matched_siblings.append(dep_name)

    plain_selects = SELECT_PLAIN_RE.findall(cleaned)
    if plain_selects:
        meets = VERSIONS_MEET_RE.findall(cleaned)
        if not meets:
            return (False, "missing version requirement detail in 'failed to select a version' output")
        for req in meets:
            if req not in (expected_exact, workspace_version):
                return (
                    False,
                    f"requirement mismatch in version selection: got {req!r}, expected {expected_exact!r}",
                )
        for dep_name in plain_selects:
            if dep_name not in prior_siblings:
                return (
                    False,
                    f"unselected package {dep_name!r} is not an earlier workspace sibling of {package!r}",
                )
            matched_siblings.append(dep_name)

    if not matched_siblings:
        return (False, "no unpublished workspace sibling error matched in output")

    req_by = REQUIRED_BY_RE.findall(cleaned)
    for req_pkg, req_ver in req_by:
        if req_pkg not in PACKAGE_SET:
            return (False, f"unexpected 'required by package' {req_pkg!r} outside workspace")
        if req_ver != workspace_version:
            return (
                False,
                f"'required by package' {req_pkg!r} has version {req_ver!r}, expected {workspace_version!r}",
            )

    unique_siblings = sorted(set(matched_siblings))
    return (True, f"unpublished workspace sibling(s) pending crates.io index: {', '.join(unique_siblings)}")


def parse_rate_limit(
    raw_output: str,
    *,
    min_wait: int = 60,
    fallback_wait: int | None = None,
    now: datetime.datetime | None = None,
) -> int | None:
    if min_wait < 1:
        raise ValueError(f"min_wait must be >= 1, got {min_wait}")
    if fallback_wait is not None and fallback_wait < 1:
        raise ValueError(f"fallback_wait must be >= 1, got {fallback_wait}")
    effective_fallback = min_wait if fallback_wait is None else fallback_wait

    cleaned = strip_ansi(raw_output)
    if not RATE_LIMIT_DETECT_RE.search(cleaned):
        return None

    ref_now = now or datetime.datetime.now(datetime.timezone.utc)
    if ref_now.tzinfo is None:
        ref_now = ref_now.replace(tzinfo=datetime.timezone.utc)

    retry_datetimes: list[datetime.datetime] = []
    for date_str in RETRY_AFTER_DATE_RE.findall(cleaned):
        try:
            retry_datetimes.append(email.utils.parsedate_to_datetime(date_str.strip()))
        except (TypeError, ValueError):
            continue

    for iso_str in RETRY_AFTER_ISO_RE.findall(cleaned):
        try:
            retry_datetimes.append(datetime.datetime.fromisoformat(iso_str.strip()))
        except ValueError:
            continue

    candidate_deltas: list[float] = []
    for retry_at in retry_datetimes:
        if retry_at.tzinfo is None:
            retry_at = retry_at.replace(tzinfo=datetime.timezone.utc)
        candidate_deltas.append((retry_at - ref_now).total_seconds())

    for amount_str, unit in RETRY_IN_DURATION_RE.findall(cleaned):
        multiplier = DURATION_UNIT_SECONDS.get(unit.lower())
        if multiplier is not None:
            candidate_deltas.append(float(amount_str) * multiplier)

    for secs_str in RETRY_AFTER_SECONDS_RE.findall(cleaned):
        candidate_deltas.append(float(secs_str))

    if not candidate_deltas:
        return max(min_wait, effective_fallback)

    best_wait = min_wait
    for delta_secs in candidate_deltas:
        candidate = max(min_wait, math.ceil(delta_secs) + 5)
        if candidate > best_wait:
            best_wait = candidate

    return best_wait


# Literal include_str!("...") / include_bytes!("...") and the raw-string forms.
# Non-literal arguments (concat!, consts) are not resolved here; every call in
# this workspace is a string literal, which is the form cargo package embeds.
INCLUDE_NORMAL_RE = re.compile(
    r"""include_(str|bytes)!\s*\(\s*"((?:[^"\\]|\\.)*)"\s*\)"""
)
INCLUDE_RAW_RE = re.compile(
    r"""include_(str|bytes)!\s*\(\s*r(#*)"(.*?)"\2\s*\)""",
    re.DOTALL,
)
_RUST_SIMPLE_ESCAPES: dict[str, str] = {
    "\\": "\\",
    '"': '"',
    "'": "'",
    "n": "\n",
    "r": "\r",
    "t": "\t",
    "0": "\0",
}


def unescape_rust_string(literal: str) -> str:
    """Decode a basic Rust string literal body (no surrounding quotes)."""
    out: list[str] = []
    i = 0
    while i < len(literal):
        ch = literal[i]
        if ch != "\\":
            out.append(ch)
            i += 1
            continue
        if i + 1 >= len(literal):
            raise ValueError("trailing backslash")
        nxt = literal[i + 1]
        mapped = _RUST_SIMPLE_ESCAPES.get(nxt)
        if mapped is not None:
            out.append(mapped)
            i += 2
            continue
        if nxt == "u" and i + 2 < len(literal) and literal[i + 2] == "{":
            end = literal.find("}", i + 3)
            if end == -1:
                raise ValueError("unterminated unicode escape")
            hexpart = literal[i + 3 : end]
            if not hexpart or any(c not in "0123456789abcdefABCDEF" for c in hexpart):
                raise ValueError(f"invalid unicode escape \\u{{{hexpart}}}")
            out.append(chr(int(hexpart, 16)))
            i = end + 1
            continue
        raise ValueError(f"unknown escape \\{nxt}")
    return "".join(out)


def iter_crate_rust_sources(crate_dir: pathlib.Path) -> list[pathlib.Path]:
    """Every `.rs` file under `src/` plus `build.rs`, if present.

    Symlinked directories are not descended into, so a link out of the crate
    cannot hide an include or pull in another crate's sources.
    """
    files: list[pathlib.Path] = []
    src = crate_dir / "src"
    if src.is_dir():
        for dirpath, dirnames, filenames in os.walk(src, followlinks=False):
            current = pathlib.Path(dirpath)
            dirnames[:] = [name for name in dirnames if not (current / name).is_symlink()]
            for name in filenames:
                if name.endswith(".rs"):
                    files.append(current / name)
    build_rs = crate_dir / "build.rs"
    if build_rs.is_file():
        files.append(build_rs)
    files.sort()
    return files


def check_crate_include_paths(crate_dir: pathlib.Path) -> list[str]:
    """Fail if an `include_str!` / `include_bytes!` literal leaves this crate or is missing.

    Paths are resolved from the `.rs` file's parent, then checked with
    `resolved.is_relative_to(crate_dir)`. `../../data/...` from `src/chars/`
    stays inside the crate; `../../other-crate/...` does not. A missing target
    fails even when the path does not escape, because `cargo package`
    verification cannot read it either.
    """
    crate_root = crate_dir.resolve()
    errors: list[str] = []
    for rs_path in iter_crate_rust_sources(crate_dir):
        text = rs_path.read_text(encoding="utf-8", errors="replace")
        rel_rs = rs_path.relative_to(crate_dir)
        found: list[tuple[int, str, str, bool]] = []
        for match in INCLUDE_NORMAL_RE.finditer(text):
            found.append((match.start(), match.group(1), match.group(2), False))
        for match in INCLUDE_RAW_RE.finditer(text):
            found.append((match.start(), match.group(1), match.group(3), True))
        found.sort(key=lambda item: item[0])
        for start, kind, raw, is_raw in found:
            line = text.count("\n", 0, start) + 1
            shown = f'include_{kind}!({("r" if is_raw else "")}"{raw}")'
            if is_raw:
                literal = raw
            else:
                try:
                    literal = unescape_rust_string(raw)
                except ValueError as exc:
                    errors.append(f"{rel_rs}:{line}: {shown} is not a valid Rust string ({exc})")
                    continue
            resolved = (rs_path.parent / literal).resolve()
            if not resolved.is_relative_to(crate_root):
                errors.append(
                    f"{rel_rs}:{line}: {shown} resolves to {resolved}, "
                    f"which escapes crate root {crate_root}"
                )
                continue
            if not resolved.is_file():
                why = "is not a file" if resolved.exists() else "does not exist"
                errors.append(f"{rel_rs}:{line}: {shown} resolves to {resolved}, which {why}")
    return errors


def publishable_crate_dirs(root: pathlib.Path) -> tuple[dict[str, pathlib.Path], list[str]]:
    """Map each of the 18 publishable crates to its package directory."""
    cmd = [
        "cargo",
        "metadata",
        "--offline",
        "--no-deps",
        "--format-version",
        "1",
        "--manifest-path",
        str(root / "Cargo.toml"),
    ]
    try:
        proc = subprocess.run(cmd, check=True, capture_output=True, text=True)
    except subprocess.CalledProcessError as exc:
        stderr = (exc.stderr or "").strip()
        return {}, [f"cargo metadata --offline failed (exit {exc.returncode}): {stderr}"]

    meta: dict[str, Any] = json.loads(proc.stdout)
    ws_ids = set(meta.get("workspace_members", []))
    dirs: dict[str, pathlib.Path] = {}
    for pkg in meta.get("packages", []):
        if pkg.get("id") not in ws_ids:
            continue
        name = pkg.get("name")
        if name not in PACKAGE_SET:
            continue
        manifest = pkg.get("manifest_path")
        if not isinstance(manifest, str) or not manifest:
            return {}, [f"{name}: cargo metadata missing manifest_path"]
        dirs[name] = pathlib.Path(manifest).parent
    missing = [name for name in PACKAGES if name not in dirs]
    if missing:
        return dirs, [f"cargo metadata missing publishable crate dirs: {missing}"]
    return dirs, []


def check_workspace_include_paths(root: pathlib.Path) -> list[str]:
    """Run the include-path check on every publishable crate."""
    dirs, lookup_errors = publishable_crate_dirs(root)
    if lookup_errors:
        return lookup_errors
    errors: list[str] = []
    for name in PACKAGES:
        crate_dir = dirs[name]
        for err in check_crate_include_paths(crate_dir):
            errors.append(f"{name}: {err}")
    return errors


def run_include_path_preflight(root: pathlib.Path) -> int:
    """Static include-path check for all 18 crates. Runs before `cargo publish --dry-run`."""
    dirs, lookup_errors = publishable_crate_dirs(root)
    if lookup_errors:
        print("ERROR: include path check could not locate crates:", file=sys.stderr)
        for err in lookup_errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    failures = 0
    for idx, name in enumerate(PACKAGES, start=1):
        errors = check_crate_include_paths(dirs[name])
        if errors:
            failures += 1
            print(f"[{idx:2d}/{len(PACKAGES)}] {name}: FAIL (include path)", file=sys.stderr)
            for err in errors:
                print(f"  - {err}", file=sys.stderr)
        else:
            print(f"[{idx:2d}/{len(PACKAGES)}] {name}: PASS (include paths)")
    if failures:
        print(
            f"ERROR: include path check failed for {failures} crate(s)",
            file=sys.stderr,
        )
        return 1
    return 0


def assert_include_path_fixtures() -> None:
    """Positive and negative fixtures for the include-path check.

    The positive layout mirrors `vaeljs-builtins/src/chars/case_map_test.rs`:
    `../../data/unicode/...` from `src/chars/` stays inside the crate. The
    negative layout mirrors the `vaeljs-lite-core` publish failure:
    `../../vaeljs-core/...` from `src/` leaves the crate even when the target
    exists in the workspace.
    """
    with tempfile.TemporaryDirectory(prefix="vaeljs-preflight-includes-") as tmp:
        root = pathlib.Path(tmp)

        crate = root / "vaeljs-builtins"
        data = crate / "data" / "unicode" / "UnicodeData-16.0.0.txt"
        data.parent.mkdir(parents=True)
        data.write_text("unicode\n", encoding="utf-8")
        chars = crate / "src" / "chars"
        chars.mkdir(parents=True)
        (chars / "case_map_test.rs").write_text(
            'const UNICODEDATA_ARTIFACT: &[u8] = include_bytes!("../../data/unicode/UnicodeData-16.0.0.txt");\n',
            encoding="utf-8",
        )
        (crate / "README.md").write_text("readme\n", encoding="utf-8")
        (crate / "src" / "facade.js").write_text("function create() {}\n", encoding="utf-8")
        (crate / "src" / "lib.rs").write_text(
            '#[doc = include_str!("../README.md")]\n'
            'const FACADE: &str = include_str!("facade.js");\n',
            encoding="utf-8",
        )
        assert check_crate_include_paths(crate) == [], check_crate_include_paths(crate)

        # Walking out and back still names a file inside the crate.
        (crate / "src" / "roundtrip.rs").write_text(
            'const FACADE: &str = include_str!("../../vaeljs-builtins/src/facade.js");\n',
            encoding="utf-8",
        )
        assert check_crate_include_paths(crate) == [], check_crate_include_paths(crate)

        lite = root / "vaeljs-lite-core"
        (lite / "src").mkdir(parents=True)
        outside = root / "vaeljs-core" / "src" / "builtins"
        outside.mkdir(parents=True)
        (outside / "keepass.js").write_text("function createVaelKeepass() {}\n", encoding="utf-8")
        (lite / "src" / "keepass.rs").write_text(
            'const FACTORY_SOURCE: &str = include_str!("../../vaeljs-core/src/builtins/keepass.js");\n',
            encoding="utf-8",
        )
        escape_errors = check_crate_include_paths(lite)
        assert escape_errors and "escapes crate root" in escape_errors[0], escape_errors
        assert "keepass.rs" in escape_errors[0], escape_errors

        missing = root / "missing-crate"
        (missing / "src").mkdir(parents=True)
        (missing / "src" / "lib.rs").write_text(
            'const MISSING: &str = include_str!("nope.js");\n'
            'const SPACED: &[u8] = include_bytes!( "missing.bin" );\n',
            encoding="utf-8",
        )
        missing_errors = check_crate_include_paths(missing)
        assert len(missing_errors) == 2, missing_errors
        assert all("does not exist" in err for err in missing_errors), missing_errors

        (root / "outside.txt").write_text("x\n", encoding="utf-8")
        (missing / "build.rs").write_text(
            'const OUTSIDE: &str = include_str!("../outside.txt");\n',
            encoding="utf-8",
        )
        build_errors = check_crate_include_paths(missing)
        assert any("build.rs" in err and "escapes crate root" in err for err in build_errors), build_errors

        raw = root / "raw-crate"
        (raw / "src").mkdir(parents=True)
        (root / "escape.js").write_text("nope\n", encoding="utf-8")
        (raw / "src" / "lib.rs").write_text(
            'const RAW: &str = include_str!(r"../../escape.js");\n',
            encoding="utf-8",
        )
        raw_errors = check_crate_include_paths(raw)
        assert raw_errors and "escapes crate root" in raw_errors[0], raw_errors

        escaped_name = root / "escaped-name"
        (escaped_name / "src").mkdir(parents=True)
        (escaped_name / "src" / 'a"b.js').write_text("ok\n", encoding="utf-8")
        (escaped_name / "src" / "lib.rs").write_text(
            'const NAMED: &str = include_str!("a\\"b.js");\n',
            encoding="utf-8",
        )
        assert check_crate_include_paths(escaped_name) == [], check_crate_include_paths(escaped_name)


def cargo_env_for_workspace(root: pathlib.Path) -> dict[str, str]:
    env = os.environ.copy()
    cache_archive = root / "target" / "librusty_v8_cache.a"
    if "RUSTY_V8_ARCHIVE" not in env and cache_archive.is_file():
        env["RUSTY_V8_ARCHIVE"] = str(cache_archive)
    return env


def run_dry_run_preflight(root: pathlib.Path, *, skip_dry_run: bool = False) -> int:
    order_errors = check_order(root)
    if order_errors:
        print("ERROR: topological order check failed:", file=sys.stderr)
        for err in order_errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    if run_include_path_preflight(root) != 0:
        return 1

    if skip_dry_run:
        print(
            f"package-preflight: PASS (include paths ok for {len(PACKAGES)} crates; dry-run skipped)"
        )
        return 0

    workspace_version = load_workspace_version(root)
    cargo_env = cargo_env_for_workspace(root)
    failures: list[tuple[str, str]] = []

    for idx, pkg in enumerate(PACKAGES, start=1):
        cmd = ["cargo", "publish", "-p", pkg, "--dry-run", "--locked"]
        transient_retries = 0
        while True:
            proc = subprocess.run(
                cmd,
                cwd=root,
                env=cargo_env,
                capture_output=True,
                text=True,
            )
            combined = f"{proc.stdout}\n{proc.stderr}"
            if proc.returncode == 0:
                print(f"[{idx:2d}/{len(PACKAGES)}] {pkg}: PASS (dry-run ok)")
                break

            is_retryable, reason = classify_publish_failure(
                combined,
                pkg,
                proc.returncode,
                workspace_version,
            )
            if is_retryable and reason.startswith("transient_network"):
                transient_retries += 1
                if transient_retries <= 3:
                    print(
                        f"[{idx:2d}/{len(PACKAGES)}] {pkg}: {reason}; retrying in 10s ({transient_retries}/3)",
                        file=sys.stderr,
                    )
                    time.sleep(10)
                    continue
                print(f"[{idx:2d}/{len(PACKAGES)}] {pkg}: FAIL ({reason}; exhausted 3 retries)", file=sys.stderr)
                if combined.strip():
                    print(combined.strip(), file=sys.stderr)
                failures.append((pkg, reason))
                break

            if is_retryable:
                print(f"[{idx:2d}/{len(PACKAGES)}] {pkg}: PASS ({reason})")
            else:
                print(f"[{idx:2d}/{len(PACKAGES)}] {pkg}: FAIL ({reason})", file=sys.stderr)
                if combined.strip():
                    print(combined.strip(), file=sys.stderr)
                failures.append((pkg, reason))
            break

    if failures:
        print(
            f"ERROR: package preflight failed for {len(failures)} crate(s): "
            + ", ".join(name for name, _ in failures),
            file=sys.stderr,
        )
        return 1

    print(f"package-preflight: PASS (all {len(PACKAGES)} crates verified in topological order)")
    return 0


def run_self_test(real_root: pathlib.Path) -> int:
    # 1. Verify topological order on the real workspace.
    order_errors = check_order(real_root)
    assert not order_errors, f"real workspace order check failed: {order_errors}"

    ver = load_workspace_version(real_root)

    # 2. Classification fixtures (positive and negative).
    ansi_missing = (
        "\x1b[1;31merror\x1b[0m: failed to prepare local package for uploading\n\n"
        "Caused by:\n"
        "  \x1b[1mno matching package named\x1b[0m `vaeljs-module-policy` found\n"
        "  location searched: crates.io index\n"
        f"  required by package `vaeljs-manifest v{ver} (/repo/vaeljs-manifest)`\n"
    )
    ok, msg = classify_publish_failure(ansi_missing, "vaeljs-manifest", 101, ver)
    assert ok, f"ANSI sibling missing must pass: {msg}"

    plain_missing = (
        "error: failed to prepare local package for uploading\n\n"
        "Caused by:\n"
        "  no matching package named `vaeljs-dts` found\n"
        "  location searched: crates.io index\n"
        f"  required by package `vaeljs-core v{ver} (/repo/vaeljs-core)`\n"
    )
    ok, msg = classify_publish_failure(plain_missing, "vaeljs-core", 101, ver)
    assert ok, f"plain sibling missing must pass: {msg}"

    sibling_ver_select = (
        "error: failed to prepare local package for uploading\n\n"
        "Caused by:\n"
        f'  failed to select a version for the requirement `vaeljs-npm = "={ver}"`\n'
        "  candidate versions found which didn't match: 0.0.0-alpha.2\n"
        "  location searched: crates.io index\n"
        f"  required by package `vaeljs-lite v{ver} (/repo/vaeljs-lite)`\n"
    )
    ok, msg = classify_publish_failure(sibling_ver_select, "vaeljs-lite", 101, ver)
    assert ok, f"sibling version select at shared version must pass: {msg}"

    external_missing = (
        "error: failed to prepare local package for uploading\n\n"
        "Caused by:\n"
        "  no matching package named `nonexistent-external-crate` found\n"
        "  location searched: crates.io index\n"
        f"  required by package `vaeljs-manifest v{ver} (/repo/vaeljs-manifest)`\n"
    )
    ok, _ = classify_publish_failure(external_missing, "vaeljs-manifest", 101, ver)
    assert not ok, "external missing package must fail"

    wrong_req = (
        "error: failed to prepare local package for uploading\n\n"
        "Caused by:\n"
        '  failed to select a version for the requirement `vaeljs-module-policy = "^0.1.0"`\n'
        "  location searched: crates.io index\n"
        f"  required by package `vaeljs-manifest v{ver} (/repo/vaeljs-manifest)`\n"
    )
    ok, _ = classify_publish_failure(wrong_req, "vaeljs-manifest", 101, ver)
    assert not ok, "wrong requirement version must fail"

    tarball_err = (
        "error: failed to verify package tarball\n\n"
        "Caused by:\n"
        "  error[E0425]: cannot find value `missing_sym` in this scope\n"
        "error: could not compile `vaeljs-manifest` (lib)\n"
    )
    ok, _ = classify_publish_failure(tarball_err, "vaeljs-manifest", 101, ver)
    assert not ok, "tarball/compile failure must fail"

    manifest_err = (
        "error: failed to parse manifest at `/repo/vaeljs-manifest/Cargo.toml`\n\n"
        "Caused by:\n"
        "  expected `=`\n"
    )
    ok, _ = classify_publish_failure(manifest_err, "vaeljs-manifest", 101, ver)
    assert not ok, "manifest failure must fail"

    path_lookup = (
        "error: failed to prepare local package for uploading\n\n"
        "Caused by:\n"
        "  no matching package named `vaeljs-module-policy` found\n"
        "  location searched: /repo/vaeljs-module-policy\n"
        f"  required by package `vaeljs-manifest v{ver} (/repo/vaeljs-manifest)`\n"
    )
    ok, _ = classify_publish_failure(path_lookup, "vaeljs-manifest", 101, ver)
    assert not ok, "non-crates.io path lookup must fail"

    mixed_ext_int = (
        "error: failed to prepare local package for uploading\n\n"
        "Caused by:\n"
        "  no matching package named `vaeljs-module-policy` found\n"
        "  location searched: crates.io index\n"
        f"  required by package `vaeljs-manifest v{ver} (/repo/vaeljs-manifest)`\n"
        "  no matching package named `external-typo` found\n"
        "  location searched: crates.io index\n"
        f"  required by package `vaeljs-manifest v{ver} (/repo/vaeljs-manifest)`\n"
    )
    ok, _ = classify_publish_failure(mixed_ext_int, "vaeljs-manifest", 101, ver)
    assert not ok, "mixed external+internal missing packages must fail"

    ok, _ = classify_publish_failure(plain_missing, "vaeljs-core", 0, ver)
    assert not ok, "status 0 must fail"

    spurious_err = (
        "error: failed to update registry `crates-io`\n\n"
        "Caused by:\n"
        "  spurious network error (3 tries remaining): [56] Failure when receiving data from the peer\n"
    )
    ok, msg = classify_publish_failure(spurious_err, "vaeljs-manifest", 101, ver)
    assert ok and msg.startswith("transient_network:"), f"spurious network error must retry: {msg}"

    http_502 = (
        "error: failed to publish to registry at https://crates.io\n\n"
        "Caused by:\n"
        "  the remote server responded with an error (status 502 Bad Gateway)\n"
    )
    ok, msg = classify_publish_failure(http_502, "vaeljs-manifest", 101, ver)
    assert ok and msg.startswith("transient_network:"), f"HTTP 502 must retry: {msg}"

    http_503 = "HTTP/2 503 Service Unavailable\n"
    ok, msg = classify_publish_failure(http_503, "vaeljs-manifest", 101, ver)
    assert ok and msg.startswith("transient_network:"), f"HTTP 503 must retry: {msg}"

    conn_reset = (
        "error: failed to update registry `crates-io`\n\n"
        "Caused by:\n"
        "  [56] Recv failure: Connection reset by peer\n"
    )
    ok, msg = classify_publish_failure(conn_reset, "vaeljs-manifest", 101, ver)
    assert ok and msg.startswith("transient_network:"), f"connection reset must retry: {msg}"

    timed_out = "error: failed to publish: operation timed out\n"
    ok, msg = classify_publish_failure(timed_out, "vaeljs-manifest", 101, ver)
    assert ok and msg.startswith("transient_network:"), f"timed out must retry: {msg}"

    registry_fatal = (
        "error: failed to update registry `crates-io`\n\n"
        "Caused by:\n"
        "  permission denied\n"
    )
    ok, _ = classify_publish_failure(registry_fatal, "vaeljs-manifest", 101, ver)
    assert not ok, "non-transient registry failure must fail"

    compile_with_timeout = (
        "error: could not compile `vaeljs-manifest` (lib): timed out symbol\n"
    )
    ok, _ = classify_publish_failure(compile_with_timeout, "vaeljs-manifest", 101, ver)
    assert not ok, "compile error must stay fatal even if text mentions timed out"

    # 3. Rate-limit detection & wait-time calculation.
    fixed_now = datetime.datetime(2026, 12, 4, 18, 0, 0, tzinfo=datetime.timezone.utc)

    bare_429 = (
        "error: failed to publish to registry at https://crates.io\n\n"
        "Caused by:\n"
        "  the remote server responded with an error (status 429 Too Many Requests): rate limit exceeded\n"
    )
    assert parse_rate_limit(bare_429, min_wait=60, now=fixed_now) == 60

    future_dt = fixed_now + datetime.timedelta(seconds=180)
    future_http = email.utils.format_datetime(future_dt, usegmt=True)
    future_429 = (
        "error: failed to publish to registry at https://crates.io\n\n"
        "Caused by:\n"
        "  the remote server responded with an error (status 429 Too Many Requests): "
        f"You have published too many new crates in a short period of time. Please try again after {future_http} or email help@crates.io.\n"
    )
    wait_future = parse_rate_limit(future_429, min_wait=60, now=fixed_now)
    assert wait_future is not None and wait_future >= 185, f"expected >=185s, got {wait_future}"

    ten_min_dt = fixed_now + datetime.timedelta(seconds=600)
    ten_min_http = email.utils.format_datetime(ten_min_dt, usegmt=True)
    ten_min_429 = (
        "error: failed to publish to registry at https://crates.io\n\n"
        "Caused by:\n"
        "  the remote server responded with an error (status 429 Too Many Requests): "
        f"You have published too many new crates in a short period of time. Please try again after {ten_min_http} or email help@crates.io.\n"
    )
    wait_ten_min = parse_rate_limit(ten_min_429, min_wait=60, now=fixed_now)
    assert wait_ten_min is not None and wait_ten_min >= 605, f"expected >=605s, got {wait_ten_min}"

    iso_z_429 = (
        "HTTP/1.1 429 Too Many Requests\n"
        "Please try again after 2026-12-04T18:10:00Z\n"
    )
    wait_iso_z = parse_rate_limit(iso_z_429, min_wait=60, now=fixed_now)
    assert wait_iso_z is not None and wait_iso_z >= 605, f"expected >=605s for ISO Z, got {wait_iso_z}"

    iso_offset_429 = "Please try again after 2026-12-04T18:10:00.250+00:00"
    wait_iso_offset = parse_rate_limit(iso_offset_429, min_wait=60, now=fixed_now)
    assert wait_iso_offset is not None and wait_iso_offset >= 606, (
        f"expected >=606s for fractional ISO +00:00, got {wait_iso_offset}"
    )

    rel_min_429 = "status 429 Too Many Requests: try again in 10 minutes"
    wait_rel_min = parse_rate_limit(rel_min_429, min_wait=60, now=fixed_now)
    assert wait_rel_min is not None and wait_rel_min >= 605, f"expected >=605s, got {wait_rel_min}"

    rel_sec_429 = "try again in 598 seconds"
    wait_rel_sec = parse_rate_limit(rel_sec_429, min_wait=60, now=fixed_now)
    assert wait_rel_sec is not None and wait_rel_sec >= 603, f"expected >=603s, got {wait_rel_sec}"

    retry_after_429 = "HTTP/1.1 429 Too Many Requests\nRetry-After: 300\n"
    wait_retry_after = parse_rate_limit(retry_after_429, min_wait=60, now=fixed_now)
    assert wait_retry_after is not None and wait_retry_after >= 305, (
        f"expected >=305s for Retry-After: 300, got {wait_retry_after}"
    )

    assert parse_rate_limit(bare_429, min_wait=610, now=fixed_now) == 610
    assert parse_rate_limit(bare_429, min_wait=60, fallback_wait=610, now=fixed_now) == 610

    short_dt = fixed_now + datetime.timedelta(seconds=12)
    short_http = email.utils.format_datetime(short_dt, usegmt=True)
    short_429 = f"Please try again after {short_http}"
    assert parse_rate_limit(short_429, min_wait=60, now=fixed_now) == 60

    short_45_dt = fixed_now + datetime.timedelta(seconds=45)
    short_45_http = email.utils.format_datetime(short_45_dt, usegmt=True)
    short_45_429 = (
        "status 429 Too Many Requests: "
        f"Please try again after {short_45_http} or email help@crates.io."
    )
    assert parse_rate_limit(short_45_429, min_wait=60, fallback_wait=610, now=fixed_now) == 60

    past_dt = fixed_now - datetime.timedelta(seconds=45)
    past_http = email.utils.format_datetime(past_dt, usegmt=True)
    past_429 = f"HTTP/1.1 429 Too Many Requests\nPlease try again after {past_http}"
    assert parse_rate_limit(past_429, min_wait=60, now=fixed_now) == 60

    non_429 = "error[E0425]: cannot find value `x` at src/lib.rs:429:5\n"
    assert parse_rate_limit(non_429, min_wait=60, now=fixed_now) is None

    # 4. Exercise CLI paths with temp log files via main().
    with tempfile.TemporaryDirectory(prefix="vaeljs-preflight-selftest-") as tmp:
        log_ok = pathlib.Path(tmp) / "sibling.log"
        log_ok.write_text(ansi_missing, encoding="utf-8")
        assert main(["--classify", str(log_ok), "--package", "vaeljs-manifest", "--status", "101"]) == 0
        assert main(["--classify", str(log_ok), "--package", "vaeljs-manifest", "--status", "0"]) == 1

        log_rl = pathlib.Path(tmp) / "rate.log"
        log_rl.write_text(bare_429, encoding="utf-8")
        assert main(["--parse-rate-limit", str(log_rl), "--min-wait", "60"]) == 0
        assert main(["--parse-rate-limit", str(log_rl), "--min-wait", "610"]) == 0
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            assert main(["--parse-rate-limit", str(log_rl), "--min-wait", "60", "--fallback-wait", "610"]) == 0
        assert buf.getvalue().strip() == "610", f"expected CLI 610, got {buf.getvalue()!r}"
        assert main(["--parse-rate-limit", str(log_rl), "--min-wait", "60", "--fallback-wait", "0"]) == 1

        log_non_rl = pathlib.Path(tmp) / "compile.log"
        log_non_rl.write_text(non_429, encoding="utf-8")
        assert main(["--parse-rate-limit", str(log_non_rl), "--min-wait", "60"]) == 1

        log_transient = pathlib.Path(tmp) / "transient.log"
        log_transient.write_text(spurious_err, encoding="utf-8")
        t_buf = io.StringIO()
        with contextlib.redirect_stdout(t_buf):
            assert main(["--classify", str(log_transient), "--package", "vaeljs-manifest", "--status", "101"]) == 0
        assert t_buf.getvalue().strip().startswith("transient_network:"), (
            f"expected transient_network CLI output, got {t_buf.getvalue()!r}"
        )

    # 5. include_str!/include_bytes! must stay inside each publishing crate.
    assert_include_path_fixtures()
    include_errors = check_workspace_include_paths(real_root)
    assert not include_errors, f"real workspace include paths escaped: {include_errors}"
    builtins_errors = check_crate_include_paths(real_root / "vaeljs-builtins")
    assert not builtins_errors, (
        "vaeljs-builtins include paths must stay inside the crate "
        f"(src/chars/case_map_test.rs ../../data/unicode is in-crate): {builtins_errors}"
    )

    print(
        "package-preflight.py self-test: PASS "
        "(order + 17 classify + 14 rate-limit + include-path + CLI checks)"
    )
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Canonical publish order, preflight dry-run, and error classifier for vaeljs crates."
    )
    parser.add_argument("--list-packages", action="store_true", help="Print the 18 crates in topological order.")
    parser.add_argument("--check-order", action="store_true", help="Verify PACKAGES matches topological order.")
    parser.add_argument("--classify", metavar="FILE", type=pathlib.Path, help="Classify captured cargo publish log.")
    parser.add_argument("--package", help="Package name (required with --classify).")
    parser.add_argument("--status", type=int, help="Cargo exit status (required with --classify).")
    parser.add_argument("--parse-rate-limit", metavar="FILE", type=pathlib.Path, help="Parse rate limit wait seconds.")
    parser.add_argument("--min-wait", type=int, default=60, help="Minimum sleep seconds for rate limits (default: 60).")
    parser.add_argument(
        "--fallback-wait",
        type=int,
        default=None,
        help="Fallback sleep seconds for bare 429 without timestamp (default: --min-wait).",
    )
    parser.add_argument("--self-test", action="store_true", help="Run offline unit tests.")
    parser.add_argument(
        "--skip-dry-run",
        action="store_true",
        help="Run order and include-path checks, but skip cargo publish --dry-run.",
    )
    parser.add_argument("--root", type=pathlib.Path, default=None, help="Override repository root path.")
    args = parser.parse_args(argv)

    root = (args.root or repo_root_from_script()).resolve()

    if args.list_packages:
        for pkg in PACKAGES:
            print(pkg)
        return 0

    if args.self_test:
        return run_self_test(root)

    if args.check_order:
        errors = check_order(root)
        if errors:
            print("ERROR: topological order verification failed:", file=sys.stderr)
            for err in errors:
                print(f"  - {err}", file=sys.stderr)
            return 1
        print(f"package-order: OK ({len(PACKAGES)} crates in valid topological order)")
        return 0

    if args.classify is not None:
        if not args.package or args.status is None:
            parser.error("--classify requires --package and --status")
        raw = args.classify.read_text(encoding="utf-8", errors="replace")
        ver = load_workspace_version(root)
        ok, reason = classify_publish_failure(raw, args.package, args.status, ver)
        if ok:
            print(reason)
            return 0
        print(reason, file=sys.stderr)
        return 1

    if args.parse_rate_limit is not None:
        raw = args.parse_rate_limit.read_text(encoding="utf-8", errors="replace")
        try:
            wait_secs = parse_rate_limit(raw, min_wait=args.min_wait, fallback_wait=args.fallback_wait)
        except ValueError as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 1
        if wait_secs is None:
            return 1
        print(wait_secs)
        return 0

    return run_dry_run_preflight(root, skip_dry_run=args.skip_dry_run)


if __name__ == "__main__":
    sys.exit(main())
