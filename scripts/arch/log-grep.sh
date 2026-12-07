#!/usr/bin/env bash
# log-grep.sh — the S6 proof: no PII or secret shapes in the container's own log stream.
#
#   scripts/arch/log-grep.sh                      # default container, 72h window
#   scripts/arch/log-grep.sh coreswiftcrm 24h
#   scripts/arch/log-grep.sh --from-start         # since this container started (deploy proof)
#
# Exit 0 = zero hits, 1 = hits (each is printed with a count and one example line), 2 = cannot run.
#
# The window matters and is printed. A 72h window measures the running binary; `--from-start`
# measures ONE deploy, which is how a change to the redactor is judged before 72h have passed.
set -uo pipefail

CONTAINER="${1:-coreswiftcrm}"
case "${1:-}" in --from-start) CONTAINER="${2:-coreswiftcrm}" ; shift ;; esac
WINDOW="${2:-72h}"
if [ "${1:-}" = "--from-start" ]; then WINDOW="container-start"; fi

command -v docker >/dev/null 2>&1 || { echo "log-grep: docker not available" >&2; exit 2; }
docker inspect "$CONTAINER" >/dev/null 2>&1 || { echo "log-grep: no container named $CONTAINER" >&2; exit 2; }

tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT
if [ "$WINDOW" = "container-start" ]; then
  docker logs "$CONTAINER" > "$tmp" 2>&1
else
  docker logs --since "$WINDOW" "$CONTAINER" > "$tmp" 2>&1
fi

# Each class is what rule S6 forbids. The shapes are the ones the redactor rewrites, so this
# script and observability::redact cannot drift apart silently: a new class is added in both.
declare -a CLASSES=(
  "email|[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\\.[A-Za-z]{2,}"
  "bearer|Bearer[[:space:]]+[A-Za-z0-9._-]{6,}"
  "provider-key|\\b(sk|pk|rk|whsec)_[A-Za-z0-9_-]{6,}"
  "jwt|eyJ[A-Za-z0-9_-]{8,}\\.[A-Za-z0-9_-]{8,}\\.[A-Za-z0-9_-]{4,}"
  "secret-param|(token|access_token|invite_token|api_key|password|signature)=[^&[:space:]]+"
  "phone|(\\+[0-9]{7,15})|(\\([0-9]{3}\\)[[:space:]]*[0-9]{3}[-.][0-9]{4})|(\\b[0-9]{3}[-.][0-9]{3}[-.][0-9]{4}\\b)"
)

hits=0
echo "log-grep: container=$CONTAINER window=$WINDOW lines=$(wc -l < "$tmp")"
for entry in "${CLASSES[@]}"; do
  name="${entry%%|*}"
  rx="${entry#*|}"
  n="$(grep -cE "$rx" "$tmp" || true)"
  if [ "${n:-0}" -gt 0 ]; then
    hits=$((hits + n))
    printf '  HIT %-14s %s line(s)\n' "$name" "$n"
    grep -E "$rx" "$tmp" | head -2 | cut -c1-200 | sed 's/^/      /'
  fi
done

if [ "$hits" -gt 0 ]; then
  echo "log-grep: FAIL ($hits hit(s))"
  exit 1
fi
echo "log-grep: PASS (0 hits)"
exit 0
