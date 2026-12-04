#!/usr/bin/env bash
# Idempotent, rate-limit-resilient crates.io publish script for vaeljs.
#
# Supports both:
#   - Manual initial upload with CARGO_REGISTRY_TOKEN exported in the environment
#     (never passed as a CLI argument, never printed or logged).
#   - Automated Trusted Publishing (OIDC) in GitHub Actions via
#     .github/workflows/publish-crates.yml.

set -euo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd -- "${SCRIPT_DIR}/.." && pwd)

DRY_RUN=0
WAIT_RATE_LIMIT=60
WAIT_INDEX_LAG=20
MAX_ATTEMPTS=40
FROM_CRATE=""

usage() {
  cat <<'EOF'
Usage: eng/publish-crates.sh [OPTIONS]

Publish all 15 vaeljs workspace crates to crates.io in canonical topological order.

Options:
  --dry-run                  Run `cargo publish --dry-run --locked` instead of publishing
  --wait-rate-limit <secs>   Minimum wait seconds on HTTP 429 / rate limit (default: 60)
  --wait-index-lag <secs>    Wait seconds when an earlier sibling is lagging crates.io index (default: 20)
  --max-attempts <n>         Maximum publish attempts per crate (default: 40)
  --from <crate>             Resume starting at <crate> in the topological order
  -h, --help                 Show this help message and exit
EOF
}

require_positive_int() {
  local flag="$1"
  local value="$2"
  if [[ ! "${value}" =~ ^[1-9][0-9]*$ ]]; then
    printf 'ERROR: %s requires a positive integer, got %q\n' "${flag}" "${value}" >&2
    exit 2
  fi
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --wait-rate-limit)
      [ "$#" -ge 2 ] || { printf 'ERROR: --wait-rate-limit requires an argument\n' >&2; exit 2; }
      WAIT_RATE_LIMIT="$2"
      require_positive_int "--wait-rate-limit" "${WAIT_RATE_LIMIT}"
      shift 2
      ;;
    --wait-index-lag)
      [ "$#" -ge 2 ] || { printf 'ERROR: --wait-index-lag requires an argument\n' >&2; exit 2; }
      WAIT_INDEX_LAG="$2"
      require_positive_int "--wait-index-lag" "${WAIT_INDEX_LAG}"
      shift 2
      ;;
    --max-attempts)
      [ "$#" -ge 2 ] || { printf 'ERROR: --max-attempts requires an argument\n' >&2; exit 2; }
      MAX_ATTEMPTS="$2"
      require_positive_int "--max-attempts" "${MAX_ATTEMPTS}"
      shift 2
      ;;
    --from)
      [ "$#" -ge 2 ] || { printf 'ERROR: --from requires an argument\n' >&2; exit 2; }
      FROM_CRATE="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      printf 'ERROR: unknown option: %s\n' "$1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

cd "${ROOT}"

if [ -z "${RUSTY_V8_ARCHIVE:-}" ] && [ -f "${ROOT}/target/librusty_v8_cache.a" ]; then
  export RUSTY_V8_ARCHIVE="${ROOT}/target/librusty_v8_cache.a"
fi

if [ "${DRY_RUN}" -eq 0 ] && [ -z "${CARGO_REGISTRY_TOKEN:-}" ]; then
  printf 'WARNING: CARGO_REGISTRY_TOKEN is not set; relying on existing Cargo credentials\n' >&2
fi

printf 'Verifying workspace version consistency...\n'
python3 eng/version-consistency.py --verify

printf 'Verifying topological publish order...\n'
python3 eng/package-preflight.py --check-order

mapfile -t packages < <(python3 eng/package-preflight.py --list-packages)
if [ "${#packages[@]}" -eq 0 ]; then
  printf 'ERROR: package list is empty\n' >&2
  exit 1
fi

if [ -n "${FROM_CRATE}" ]; then
  found_from=0
  for pkg in "${packages[@]}"; do
    if [ "${pkg}" = "${FROM_CRATE}" ]; then
      found_from=1
      break
    fi
  done
  if [ "${found_from}" -ne 1 ]; then
    printf 'ERROR: --from crate %q is not in the canonical package list\n' "${FROM_CRATE}" >&2
    exit 2
  fi
fi

version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')

