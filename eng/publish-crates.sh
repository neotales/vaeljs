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
WAIT_INDEX_LAG_EXPLICIT=0
MAX_ATTEMPTS=40
NEW_CRATE_BURST=5
NEW_CRATE_COOLDOWN=610
MAX_CRATES=0
FROM_CRATE=""

usage() {
  cat <<'EOF'
Usage: eng/publish-crates.sh [OPTIONS]

Publish all 18 vaeljs workspace crates to crates.io in canonical topological order.

Options:
  --dry-run                    Run `cargo publish --dry-run --locked` instead of publishing
  --wait-rate-limit <secs>     Minimum wait seconds on HTTP 429 / rate limit (default: 60)
  --wait-index-lag <secs>      Wait seconds when an earlier sibling is lagging crates.io index (default: 20)
  --max-attempts <n>           Maximum publish attempts per crate (default: 40)
  --new-crate-burst <n>        Brand-new crates allowed before cooldown (default: 5; 0 waits before first)
  --new-crate-cooldown <secs>  Cooldown seconds between brand-new crates after burst (default: 610; 0 disables)
  --max-crates <n>             Stop cleanly with exit 0 after publishing <n> crates in this run
  --from <crate>               Resume starting at <crate> in the topological order
  -h, --help                   Show this help message and exit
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

require_non_negative_int() {
  local flag="$1"
  local value="$2"
  if [[ ! "${value}" =~ ^(0|[1-9][0-9]*)$ ]]; then
    printf 'ERROR: %s requires a non-negative integer, got %q\n' "${flag}" "${value}" >&2
    exit 2
  fi
}

format_utc_iso() {
  local target_epoch="$1"
  python3 -c 'import datetime, sys; print(datetime.datetime.fromtimestamp(int(sys.argv[1]), tz=datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"))' "${target_epoch}"
}

sparse_index_prefix() {
  local name_lc
  name_lc=$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')
  case "${#name_lc}" in
    1) printf '1/' ;;
    2) printf '2/' ;;
    3) printf '3/%s/' "${name_lc:0:1}" ;;
    *) printf '%s/%s/' "${name_lc:0:2}" "${name_lc:2:2}" ;;
  esac
}

poll_sparse_index() {
  local crate_name="$1"
  local target_version="$2"
  local name_lc prefix url max_wait elapsed delay
  local -a delays=(2 2 3 5)
  local delay_idx=0

  name_lc=$(printf '%s' "${crate_name}" | tr '[:upper:]' '[:lower:]')
  prefix=$(sparse_index_prefix "${name_lc}")
  url="https://index.crates.io/${prefix}${name_lc}"

  max_wait="${WAIT_INDEX_LAG}"
  if [ "${WAIT_INDEX_LAG_EXPLICIT}" -eq 0 ] && [ "${max_wait}" -lt 60 ]; then
    max_wait=60
  fi

  elapsed=0
  while [ "${elapsed}" -lt "${max_wait}" ]; do
    if curl -fsSL --connect-timeout 10 --max-time 15 \
      -A 'neotales-release (https://github.com/vaelworks/vaeljs)' \
      "${url}" 2>/dev/null | grep -Fq "\"vers\":\"${target_version}\""; then
      printf '  sparse index ready: %s %s (%ss)\n' "${crate_name}" "${target_version}" "${elapsed}"
      return 0
    fi

    if [ "${delay_idx}" -lt "${#delays[@]}" ]; then
      delay="${delays[${delay_idx}]}"
      delay_idx=$((delay_idx + 1))
    else
      delay=5
    fi
    if [ $((elapsed + delay)) -gt "${max_wait}" ]; then
      delay=$((max_wait - elapsed))
    fi
    if [ "${delay}" -le 0 ]; then
      break
    fi
    sleep "${delay}"
    elapsed=$((elapsed + delay))
  done

  if curl -fsSL --connect-timeout 10 --max-time 15 \
    -A 'neotales-release (https://github.com/vaelworks/vaeljs)' \
    "${url}" 2>/dev/null | grep -Fq "\"vers\":\"${target_version}\""; then
    printf '  sparse index ready: %s %s (%ss)\n' "${crate_name}" "${target_version}" "${elapsed}"
    return 0
  fi

  printf '  sparse index still pending for %s %s after %ss; retrying publish\n' \
    "${crate_name}" "${target_version}" "${elapsed}"
  return 1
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
      WAIT_INDEX_LAG_EXPLICIT=1
      require_positive_int "--wait-index-lag" "${WAIT_INDEX_LAG}"
      shift 2
      ;;
    --max-attempts)
      [ "$#" -ge 2 ] || { printf 'ERROR: --max-attempts requires an argument\n' >&2; exit 2; }
      MAX_ATTEMPTS="$2"
      require_positive_int "--max-attempts" "${MAX_ATTEMPTS}"
      shift 2
      ;;
    --new-crate-burst)
      [ "$#" -ge 2 ] || { printf 'ERROR: --new-crate-burst requires an argument\n' >&2; exit 2; }
      NEW_CRATE_BURST="$2"
      require_non_negative_int "--new-crate-burst" "${NEW_CRATE_BURST}"
      shift 2
      ;;
    --new-crate-cooldown)
      [ "$#" -ge 2 ] || { printf 'ERROR: --new-crate-cooldown requires an argument\n' >&2; exit 2; }
      NEW_CRATE_COOLDOWN="$2"
      require_non_negative_int "--new-crate-cooldown" "${NEW_CRATE_COOLDOWN}"
      shift 2
      ;;
    --max-crates)
      [ "$#" -ge 2 ] || { printf 'ERROR: --max-crates requires an argument\n' >&2; exit 2; }
      MAX_CRATES="$2"
      require_positive_int "--max-crates" "${MAX_CRATES}"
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
api_resp_file=$(mktemp)
cleanup() {
  rm -f "${log_file:-}" "${api_resp_file:-}"
}
trap cleanup EXIT

