#!/usr/bin/env bash
set -u
tmp=$(mktemp -d) || exit 1
trap 'rm -rf -- "$tmp"' EXIT
out="$tmp/out" pathfile="$tmp/github-path"
fail() { printf 'FAIL: %s\n' "$1" >&2; if [ -f "$out" ]; then cat -- "$out" >&2; fi; exit 1; }
mkdir -p -- "$tmp/home" "$tmp/cache" || fail "could not create temporary directories"
printf 'corrupt codex archive\n' > "$tmp/codex.tar.gz" || fail "could not create corrupt codex.tar.gz"
export PATH="$(rustc --print sysroot)/bin:$PATH"
LC_ALL=C HOME="$tmp/home" XDG_CACHE_HOME="$tmp/cache" TMPDIR="$tmp" \
  RUNNER_TEMP="$tmp" GEX_CI_ARCHIVES="$tmp" GITHUB_PATH="$pathfile" \
  timeout 60 bash scripts/prepare-paired-ci >"$out" 2>&1
rc=$?
[ "$rc" -ne 0 ] || fail "expected nonzero exit from prepare-paired-ci, got $rc"
grep -Fqx -- 'codex.tar.gz: FAILED' "$out" || fail "missing literal line 'codex.tar.gz: FAILED' (rc=$rc)"
[ ! -e "$pathfile" ] || fail "GITHUB_PATH file must not exist: $pathfile (rc=$rc)"
exit 0