log_file=$(mktemp)
cleanup() {
  rm -f "${log_file:-}"
}
trap cleanup EXIT

skipping=0
if [ -n "${FROM_CRATE}" ]; then
  skipping=1
fi

total="${#packages[@]}"
idx=0

for package in "${packages[@]}"; do
  idx=$((idx + 1))

  if [ "${skipping}" -eq 1 ]; then
    if [ "${package}" = "${FROM_CRATE}" ]; then
      skipping=0
    else
      printf '[%2d/%2d] %s: skipped (before --from %s)\n' "${idx}" "${total}" "${package}" "${FROM_CRATE}"
      continue
    fi
  fi

  http_code="000"
  http_code=$(curl -sS -o /dev/null -w '%{http_code}' \
    --connect-timeout 15 --max-time 30 \
    -A 'neotales-release (https://github.com/neotales/vaeljs)' \
    "https://crates.io/api/v1/crates/${package}/${version}" 2>/dev/null) || http_code="000"

  if [ "${http_code}" = "200" ]; then
    printf '[%2d/%2d] %s %s: already published on crates.io (HTTP 200), skipping\n' \
      "${idx}" "${total}" "${package}" "${version}"
    continue
  fi

  cmd=(cargo publish -p "${package}" --locked)
  if [ "${DRY_RUN}" -eq 1 ]; then
    cmd+=(--dry-run)
  fi

  attempt=1
  while [ "${attempt}" -le "${MAX_ATTEMPTS}" ]; do
    printf '[%2d/%2d] %s %s: running %s (attempt %d/%d)\n' \
      "${idx}" "${total}" "${package}" "${version}" "${cmd[*]}" "${attempt}" "${MAX_ATTEMPTS}"

    : > "${log_file}"
    set +e
    "${cmd[@]}" 2>&1 | tee "${log_file}"
    status=${PIPESTATUS[0]}
    set -e

    if [ "${status}" -eq 0 ]; then
      printf '[%2d/%2d] %s %s: OK\n' "${idx}" "${total}" "${package}" "${version}"
      break
    fi

    if grep -qi 'already uploaded' "${log_file}"; then
      printf '[%2d/%2d] %s %s: already uploaded (idempotent skip)\n' "${idx}" "${total}" "${package}" "${version}"
      break
    fi

    if wait_secs=$(python3 eng/package-preflight.py --parse-rate-limit "${log_file}" --min-wait "${WAIT_RATE_LIMIT}" 2>/dev/null); then
      if [ "${attempt}" -ge "${MAX_ATTEMPTS}" ]; then
        printf 'ERROR: %s hit rate limit and exhausted max attempts (%d)\n' "${package}" "${MAX_ATTEMPTS}" >&2
        exit 1
      fi
      printf '[%2d/%2d] %s: rate limited; sleeping %ss before retry (%d/%d)\n' \
        "${idx}" "${total}" "${package}" "${wait_secs}" "${attempt}" "${MAX_ATTEMPTS}"
      sleep "${wait_secs}"
      attempt=$((attempt + 1))
      continue
    fi

    if lag_reason=$(python3 eng/package-preflight.py --classify "${log_file}" --package "${package}" --status "${status}" 2>/dev/null); then
      if [ "${DRY_RUN}" -eq 1 ]; then
        printf '[%2d/%2d] %s %s: DRY-RUN OK (%s)\n' "${idx}" "${total}" "${package}" "${version}" "${lag_reason}"
        break
      fi
      if [ "${attempt}" -ge "${MAX_ATTEMPTS}" ]; then
        printf 'ERROR: %s blocked by index lag and exhausted max attempts (%d)\n' "${package}" "${MAX_ATTEMPTS}" >&2
        exit 1
      fi
      printf '[%2d/%2d] %s: %s; sleeping %ss before retry (%d/%d)\n' \
        "${idx}" "${total}" "${package}" "${lag_reason}" "${WAIT_INDEX_LAG}" "${attempt}" "${MAX_ATTEMPTS}"
      sleep "${WAIT_INDEX_LAG}"
      attempt=$((attempt + 1))
      continue
    fi

    printf 'ERROR: %s publish failed (exit %d) with non-retryable error\n' "${package}" "${status}" >&2
    exit 1
  done
done

printf 'publish-crates: completed (%d crates)\n' "${total}"
