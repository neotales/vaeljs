#!/usr/bin/env bash
# Prune stale `v8` build/fingerprint artifacts when the static archive in
# `gn_out/obj/` (`librusty_v8.a` on Unix, `rusty_v8.lib` on Windows) was
# stripped from a restored Cargo target cache (e.g. by `Swatinem/rust-cache`).
#
# Supports both Cargo 1.100+ unit build-dir layout (`<profile>/build/v8/<hash>/`
# with `<profile>/build/gn_out/obj/`) and legacy Cargo layout
# (`<profile>/.fingerprint/v8-*`, `<profile>/build/v8-*`, and
# `<profile>/[build/]gn_out/obj/`), including `--target <triple>` and
# `target/package/*/target/` sub-trees.

set -euo pipefail
shopt -s nullglob

target_root="${CARGO_TARGET_DIR:-target}"
[ -d "${target_root}" ] || exit 0

has_static_archive() {
  local obj_dir="$1"
  [ -s "${obj_dir}/librusty_v8.a" ] || [ -s "${obj_dir}/rusty_v8.lib" ]
}

prune_profile_dir() {
  local profile_dir="$1"
  local has_new_v8=0
  local has_legacy_v8=0
  local has_gn_out=0
  local legacy_matches=()

  [ -d "${profile_dir}" ] || return 0

  if [ -d "${profile_dir}/build/v8" ]; then
    has_new_v8=1
  fi

  legacy_matches=("${profile_dir}"/.fingerprint/v8-* "${profile_dir}"/build/v8-*)
  if [ "${#legacy_matches[@]}" -gt 0 ]; then
    has_legacy_v8=1
  fi

  if [ -d "${profile_dir}/build/gn_out" ] || [ -d "${profile_dir}/gn_out" ]; then
    has_gn_out=1
  fi

  if [ "${has_new_v8}" -eq 0 ] && [ "${has_legacy_v8}" -eq 0 ] && [ "${has_gn_out}" -eq 0 ]; then
    return 0
  fi

  if [ "${has_new_v8}" -eq 1 ]; then
    if has_static_archive "${profile_dir}/build/gn_out/obj"; then
      return 0
    fi
  elif [ "${has_legacy_v8}" -eq 1 ]; then
    if has_static_archive "${profile_dir}/gn_out/obj" || has_static_archive "${profile_dir}/build/gn_out/obj"; then
      return 0
    fi
  else
    if has_static_archive "${profile_dir}/build/gn_out/obj" || has_static_archive "${profile_dir}/gn_out/obj"; then
      return 0
    fi
  fi

  rm -rf \
    "${profile_dir}/build/v8" \
    "${profile_dir}"/build/v8-* \
    "${profile_dir}"/.fingerprint/v8-* \
    "${profile_dir}/build/gn_out" \
    "${profile_dir}/gn_out" \
    "${profile_dir}/build/v8.fslock"
  printf 'Pruned stale v8 build cache in %s (missing gn_out static archive)\n' "${profile_dir}"
}

scan_target_dir() {
  local root="$1"
  local entry=""
  local sub=""
  local base=""

  [ -d "${root}" ] || return 0

  for entry in "${root}"/*; do
    [ -d "${entry}" ] || continue
    base=$(basename -- "${entry}")
    case "${base}" in
      doc|package|size|tmp)
        continue
        ;;
    esac

    if [ -d "${entry}/build" ] || [ -d "${entry}/.fingerprint" ] || [ -d "${entry}/gn_out" ]; then
      prune_profile_dir "${entry}"
    else
      for sub in "${entry}"/*; do
        [ -d "${sub}" ] || continue
        prune_profile_dir "${sub}"
      done
    fi
  done
}

scan_target_dir "${target_root}"
for pkg_target in "${target_root}"/package/*/target; do
  scan_target_dir "${pkg_target}"
done
