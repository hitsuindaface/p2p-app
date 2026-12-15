#!/usr/bin/env bash
# Runs every fuzz target for the same number of seconds, one after another.
# A crash does not stop the others; the script exits 1 at the end if any target
# crashed. Crash inputs are in fuzz/artifacts/<target>/.
#
# Usage, from anywhere: bash fuzz/run.sh [seconds per target, default 120]
set -uo pipefail

cd "$(dirname "$0")"
seconds=${1:-120}
mkdir -p logs
failed=()
rows=()
for target in $(cargo +nightly fuzz list); do
    mkdir -p "corpus/$target"
    echo "== $target: $seconds s"
    # The first folder collects new inputs; the seeds folder is only read.
    cargo +nightly fuzz run "$target" "corpus/$target" "seeds/$target" -- \
        -max_total_time="$seconds" >"logs/$target.log" 2>&1
    status=$?
    runs=$(grep -oE '^Done [0-9]+ runs' "logs/$target.log" | grep -oE '[0-9]+' || true)
    if [ "$status" -eq 0 ]; then
        result="no crash"
    else
        result="CRASH (exit $status), see artifacts/$target/"
        failed+=("$target")
        tail -n 40 "logs/$target.log"
    fi
    echo "   $result, ${runs:-?} inputs"
    rows+=("| \`$target\` | $seconds | ${runs:-?} | $result |")
done

summary="## Fuzzing (T7): $([ ${#failed[@]} -eq 0 ] && echo PASS || echo FAIL)

| Target | Seconds | Inputs tried | Result |
| --- | ---: | ---: | --- |
$(printf '%s\n' "${rows[@]}")
"
echo "$summary"
echo "$summary" > logs/summary.md
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    echo "$summary" >>"$GITHUB_STEP_SUMMARY"
fi
[ ${#failed[@]} -eq 0 ]