skipping=0
if [ -n "${FROM_CRATE}" ]; then
  skipping=1
fi

total="${#packages[@]}"
idx=0
crates_published=0
new_crates_published=0
first_new_crate_epoch=0
last_new_crate_epoch=0
stopped_by_max_crates=0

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

  : > "${api_resp_file}"
  crate_http_code="000"
  crate_http_code=$(curl -sS -o "${api_resp_file}" -w '%{http_code}' \
    --connect-timeout 15 --max-time 30 \
    -A 'neotales-release (https://github.com/vaelworks/vaeljs)' \
    "https://crates.io/api/v1/crates/${package}" 2>/dev/null) || crate_http_code="000"

  is_new_crate=0
  if [ "${crate_http_code}" = "200" ]; then
    if python3 -c 'import json, sys; data = json.load(open(sys.argv[1], encoding="utf-8")); sys.exit(0 if any(v.get("num") == sys.argv[2] for v in data.get("versions", [])) else 1)' \
      "${api_resp_file}" "${version}" 2>/dev/null; then
      printf '[%2d/%2d] %s %s: already published on crates.io (HTTP 200), skipping\n' \
        "${idx}" "${total}" "${package}" "${version}"
      continue
    fi
  elif [ "${crate_http_code}" = "404" ]; then
    is_new_crate=1
  fi

  if [ "${DRY_RUN}" -eq 0 ] && [ "${is_new_crate}" -eq 1 ] && [ "${NEW_CRATE_COOLDOWN}" -gt 0 ]; then
    if [ "${new_crates_published}" -ge "${NEW_CRATE_BURST}" ]; then
      now_epoch=$(date -u +%s)
      if [ "${new_crates_published}" -eq "${NEW_CRATE_BURST}" ] && [ "${NEW_CRATE_BURST}" -gt 0 ] && [ "${first_new_crate_epoch}" -gt 0 ]; then
        ref_epoch="${first_new_crate_epoch}"
      elif [ "${last_new_crate_epoch}" -gt 0 ]; then
        ref_epoch="${last_new_crate_epoch}"
      else
        ref_epoch="${now_epoch}"
      fi
      target_epoch=$((ref_epoch + NEW_CRATE_COOLDOWN))
      sleep_secs=$((target_epoch - now_epoch))
      if [ "${sleep_secs}" -gt 0 ]; then
        resume_utc=$(format_utc_iso "${target_epoch}")
        burst_used="${new_crates_published}"
        if [ "${burst_used}" -gt "${NEW_CRATE_BURST}" ]; then
          burst_used="${NEW_CRATE_BURST}"
        fi
        printf '[%2d/%2d] %s: new-crate cooldown; sleeping %ss until %s (burst %d/%d used)\n' \
          "${idx}" "${total}" "${package}" "${sleep_secs}" "${resume_utc}" "${burst_used}" "${NEW_CRATE_BURST}"
        sleep "${sleep_secs}"
      fi
    fi
  fi

  cmd=(cargo publish -p "${package}" --locked)
  if [ "${DRY_RUN}" -eq 1 ]; then
    cmd+=(--dry-run)
  fi

  crate_published=0
  transient_retries=0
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
      crate_published=1
      if [ "${DRY_RUN}" -eq 0 ] && [ "${is_new_crate}" -eq 1 ]; then
        now_epoch=$(date -u +%s)
        new_crates_published=$((new_crates_published + 1))
        if [ "${first_new_crate_epoch}" -eq 0 ]; then
          first_new_crate_epoch="${now_epoch}"
        fi
        last_new_crate_epoch="${now_epoch}"
      fi
      break
    fi

    if grep -Eqi 'crate version .* is already uploaded|already exists on crates\.io index' "${log_file}"; then
      printf '[%2d/%2d] %s %s: already uploaded (idempotent skip)\n' "${idx}" "${total}" "${package}" "${version}"
      break
    fi

    rate_limit_floor="${WAIT_RATE_LIMIT}"
    if [ "${is_new_crate}" -eq 1 ] && [ "${NEW_CRATE_COOLDOWN}" -gt "${rate_limit_floor}" ]; then
      rate_limit_floor="${NEW_CRATE_COOLDOWN}"
    fi

    if wait_secs=$(python3 eng/package-preflight.py --parse-rate-limit "${log_file}" --min-wait "${WAIT_RATE_LIMIT}" --fallback-wait "${rate_limit_floor}" 2>/dev/null); then
      if [ "${attempt}" -ge "${MAX_ATTEMPTS}" ]; then
        printf 'ERROR: %s hit rate limit and exhausted max attempts (%d)\n' "${package}" "${MAX_ATTEMPTS}" >&2
        exit 1
      fi
      now_epoch=$(date -u +%s)
      resume_utc=$(format_utc_iso "$((now_epoch + wait_secs))")
      printf '[%2d/%2d] %s: rate limited; sleeping %ss until %s before retry (%d/%d)\n' \
        "${idx}" "${total}" "${package}" "${wait_secs}" "${resume_utc}" "${attempt}" "${MAX_ATTEMPTS}"
      sleep "${wait_secs}"
      attempt=$((attempt + 1))
      continue
    fi

    if lag_reason=$(python3 eng/package-preflight.py --classify "${log_file}" --package "${package}" --status "${status}" 2>/dev/null); then
      if [[ "${lag_reason}" == transient_network* ]]; then
        transient_retries=$((transient_retries + 1))
        if [ "${transient_retries}" -gt 3 ] || [ "${attempt}" -ge "${MAX_ATTEMPTS}" ]; then
          printf 'ERROR: %s failed with transient network error after %d retries (%s)\n' \
            "${package}" "$((transient_retries - 1))" "${lag_reason}" >&2
          exit 1
        fi
        printf '[%2d/%2d] %s: %s; sleeping 10s before transient retry (%d/3, attempt %d/%d)\n' \
          "${idx}" "${total}" "${package}" "${lag_reason}" "${transient_retries}" "${attempt}" "${MAX_ATTEMPTS}"
        sleep 10
        attempt=$((attempt + 1))
        continue
      fi
      if [ "${DRY_RUN}" -eq 1 ]; then
        printf '[%2d/%2d] %s %s: DRY-RUN OK (%s)\n' "${idx}" "${total}" "${package}" "${version}" "${lag_reason}"
        crate_published=1
        break
      fi
      if [ "${attempt}" -ge "${MAX_ATTEMPTS}" ]; then
        printf 'ERROR: %s blocked by index lag and exhausted max attempts (%d)\n' "${package}" "${MAX_ATTEMPTS}" >&2
        exit 1
      fi
      printf '[%2d/%2d] %s: %s; polling sparse index before retry (%d/%d)\n' \
        "${idx}" "${total}" "${package}" "${lag_reason}" "${attempt}" "${MAX_ATTEMPTS}"
      siblings_csv="${lag_reason##*: }"
      IFS=',' read -ra lagging_siblings <<<"${siblings_csv}"
      for raw_sib in "${lagging_siblings[@]}"; do
        sib="${raw_sib#"${raw_sib%%[![:space:]]*}"}"
        sib="${sib%"${sib##*[![:space:]]}"}"
        if [ -n "${sib}" ]; then
          poll_sparse_index "${sib}" "${version}" || true
        fi
      done
      attempt=$((attempt + 1))
      continue
    fi

    printf 'ERROR: %s publish failed (exit %d) with non-retryable error\n' "${package}" "${status}" >&2
    exit 1
  done

  if [ "${crate_published}" -eq 1 ]; then
    crates_published=$((crates_published + 1))
    if [ "${MAX_CRATES}" -gt 0 ] && [ "${crates_published}" -ge "${MAX_CRATES}" ]; then
      stopped_by_max_crates=1
      break
    fi
  fi
done

if [ "${stopped_by_max_crates}" -eq 1 ]; then
  printf 'publish-crates: stopped cleanly after %d crate(s) (--max-crates %d)\n' "${crates_published}" "${MAX_CRATES}"
else
  printf 'publish-crates: completed (%d crates)\n' "${total}"
fi
