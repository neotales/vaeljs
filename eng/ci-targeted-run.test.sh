#!/usr/bin/env bash
set -euo pipefail
export INPUT_SUITE=lite INPUT_FEATURES=default INPUT_PACKAGE=vaeljs-lite-core INPUT_TEST_TARGET='' INPUT_TEST_FILTER='' INPUT_NO_FAIL_FAST=true INPUT_RUN_SHARED_JS=false
script=eng/ci-targeted-run.sh
out=$("$BASH" "$script" --dry-run)
[[ $out == *'cargo nextest run --locked -p vaeljs-lite-core --no-fail-fast --retries 0'* ]]
out=$(INPUT_PACKAGE=vaeljs-std,vaeljs-node-core INPUT_TEST_TARGET=virtual_fs INPUT_TEST_FILTER=abc::def "$BASH" "$script" --dry-run)
[[ $out == *'cargo test --locked -p vaeljs-std --no-fail-fast --test virtual_fs -- abc::def'* && $out == *'cargo test --locked -p vaeljs-node-core'* ]]
out=$(INPUT_SUITE=v8 INPUT_FEATURES=virtual-fs INPUT_NO_FAIL_FAST=false "$BASH" "$script" --dry-run)
[[ $out == *'--features virtual-fs --retries 1'* ]]
out=$(INPUT_CARGO_BIN=mbx "$BASH" "$script" --dry-run)
[[ $out == *'mbx nextest run --locked -p vaeljs-lite-core --no-fail-fast --retries 0'* ]]
out=$(INPUT_SUITE=node-compat INPUT_RUN_SHARED_JS=true "$BASH" "$script" --dry-run)
[[ $out == *'NODE_COMPAT_VERIFY_LOCK=1 NODE_COMPAT_STRICT_SKIPS=1'* && $out == *'wpt_url.test.js'* ]]
# Literal command substitutions exercise injection rejection.
# shellcheck disable=SC2016
# Leading-hyphen TEST_FILTER values must be rejected (option injection).
for assignment in 'INPUT_PACKAGE=vaeljs;id' 'INPUT_PACKAGE=vaeljs,' 'INPUT_SUITE=$(id)' 'INPUT_TEST_TARGET=x;id' 'INPUT_TEST_FILTER=$(id)' 'INPUT_TEST_FILTER=--version' 'INPUT_TEST_FILTER=-x' 'INPUT_FEATURES=bad' 'INPUT_NO_FAIL_FAST=yes' 'INPUT_RUN_SHARED_JS=yes' 'INPUT_CARGO_BIN=$(id)'; do
  if env "$assignment" "$BASH" "$script" --dry-run >/dev/null 2>&1; then echo "Accepted invalid $assignment" >&2; exit 1; fi
done
echo 'ci-targeted dry-run tests passed'
