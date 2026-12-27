#!/usr/bin/env bash
set -euo pipefail

ROOT="$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel)"
SRC="$ROOT/scripts/demo/trailer"
WORK="$(realpath -m "${WORK:-$ROOT/media/trailer}")"
VEGA_TAG="${VEGA_TAG:-v0.12.0}"
THURSTACK_TAG="${THURSTACK_TAG:-v0.22.0}"
THURBOX_BIN="${THURBOX_BIN:-$(dirname "$(readlink -f "$(command -v thurbox)")")}"
CLAUDE_HOME="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
SOCKET=thurbox-trailer
COLS=112
ROWS=34
BOX_HOME=/home/demo
BOX_ENV=(HOME="$BOX_HOME" USER=demo LOGNAME=demo SHELL=/bin/bash LANG=C.UTF-8
  TERM=xterm-256color COLORTERM=truecolor DISABLE_AUTOUPDATER=1 XDG_RUNTIME_DIR=/run/demo
  TMUX_TMPDIR=/tmp CLAUDE_CONFIG_DIR="$BOX_HOME/.config/claude"
  FLEET_CONFIG="$BOX_HOME/.config/fleet/config.toml"
  PATH=/opt/thurbox/bin:/opt/bin:/opt/node/bin:/usr/bin)

die() { echo "record-trailer: $1" >&2; exit 1; }
outer_tmux() { env -u TMUX tmux -L "$SOCKET" -f /dev/null "$@"; }
in_box() {
  nsenter -t "$(jq -r '."child-pid"' "$WORK/box/info.json")" -U -m -p -i -u \
    --preserve-credentials --wdns="$BOX_HOME" env -i "${BOX_ENV[@]}" "$@"
}

