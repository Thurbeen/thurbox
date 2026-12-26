#!/usr/bin/env bash
set -uo pipefail

SCENES="${SHOWCASE_SCENES:?SHOWCASE_SCENES names the directory of scene scripts}"
TASK="${FLEET_TASK:-demo}"
SCENE="$SCENES/${TASK#tbx-sandbox-}.scene"
[ -f "$SCENE" ] || SCENE="$SCENES/$TASK.scene"
[ -f "$SCENE" ] || SCENE="$SCENES/default.scene"

dim=$'\e[2m' bold=$'\e[1m' cyan=$'\e[36m' green=$'\e[32m' yellow=$'\e[33m' magenta=$'\e[35m' off=$'\e[0m'

signal() {
    local state="$1" prompt="${2:-}"
    [ -n "${FLEET_SIGNAL_FILE:-}" ] || return 0
    python3 -c 'import json,sys; print(json.dumps({"prompt": sys.argv[1], "session_id": sys.argv[2]} if sys.argv[1] else {"session_id": sys.argv[2]}))' \
        "$prompt" "$TASK" | fleet signal "$state" >/dev/null 2>&1 || true
}

stream() {
    local s="$1" k
    for ((k = 0; k < ${#s}; k++)); do
        printf '%s' "${s:k:1}"
        sleep 0.012
    done
    printf '\n'
}

prompt_line() { printf '\n%s❯%s ' "$magenta" "$off"; }

read_input() {
    local line
    IFS= read -r line < /dev/tty || line=""
    line="${line//$'\e[200~'/}"
    line="${line//$'\e[201~'/}"
    printf '%s' "$line"
}

task_field() {
    fleet get task "$TASK" 2>/dev/null \
        | python3 -c 'import functools,json,sys; print(functools.reduce(lambda v, k: v[k], sys.argv[1].split("."), json.load(sys.stdin)))' "$1" 2>/dev/null
}
generation() { task_field status.brief.generation; }

spawn_child() {
    local child="$1"
    shift
    printf '{"apiVersion":"fleet/v1alpha1","kind":"Task","metadata":{"name":"%s","labels":{"thurbox.dev/name":"%s","gateway.fleet.dev/parent":"%s","gateway.fleet.dev/parent-uid":"%s"}},"spec":{"harness":"showcase","host":"local","workspace":["%s"],"brief":"%s","dispatch":true}}\n' \
        "$child" "$child" "$TASK" "$(task_field metadata.uid)" "git+file://$SHOWCASE_CHILD_REPO?branch=$child#main" "$*" \
        | fleet apply --create-only -f - >>"$SCENES/spawn.log" 2>&1 || true
}

run_scene() {
    local verb rest
    while IFS= read -r line || [ -n "$line" ]; do
        verb="${line%% *}"
        rest="${line#* }"
        [ "$rest" = "$line" ] && rest=""
        case "$verb" in
            say) stream "$rest" ;;
            think) printf '%s✻ %s…%s\n' "$dim" "$rest" "$off" ;;
            tool) printf '%s●%s %s%s%s\n' "$green" "$off" "$bold" "$rest" "$off" ;;
            out) printf '  %s⎿  %s%s\n' "$dim" "$rest" "$off" ;;
            diff) printf '  %s%s%s\n' "$([ "${rest:0:1}" = "+" ] && echo "$green" || echo "$yellow")" "$rest" "$off" ;;
            wait) sleep "$rest" ;;
            cue) until [ -e "$SCENES/cue.$rest" ]; do sleep 0.2; done ;;
            ask)
                printf '\n%s╭─ Question ─────────────────────────────────╮%s\n' "$yellow" "$off"
                printf '%s│%s %s\n' "$yellow" "$off" "$rest"
                printf '%s╰────────────────────────────────────────────╯%s\n' "$yellow" "$off"
                signal blocked
                prompt_line
                local answer
                stty echo 2>/dev/null
                answer="$(read_input)"
                stty -echo 2>/dev/null
                signal prompt "$answer"
                signal working
                printf '%s→ %s%s\n' "$cyan" "$answer" "$off"
                ;;
            spawn) spawn_child "${rest%% *}" "${rest#* }" ;;
            done)
                printf '\n%s✓ %s%s\n' "$green" "$rest" "$off"
                local g
                g="$(generation)"
                [ -n "$g" ] && fleet result "$TASK" --generation "$g" --outcome shipped \
                    --summary "$rest" >/dev/null 2>&1
                ;;
            idle) signal idle ;;
            repeat) return 1 ;;
            *) ;;
        esac
    done < "$SCENE"
    return 0
}

stty -echo 2>/dev/null
clear
printf '%s◆ showcase agent%s  %s%s%s\n' "$bold" "$off" "$dim" "$TASK" "$off"
signal idle
prompt_line
brief="$(read_input)"
printf '%s\n' "$brief"
signal prompt "$brief"
signal working
until run_scene; do :; done
signal idle
prompt_line
while :; do
    msg="$(read_input)"
    signal prompt "$msg"
    printf '%s\n' "$msg"
    signal idle
    prompt_line
done
