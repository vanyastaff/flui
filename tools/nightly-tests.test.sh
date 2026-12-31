#!/usr/bin/env bash
# The cases of tools/nightly-tests.sh, run by CI's `checks` job with a `gh` of its own: which line of
# a job's log says that a named test ran, and which that it did not.
set -uo pipefail

nightly_tests="$(cd "$(dirname "$0")" && pwd)/nightly-tests.sh"
tmp=$(mktemp -d) || exit 1
[ -n "$tmp" ] && [ -d "$tmp" ] || exit 1
trap 'rm -rf "$tmp"' EXIT
failed=0

# Run 1 is the night; 2 is a run of ci.yml without `test` jobs and 3 the full lane before it.
cat > "$tmp/gh" <<'GH'
#!/usr/bin/env bash
case $2 in
  */runs/1/jobs*) echo "10 $NIGHT_JOB" ;;
  */runs/2/jobs*) ;;
  */runs/3/jobs*) echo '30 test (native)' ;;
  */workflows/ci.yml/runs*) printf '2\n3\n' ;;
  */jobs/10/logs) printf '%b' "$NIGHT_LOG" ;;
  */jobs/30/logs) printf '%b' "$LANE_LOG" ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
GH
chmod +x "$tmp/gh"

# expect <case> <output> <job> <the cell's host> <its test> <night's log> [<full lane's log>]
expect() {
  local got
  printf 'nightly = { %s = "%s" }\n' "$4" "$5" > "$tmp/table"
  got=$(PATH="$tmp:$PATH" GITHUB_REPOSITORY=o/r FLUI_PARITY_TABLE=$tmp/table \
    NIGHT_JOB=$3 NIGHT_LOG=$6 LANE_LOG=${7-} "$nightly_tests" 1 2>&1)
  if [ "$got" != "$2" ]; then
    printf '::error file=tools/nightly-tests.test.sh::%s: expected [%s], got [%s]\n' "$1" "$2" "$got"
    failed=1
  fi
}

mac='macos-latest (flui-native)' x11='Linux X11 (scenarios)' way='Wayland on sway (cases)'
at='2026-12-31T02:02:44.0Z '
start="$at    Starting 2 tests across 1 binary\n"
# pass <binary> <test>
pass() { printf '%s' "$at        PASS [   0.0s] (1/2) $1 $2\n"; }

expect "a test that passed" "" "$mac" macos a::one "$start$(pass flui-native m::a::one)"
expect "the colours and the line end of a runner" "" "$mac" macos a::one \
  "$at\033[32;1m        PASS\033[0m [   0.0s] (   1/2) \033[35;1mflui-native\033[0m \033[36ma\033[0m\033[36m::\033[0m\033[34;1m""one\033[0m\r\n"
expect "a test nothing ran" "macos: a::one" "$mac" macos a::one "$start$(pass flui-native a::two)"
expect "a test that failed" "macos: a::one" "$mac" macos a::one "$start$at        FAIL [   0.0s] (1/2) flui-native a::one\n"
expect "a test of a longer name" "macos: one" "$mac" macos one "$start$(pass flui-native a::not_one)"
expect "a test of another module" "macos: a::one" "$mac" macos a::one "$start$(pass flui-native b::one)"
expect "a test that passed on another host" "macos: a::one" "$x11" macos a::one "$start$(pass flui-native a::one)"
expect "a test that skipped itself" "macos: one" "$mac" macos one \
  "$start${at}skipping one: set FLUI_CLI_LIVE_DEVICE\n$(pass flui-cli::cli_it a::one)"
expect "a skip a step after says otherwise" "" "$way" wayland one \
  "$start$(pass flui-native a::one)$at    one: skipped, the compositor lacks it\n$start$(pass flui-native a::one)"
expect "a skip under each step" "wayland: one" "$way" wayland one \
  "$start$(pass flui-native a::one)$at    one: skipped, a\n$start$(pass flui-native a::one)$at    one: skipped, a\n"
expect "a harness that prints the case alone" "" "$x11" x11 x11_input::cases::one "$start$(pass flui-native::x11_window one)"
expect "a harness of another host" "x11: x11_input::one" "$x11" x11 x11_input::one "$start$(pass flui-native::wayland_input one)"
expect "a case of the DOM suite" "" "Web in chrome (DOM suite)" web web_browser::page::one "${at}test page::one ... ok\n"
expect "a test the full lane holds" "" "$x11" x11 one "$start" "$start$(pass flui-native a::one)"
expect "a live test the full lane skips without a word" "x11: a::one" "$x11" x11 a::one "$start" "$start$(pass flui-cli::cli_it a::one)"
expect "the full lane is Linux" "macos: one" "$mac" macos one "$start" "$start$(pass flui-native a::one)"

exit "$failed"