require_clean_start() {
  local tool
  for tool in asciinema bwrap claude git jq node nsenter thurbox tmux; do
    command -v "$tool" >/dev/null || die "$tool is not installed"
  done
  [ -d "$CLAUDE_HOME" ] || die "$CLAUDE_HOME is missing: log in with claude, or name its folder in CLAUDE_CONFIG_DIR"
  [[ "$WORK" != *[[:space:]\']* ]] || die "WORK must not hold spaces or quotes: $WORK"
  ! outer_tmux has-session 2>/dev/null || die "another take is running on the tmux socket $SOCKET"
  [ ! -e "$WORK" ] || die "$WORK holds an earlier take: move it away, or name another folder in WORK"
}

commit_all() {
  git -C "$1" init -q -b main
  git -C "$1" add -A
  git -C "$1" -c user.name=demo -c user.email=demo@example.invalid -c core.hooksPath=/dev/null \
    commit -qm "$2"
}

prepare_home() {
  local home="$WORK/home" skill
  mkdir -p "$home"/.config/{fleet,thurbox,claude} "$home"/{.agents,.claude}/skills \
    "$WORK/box" "$WORK/claude-projects"
  git clone -q --depth 1 -b "$VEGA_TAG" https://github.com/Thurbeen/vega "$WORK/box/vega"
  git clone -q --depth 1 -b "$THURSTACK_TAG" https://github.com/Thurbeen/thurstack "$WORK/box/thurstack"
  mkdir "$home/vega"
  git -C "$WORK/box/vega" archive HEAD | tar -x -C "$home/vega" --exclude=crates --exclude=tests
  cp "$SRC/vega-workspace.md" "$home/vega/workspace/CUSTOM.md"
  cp -R "$SRC/starfall" "$home/starfall"
  mv "$home/starfall/RULES.md" "$home/starfall/AGENTS.md"
  ln -s AGENTS.md "$home/starfall/CLAUDE.md"
  mkdir -p "$home/starfall/.agents/skills" "$home/starfall/.claude"
  ln -s ../.agents/skills "$home/starfall/.claude/skills"
  for skill in thurstack fleet-worker build principles; do
    cp -R "$WORK/box/thurstack/skills/$skill" "$home/starfall/.agents/skills/"
    cp -R "$WORK/box/thurstack/skills/$skill" "$home/.agents/skills/"
    cp -R "$WORK/box/thurstack/skills/$skill" "$home/.claude/skills/"
  done
  cat >"$home/.bashrc" <<'RC'
PS1="\[\e[1;32m\]\$\[\e[0m\] "
HISTFILE=
RC
  cat >"$home/.gitconfig" <<'RC'
[user]
name = demo
email = demo@example.invalid
[init]
defaultBranch = main
[safe]
directory = *
RC
  cat >"$home/.config/thurbox/settings.toml" <<'RC'
[features]
version_check = false
auto_update = false
RC
  echo '{"theme": "doom"}' >"$home/.config/thurbox/interface.json"
  cat >"$home/.config/fleet/config.toml" <<RC
version = 1
[data]
dir = "$BOX_HOME/.local/share/fleet"
[runtimes.mux]
program = "runtime-mux"
[runtimes.mux.places.local]
[forge.hosts]
RC
  cat >"$home/serve.sh" <<'RC'
set -euo pipefail
mkdir -p /run/demo
for mod in mission-control code-review status-cards; do
  thurbox-cli mod install "git+https://github.com/Thurbeen/thurbox-$mod"
done
fleet up >"$HOME/fleet-up.log" 2>&1 &
sleep 2
cd "$HOME/vega"
./install.sh --harness claude >"$HOME/vega-install.log" 2>&1
touch "$HOME/.box-ready"
sleep infinity
RC
  commit_all "$home/starfall" starfall
  commit_all "$home/vega" vega
  echo "demo:x:$(id -u):$(id -g):demo:$BOX_HOME:/bin/bash" >"$WORK/box/passwd"
  echo "demo:x:$(id -g):" >"$WORK/box/group"
  echo '127.0.0.1 localhost demo' >"$WORK/box/hosts"
  echo '{}' >"$WORK/box/empty.json"
  jq -n --arg home "$BOX_HOME" \
    '{hasCompletedOnboarding: true, projects: ([$home + "/vega", $home + "/starfall"] | map({(.): {hasTrustDialogAccepted: true}}) | add)}' >"$WORK/box/claude.json"
  touch "$WORK/box/empty" "$WORK/box/history.jsonl"
}

masks=()
mask_file() {
  local path="$CLAUDE_HOME/$1"
  if [ -e "$path" ] && [ ! -L "$path" ]; then masks+=("$2" "$WORK/box/$3" "$BOX_HOME/.config/claude/$1"); fi
}
mask_personal_claude_files() {
  local name
  for name in agents rules plans skills plugins commands file-history paste-cache session-env sessions shell-snapshots backups; do
    if [ -d "$CLAUDE_HOME/$name" ] && [ ! -L "$CLAUDE_HOME/$name" ]; then
      masks+=(--tmpfs "$BOX_HOME/.config/claude/$name")
    fi
  done
  mask_file CLAUDE.md --ro-bind empty
  mask_file settings.json --ro-bind empty.json
  mask_file settings.local.json --ro-bind empty.json
  mask_file .claude.json --bind claude.json
  mask_file history.jsonl --bind history.jsonl
}

run_box() {
  local setenv=() pair
  mask_personal_claude_files
  for pair in "${BOX_ENV[@]}"; do setenv+=(--setenv "${pair%%=*}" "${pair#*=}"); done
  exec 3>"$WORK/box/info.json"
  exec bwrap --info-fd 3 --unshare-user --unshare-pid --unshare-uts --unshare-ipc --hostname demo --die-with-parent \
    --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib /lib64 --symlink usr/bin /sbin \
    --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /home --dir /etc \
    --ro-bind /etc/ssl /etc/ssl --ro-bind-try /etc/ca-certificates /etc/ca-certificates --ro-bind /etc/fonts /etc/fonts \
    --ro-bind /etc/ld.so.cache /etc/ld.so.cache --ro-bind "$(readlink -f /etc/resolv.conf)" /etc/resolv.conf \
    --ro-bind "$WORK/box/passwd" /etc/passwd --ro-bind "$WORK/box/group" /etc/group --ro-bind "$WORK/box/hosts" /etc/hosts \
    --bind "$WORK/home" "$BOX_HOME" --bind "$CLAUDE_HOME" "$BOX_HOME/.config/claude" "${masks[@]}" \
    --bind "$WORK/claude-projects" "$BOX_HOME/.config/claude/projects" \
    --ro-bind "$(readlink -f "$(command -v claude)")" /opt/bin/claude \
    --ro-bind "$(dirname "$(dirname "$(readlink -f "$(command -v node)")")")" /opt/node \
    --ro-bind "$THURBOX_BIN" /opt/thurbox/bin \
    --clearenv "${setenv[@]}" --chdir "$BOX_HOME" bash "$BOX_HOME/serve.sh"
}

state_mount_point=""
ensure_state_mount_point() {
  if [ ! -e "$CLAUDE_HOME/.claude.json" ]; then
    state_mount_point="$CLAUDE_HOME/.claude.json"
    touch "$state_mount_point"
  fi
}
stop_box() {
  outer_tmux kill-server 2>/dev/null || true
  if [ -n "$state_mount_point" ] && [ ! -s "$state_mount_point" ]; then rm -f "$state_mount_point"; fi
}
start_box() {
  outer_tmux new-session -d -s box -x 100 -y 20 "WORK='$WORK' '$0' --box 2>'$WORK/box/error.log'"
  for _ in $(seq 360); do
    [ -f "$WORK/home/.box-ready" ] && return
    sleep .5
  done
  die "the sandbox did not start: read $WORK/box/error.log and $WORK/home/*.log"
}

started_at=0
mark() {
  awk -v name="$1" -v from="$started_at" -v now="$(date +%s.%N)" \
    'BEGIN { printf "%s %.2f\n", name, now - from }' | tee -a "$WORK/marks"
}
see() { outer_tmux capture-pane -p -t ui; }
press() { outer_tmux send-keys -t ui "$@"; }
type_text() {
  local i
  for ((i = 0; i < ${#1}; i++)); do
    outer_tmux send-keys -t ui -l -- "${1:i:1}"
    sleep "$2"
  done
}
wait_for() {
  for _ in $(seq "$2"); do
    if see | grep -E -- "$1" >/dev/null; then return; fi
    sleep .5
  done
  die "the screen never showed: $1"
}
shows() { see | grep -- "$1" >/dev/null; }
task_field() { in_box fleet get task "$1" 2>/dev/null | jq -r "$2 // \"none\""; }
wait_field() {
  for _ in $(seq "$4"); do
    [ "$(task_field "$1" "$2")" = "$3" ] && return
    sleep 1
  done
  die "$1: $2 never became $3"
}
wait_state() { wait_field "$1" .status.sessionState "$2" 200; }
wait_shipped() { wait_field "$1" .status.result.outcome shipped 1000; }
arcade_head() { in_box git -C "$BOX_HOME/starfall" rev-parse arcade; }

open_session() {
  if shows 'Mission control'; then press M-o; sleep .5; fi
  for _ in 1 2 3 4; do
    shows '▸ Sessions' && break
    press C-h
    sleep .4
  done
  shows '▸ Sessions' || die "the session list has no focus"
  press g
  for _ in $(seq 7); do
    sleep .25
    shows "▌ .*$1" && break
    press j
  done
  press Enter
  sleep .7
}
open_wall() {
  press M-o
  sleep .5
  for _ in 1 2 3; do
    shows '2×2 pages' && break
    press v
    sleep .4
  done
}

start_recording() {
  outer_tmux new-session -d -s ui -x "$COLS" -y "$ROWS" \
    "TERM=xterm-256color asciinema rec --overwrite --quiet --cols $COLS --rows $ROWS -c \"env WORK='$WORK' '$0' --shell\" '$WORK/take.cast'"
  started_at="$(date +%s.%N)"
  outer_tmux set -t ui status off
  outer_tmux set -g escape-time 0
  wait_for '^\$' 40
  wait_state vega Idle
  sleep 2
}

ask_and_watch() {
  mark shell; type_text thurbox .07; press Enter; wait_for 'auto mode on' 40; sleep 2.5
  mark type
  type_text "Make starfall exciting: enemies, a score board and a neon look. One worker each. When they are done, merge them into the branch arcade." .045
  sleep .6; press Enter; mark sent
  wait_for 'WORKING · [34]' 160; mark workers
  wait_for Dispatched 120; mark dispatched; sleep 4
  mark briefed; open_session enemies; mark agent; sleep 4
  open_wall; mark wall
}

answer_the_question() {
  wait_for 'needs you' 400; mark blocked; sleep 3
  press n; sleep .8; mark dive; press Enter
  wait_for 'Ask · ' 40; mark question; sleep 5
  press Enter; mark answered; sleep 7
  open_wall; mark wall2; sleep 4.2
}

quit_and_return() {
  local list="fleet list task --json | jq -r '.[] | .metadata.name + \"  \" + .status.sessionState'"
  mark quit; press C-q; wait_for '^\$ *$' 40; sleep 1.2
  mark list; type_text "$list" .02; press Enter; sleep 4.5
  mark back; type_text thurbox .07; press Enter; wait_for Mission 40; sleep 1.5
  open_wall; mark wall3
  wait_shipped enemies; wait_shipped score; wait_shipped neon
  wait_state wrapup Running; mark merging
  open_session wrapup
  wait_shipped wrapup; wait_state wrapup Idle; mark merged; sleep 3
}

wait_for_new_commit() {
  local head
  for _ in $(seq 180); do
    head="$(arcade_head || true)"
    if [ -n "$head" ] && [ "$head" != "$1" ]; then return; fi
    sleep 1
  done
  die "no agent answered the review note: check that the code-review mod declares the sessions capability"
}

review_and_send_a_note() {
  local rows before
  press F7; sleep 1.5; press t; sleep 1.2
  rows="$(see | grep -oE '[0-9a-f]{7} .*' | grep -niE neon | grep -viE merge | sed -n '1s/:.*//p' || true)"
  [ -n "$rows" ] || die "the review picker lists no neon commit"
  for _ in $(seq "$rows"); do press j; sleep .15; done
  press Enter; sleep 1.5; press f; sleep .5
  for _ in 1 2 3 4; do
    see | sed -n 3p | grep -F src/render.js >/dev/null && break
    press Tab
    sleep .6
  done
  mark diff; sleep 1
  for _ in $(seq 14); do press j; sleep .12; done
  press /; sleep .3; type_text kill: .05; press Enter; sleep 1
  before="$(arcade_head)"
  mark note; press c; sleep .6; type_text "Bigger explosions, please!" .06; sleep .8; press Enter; sleep 1.8
  mark send; press e
  wait_for_new_commit "$before"
  mark fixed; wait_state wrapup Idle; mark reviewed; sleep 4
}

show_themes() {
  local theme
  open_wall; sleep 1
  for theme in dracula catppuccin-latte tokyo-night synthwave doom; do
    if [ "$theme" = tokyo-night ]; then open_session vega; sleep 1; fi
    press C-p; sleep .4; type_text "#${theme//-/ }" .02; sleep .3; press Enter; sleep .3
    mark "theme-$theme"; sleep 1.6
  done
  mark end; press C-q; sleep 1.5; press C-d; sleep 1
}

case "${1:-}" in
  --box) run_box ;;
  --shell) in_box bash ;;
  *)
    require_clean_start
    prepare_home
    trap stop_box EXIT
    ensure_state_mount_point
    start_box
    start_recording
    ask_and_watch
    answer_the_question
    quit_and_return
    review_and_send_a_note
    show_themes
    git clone -q -b arcade "$WORK/home/starfall" "$WORK/game"
    echo "recorded $WORK/take.cast; next: scripts/demo/render-trailer.sh"
    ;;
esac
