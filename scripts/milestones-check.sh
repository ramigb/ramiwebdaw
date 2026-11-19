#!/usr/bin/env bash
# Check the done-when tests for all milestones, or one selected milestone.
set -uo pipefail

cd "$(dirname "$0")/.."

valid_ids="M0 M1 M2 M3 M4 M5 M6 M7 M8 M9 M10 M11 M12 M13 M14 M15 M16"
all_milestones=(
    M0 M1 M2 M3 M4 M5 M6 M7 M8 M9 M10 M11 M12 M13 M14 M15 M16
)

if [ "$#" -eq 0 ]; then
    selected_milestones=("${all_milestones[@]}")
elif [ "$#" -eq 1 ]; then
    case " $valid_ids " in
        *" $1 "*) selected_milestones=("$1") ;;
        *)
            echo "Invalid milestone '$1'. Valid ids: $valid_ids" >&2
            exit 2
            ;;
    esac
else
    echo "Usage: milestones-check.sh [M0..M16]" >&2
    echo "Valid ids: $valid_ids" >&2
    exit 2
fi

# M0
check_M0() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi

    local status=0

    echo "== M0 property tests (undo, save/load, peers, fork/merge, garbage ops) =="
    cargo test -p rdaw-core --test properties || status=1

    echo "== M0 MCP stdio smoke =="
    cargo test -p rdaw-headless --test transports mcp_stdio_smoke || status=1

    echo "== M0 Playwright tempo story =="
    (cd ui && npm run e2e -- --grep "tempo 120") || status=1

    return "$status"
}

# M1
check_M1() {
    echo "M1: not built yet"
    return 1
}

# M2
check_M2() {
    echo "M2: not built yet"
    return 1
}

# M3
check_M3() {
    echo "M3: not built yet"
    return 1
}

# M4
check_M4() {
    echo "M4: not built yet"
    return 1
}

# M5
check_M5() {
    echo "M5: not built yet"
    return 1
}

# M6
check_M6() {
    echo "M6: not built yet"
    return 1
}

# M7
check_M7() {
    echo "M7: not built yet"
    return 1
}

# M8
check_M8() {
    echo "M8: not built yet"
    return 1
}

# M9
check_M9() {
    echo "M9: not built yet"
    return 1
}

# M10
check_M10() {
    echo "M10: not built yet"
    return 1
}

# M11
check_M11() {
    echo "M11: not built yet"
    return 1
}

# M12
check_M12() {
    echo "M12: not built yet"
    return 1
}

# M13
check_M13() {
    echo "M13: not built yet"
    return 1
}

# M14
check_M14() {
    echo "M14: not built yet"
    return 1
}

# M15
check_M15() {
    echo "M15: not built yet"
    return 1
}

# M16
check_M16() {
    echo "M16: not built yet"
    return 1
}

results=()
overall_status=0
for milestone in "${selected_milestones[@]}"; do
    if "check_$milestone"; then
        results+=("$milestone PASS")
    else
        results+=("$milestone FAIL")
        overall_status=1
    fi
done

printf '%s\n' "${results[@]}"
exit "$overall_status"
