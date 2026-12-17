#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C
[[ $# -eq 0 || ( $# -eq 1 && $1 == --dry-run ) ]] || { echo 'Usage: ci-targeted-run.sh [--dry-run]' >&2; exit 2; }
dry=false; [[ ${1-} != --dry-run ]] || dry=true
fail() { echo "Invalid input: $1" >&2; exit 2; }
suite=${INPUT_SUITE-}; features=${INPUT_FEATURES-}; package=${INPUT_PACKAGE-}
target=${INPUT_TEST_TARGET-}; filter=${INPUT_TEST_FILTER-}
no_fail_fast=${INPUT_NO_FAIL_FAST-}; shared_js=${INPUT_RUN_SHARED_JS-}
# CI sets INPUT_CARGO_BIN=mbx after mr-boxington-action (no cargo shim is
# installed); local/dry runs default to plain cargo. Allowlisted, never eval'd.
cargo_bin=${INPUT_CARGO_BIN:-cargo}
case "$suite" in lite|v8|shared|node-compat) ;; *) fail suite;; esac
case "$features" in default|no-default-features|node-compat-only|all-features|virtual-fs) ;; *) fail features;; esac
[[ -z $package || $package =~ ^vaeljs(-[a-z0-9]+)*(,vaeljs(-[a-z0-9]+)*)*$ ]] || fail package
[[ -z $target || $target =~ ^[a-z0-9_]+$ ]] || fail test_target
# A filter is a bare test-name substring, never an option: reject a leading
# '-' (e.g. --version/-x) before it can be parsed as a flag by cargo/nextest.
case "$filter" in -*) fail test_filter ;; esac
[[ -z $filter || $filter =~ ^[A-Za-z0-9_:.-]+$ ]] || fail test_filter
case "$no_fail_fast" in true|false) ;; *) fail no_fail_fast;; esac
case "$shared_js" in true|false) ;; *) fail run_shared_js;; esac
case "$cargo_bin" in cargo|mbx) ;; *) fail cargo_bin;; esac
run() {
  printf '+'; printf ' %q' "$@"; printf '\n'
  if [[ $dry == false ]]; then "$@"; fi
}
# node-compat is a dedicated harness, not a Cargo test selection.
if [[ $suite == node-compat ]]; then
  [[ -z $target && -z $filter && $features == default ]] || fail 'node-compat does not accept test target, filter or features'
  run "$cargo_bin" build --locked -p vaeljs --bin vjs -p vaeljs-lite --bin vjs-lite
  run env NODE_COMPAT_VERIFY_LOCK=1 NODE_COMPAT_STRICT_SKIPS=1 VJS_BIN=./target/debug/vjs VJS_LITE_BIN=./target/debug/vjs-lite ./target/debug/vjs tests/node_compat/run.mjs
else
  status=0
  if [[ -z $package ]]; then
    case "$suite" in lite) package=vaeljs-lite-core,vaeljs-lite;; v8) package=vaeljs-core,vaeljs;; shared) package=vaeljs-builtins,vaeljs-std,vaeljs-node-core;; esac
  fi
  IFS=, read -r -a packages <<< "$package"
  feature_args=()
  case "$features" in
    no-default-features) feature_args+=(--no-default-features);;
    node-compat-only) feature_args+=(--no-default-features --features node-compat);;
    all-features) feature_args+=(--all-features);;
    virtual-fs) feature_args+=(--features virtual-fs);;
  esac
  # Separate harness=false crates from nextest, even in mixed selections.
  for pkg in "${packages[@]}"; do
    if [[ $pkg == vaeljs-std || $pkg == vaeljs-node-core ]]; then
      cmd=("$cargo_bin" test --locked -p "$pkg" ${feature_args[@]+"${feature_args[@]}"})
      [[ $no_fail_fast == false ]] || cmd+=(--no-fail-fast)
    else
      cmd=("$cargo_bin" nextest run --locked -p "$pkg" ${feature_args[@]+"${feature_args[@]}"})
      if [[ $no_fail_fast == true ]]; then cmd+=(--no-fail-fast --retries 0); else cmd+=(--retries 1); fi
    fi
    [[ -z $target ]] || cmd+=(--test "$target")
    # cargo test: '--' terminates options so the filter reaches libtest as a
    # positional pattern. nextest: the leading-'-' rejection above makes the
    # bare positional filter unambiguously a test-name pattern (nextest's own
    # filters are -E/positional expressions before '--', and everything after
    # '--' would be passed through to the test binaries instead).
    if [[ -n $filter ]]; then
      if [[ $pkg == vaeljs-std || $pkg == vaeljs-node-core ]]; then
        cmd+=(-- "$filter")
      else
        cmd+=("$filter")
      fi
    fi
    if ! run "${cmd[@]}"; then
      status=1
      [[ $no_fail_fast == true ]] || exit "$status"
    fi
  done
  [[ $status == 0 ]] || exit "$status"
fi
if [[ $shared_js == true ]]; then
  if [[ $suite == v8 || $suite == node-compat ]]; then pkg=vaeljs; bin=vjs; else pkg=vaeljs-lite; bin=vjs-lite; fi
  run "$cargo_bin" build --locked -p "$pkg" --bin "$bin"
  shopt -s nullglob
  set -- tests/js/shared/*.test.js tests/js/shared/*.test.ts
  (($#)) || { echo 'No shared JS tests found' >&2; exit 1; }
  run "./target/debug/$bin" test "$@" tests/node_compat/wpt_url.test.js
fi
