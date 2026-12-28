#!/usr/bin/env bash
set -euo pipefail

ROOT="$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel)"
SRC="$ROOT/scripts/demo/trailer"
WORK="$(realpath -m "${WORK:-$ROOT/media/trailer}")"
STARFALL_URL=https://github.com/Thurbeen/starfall.git
REHEARSE="${REHEARSE:-}"
GITHUB_TOKEN_FILE="${GITHUB_TOKEN_FILE:-}"
THURBOX_BIN="${THURBOX_BIN:-$(dirname "$(readlink -f "$(command -v thurbox)")")}"
CLAUDE_HOME="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
SOCKET=thurbox-trailer
WORKERS=(enemies score neon)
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
  for tool in asciinema bwrap claude gh git jq node nsenter thurbox tmux; do
    command -v "$tool" >/dev/null || die "$tool is not installed"
  done
  [ -d "$CLAUDE_HOME" ] || die "$CLAUDE_HOME is missing: log in with claude, or name its folder in CLAUDE_CONFIG_DIR"
  [ -f "$CLAUDE_HOME/settings.json" ] && [ ! -L "$CLAUDE_HOME/settings.json" ] ||
    die "$CLAUDE_HOME/settings.json must be a regular file: the sandbox puts its own settings in its place"
  [[ "$WORK" != *[[:space:]\']* ]] || die "WORK must not hold spaces or quotes: $WORK"
  ! outer_tmux has-session 2>/dev/null || die "another take is running on the tmux socket $SOCKET"
  [ ! -e "$WORK" ] || die "$WORK holds an earlier take: move it away, or name another folder in WORK"
  [ -n "$REHEARSE" ] || [ -s "$GITHUB_TOKEN_FILE" ] ||
    die "name the file with the token of $STARFALL_URL in GITHUB_TOKEN_FILE, or set REHEARSE=1 to run without GitHub"
}

prepare_rehearsal() {
  local home="$1" forge="$1/.rehearsal/forge" origin="$1/.rehearsal/origin.git"
  mkdir -p "$forge"
  git clone -q --bare "$home/starfall" "$origin"
  printf '#!/bin/sh\nexec gh refresh\n' >"$origin/hooks/post-receive"
  chmod +x "$origin/hooks/post-receive"
  echo '{"changes": {}}' >"$forge/state.json"
  echo '{}' >"$forge/branches.json"
  printf '[url "file://%s/.rehearsal/origin.git"]\n\tinsteadOf = %s\n' "$BOX_HOME" "$STARFALL_URL" >>"$home/.gitconfig"
  cp "$SRC/rehearsal-gh.sh" "$WORK/box/bin/gh"
  forge_host="{ kind = \"fake\", dir = \"$BOX_HOME/.rehearsal/forge\" }"
}
starting_game() {
  cp -R "$SRC/starfall" "$1"
  mv "$1/RULES.md" "$1/AGENTS.md"
  ln -s AGENTS.md "$1/CLAUDE.md"
  git -C "$1" init -q -b main
  git -C "$1" add -A
  git -C "$1" -c user.name=demo -c user.email=demo@example.invalid -c core.hooksPath=/dev/null \
    commit -qm "A boring game"
}
prepare_github() {
  git clone -q "$STARFALL_URL" "$WORK/box/published"
  diff -r -x .git "$WORK/box/published" "$1/starfall" ||
    die "$STARFALL_URL is not the starting game"
  [ "$(git ls-remote --heads "$STARFALL_URL" | wc -l)" = 1 ] ||
    die "$STARFALL_URL still has the branches of an earlier take: delete all but main"
  rm -rf "$1/starfall"
  mv "$WORK/box/published" "$1/starfall"
  cat >"$WORK/box/bin/gh" <<'RC'
#!/bin/sh
GH_TOKEN="$(cat /run/github/token)" GH_PROMPT_DISABLED=1 GH_NO_UPDATE_NOTIFIER=1 exec /opt/gh "$@"
RC
  printf '[credential "https://github.com"]\n\thelper = !gh auth git-credential\n' >>"$1/.gitconfig"
  forge_host='{ kind = "github", cli = "gh" }'
}

forge_host=""
prepare_home() {
  local home="$WORK/home"
  mkdir -p "$home"/.config/{fleet,thurbox,claude} "$WORK/box/bin" "$WORK/claude-projects"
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
  starting_game "$home/starfall"
  if [ -n "$REHEARSE" ]; then prepare_rehearsal "$home"; else prepare_github "$home"; fi
  chmod +x "$WORK/box/bin/gh"
  git -C "$home/starfall" remote add origin "$STARFALL_URL" 2>/dev/null || true
  cat >"$home/.config/fleet/config.toml" <<RC
version = 1
[data]
dir = "$BOX_HOME/.local/share/fleet"
[runtimes.mux]
program = "runtime-mux"
[runtimes.mux.places.local]
[forge.hosts]
"github.com" = $forge_host
RC
  cat >"$home/serve.sh" <<'RC'
set -euo pipefail
mkdir -p /run/demo
fleet up >"$HOME/fleet-up.log" 2>&1 &
sleep 2
git -C "$HOME/starfall" fetch -q origin
fleet apply -f - <<'TASK'
[{"apiVersion": "fleet/v1alpha1", "kind": "TaskConfig", "metadata": {"name": "default"},
  "spec": {"pauseAfterMs": 120000}},
 {"apiVersion": "fleet/v1alpha1", "kind": "Task", "metadata": {"name": "lead"},
  "spec": {"harness": "claude", "host": "local", "dispatch": true, "keepAlive": true,
    "workspace": ["file:///home/demo/starfall"]}}]
TASK
touch "$HOME/.box-ready"
sleep infinity
RC
  echo "demo:x:$(id -u):$(id -g):demo:$BOX_HOME:/bin/bash" >"$WORK/box/passwd"
  echo "demo:x:$(id -g):" >"$WORK/box/group"
  echo '127.0.0.1 localhost demo' >"$WORK/box/hosts"
  echo '{}' >"$WORK/box/empty.json"
  echo '{"permissions": {"defaultMode": "auto"}}' >"$WORK/box/settings.json"
  jq -n --arg home "$BOX_HOME" \
    '{hasCompletedOnboarding: true, projects: {($home + "/starfall"): {hasTrustDialogAccepted: true}}}' >"$WORK/box/claude.json"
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
  mask_file settings.json --ro-bind settings.json
  mask_file settings.local.json --ro-bind empty.json
  mask_file .claude.json --bind claude.json
  mask_file history.jsonl --bind history.jsonl
}

run_box() {
  local setenv=() github=() pair
  [ -n "$REHEARSE" ] || github=(--ro-bind "$(readlink -f "$(command -v gh)")" /opt/gh --ro-bind "$GITHUB_TOKEN_FILE" /run/github/token)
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
    --ro-bind "$THURBOX_BIN" /opt/thurbox/bin --ro-bind "$WORK/box/bin/gh" /opt/bin/gh "${github[@]}" \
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
  outer_tmux new-session -d -s box -x 100 -y 20 "WORK='$WORK' REHEARSE='$REHEARSE' GITHUB_TOKEN_FILE='$GITHUB_TOKEN_FILE' '$0' --box 2>'$WORK/box/error.log'"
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
  for _ in $(seq "$(($2 * 5))"); do
    if see | grep -E -- "$1" >/dev/null; then return; fi
    sleep .1
  done
  die "the screen never showed: $1"
}
shows() { see | grep -- "$1" >/dev/null; }
wait_until_gone() {
  for _ in $(seq "$(($2 * 5))"); do
    shows "$1" || return 0
    sleep .1
  done
  die "the screen still shows: $1"
}
task_field() { in_box fleet get task "$1" 2>/dev/null | jq -r "$2 // \"none\""; }
wait_field() {
  for _ in $(seq "$4"); do
    [ "$(task_field "$1" "$2")" = "$3" ] && return
    sleep 1
  done
  die "$1: $2 never became $3"
}
wait_state() { wait_field "$1" .status.sessionState "$2" "${3:-400}"; }
wait_shipped() { wait_field "$1" .status.result.outcome shipped 1200; }
forge_messages() {
  task_field "$1" '([.status.deliveries.receipts[]? | select(.from | startswith("forge/"))] | length)'
}
wait_forge_messages() {
  for _ in $(seq 400); do
    [ "$(forge_messages "$1")" -lt "$2" ] || return 0
    sleep 1
  done
  die "Fleet never told $1 about its pull request"
}
send_a_brief_that_lost_its_enter() {
  local worker pane
  sleep 25
  for worker in "${WORKERS[@]}"; do
    [ "$(task_field "$worker" .status.phase)" = Spawned ] || continue
    pane="$(in_box tmux -L runtime-mux list-panes -a -F '#{pane_id} #{pane_current_path}' |
      grep "fleet.$(task_field "$worker" .metadata.uid)" | cut -d' ' -f1)"
    echo "note: pressing Enter for $worker, whose brief was typed but not sent" >&2
    in_box tmux -L runtime-mux send-keys -t "$pane" Enter
  done
}

select_session() {
  for _ in 1 2 3 4; do
    shows '▸ Sessions' && break
    press C-h
    sleep .4
  done
  shows '▸ Sessions' || die "the session list has no focus"
  press g
  for _ in $(seq 7); do
    sleep .25
    shows "  $1  ◐" && break
    press j
  done
  sleep .25
  shows "  $1  ◐" || die "the session list never reached $1"
}
open_session() {
  select_session "$1"
  press Enter
  sleep .7
}
start_recording() {
  outer_tmux new-session -d -s ui -x "$COLS" -y "$ROWS" \
    "TERM=xterm-256color asciinema rec --overwrite --quiet --cols $COLS --rows $ROWS -c \"env WORK='$WORK' '$0' --shell\" '$WORK/take.cast'"
  started_at="$(date +%s.%N)"
  outer_tmux set -t ui status off
  outer_tmux set -g escape-time 0
  wait_for '^\$' 40
  wait_state lead Idle
  sleep 2
}

ask_once() {
  local worker
  mark shell; type_text thurbox .07; press Enter; wait_for 'auto mode on' 40; sleep 2.5
  mark type
  type_text "Make starfall exciting: enemies, a score board and a neon look. One agent and one pull request each." .045
  sleep .6; press Enter; mark sent
  for worker in "${WORKERS[@]}"; do wait_field "$worker" .kind Task 200; done
  mark workers; wait_state lead Idle; mark dispatched; sleep 5
  send_a_brief_that_lost_its_enter &
}

answer_the_question() {
  wait_field lead .status.agentState attention 900; mark question; sleep 6
  press Enter; mark answered; sleep 6
  open_session enemies; mark agent; sleep 4
}

quit_and_return() {
  local list="fleet list task --json | jq -r '.[] | .metadata.name + \"  \" + .status.sessionState'"
  mark quit; press C-q; wait_for '^\$ *$' 40; sleep 1.2
  mark list; type_text "$list" .02; press Enter; sleep 4.5
  mark back; type_text thurbox .07; press Enter; wait_for 'Agent +4 session' 40; sleep 1.5
  open_session score; wait_for 'auto mode on' 40; sleep 3
  mark returned
}

merges_first=enemies
is_told=""
clash() { ! in_box git -C "$BOX_HOME/starfall" merge-tree --write-tree "origin/$1" "origin/$2" >/dev/null; }
choose_the_first_merge() {
  local candidate other told count most=0
  in_box git -C "$BOX_HOME/starfall" fetch -q origin
  for candidate in "${WORKERS[@]}"; do
    count=0 told=""
    for other in "${WORKERS[@]}"; do
      if [ "$other" != "$candidate" ] && clash "$candidate" "$other"; then
        count=$((count + 1)) told="$other"
      fi
    done
    if [ "$count" -gt "$most" ]; then most="$count" merges_first="$candidate" is_told="$told"; fi
  done
  [ -n "$is_told" ] || die "no two pull requests conflict, so Fleet has nothing to tell an agent"
}

rest_until_there_is_news() {
  local worker
  for worker in "${WORKERS[@]}"; do wait_shipped "$worker"; wait_forge_messages "$worker" 1; done
  mark opened; choose_the_first_merge
  select_session "$is_told"
  wait_for "$is_told is paused" 900; mark paused; sleep 6
}

change_of() { task_field "$1" '[.status.declared[] | select(.kind == "ChangeRequest") | .url][0]'; }
merge_when_ready() {
  local url
  url="$(change_of "$1")"
  for _ in $(seq 200); do
    in_box gh pr merge "$url" --squash >/dev/null 2>&1 && return
    sleep 3
  done
  die "the pull request of $1 never became mergeable"
}

reopen_thurbox() {
  press C-q; sleep 1.5
  type_text thurbox .02; press Enter
  wait_for 'Sessions' 40; sleep 1
}

open_shell() {
  for _ in 1 2 3; do
    wait_for 'auto mode on' 60
    press C-t
    for _ in $(seq 150); do
      if shows '┃\$ '; then return; fi
      sleep .1
    done
    echo "note: the shell pane stayed blank, starting thurbox again" >&2
    reopen_thurbox; open_session lead
  done
  die "the shell pane shows no prompt"
}

merge_one() {
  local change
  change="$(change_of "$merges_first")"
  open_session lead
  open_shell; sleep 1
  mark merge; type_text "gh pr merge ${change##*/} --squash" .06
  wait_for "gh pr merge ${change##*/} --squash" 10; press Enter
  wait_for 'Squashed and merged' 60; mark merged; sleep 2
  press C-t; sleep .5
}

fleet_wakes_the_agent() {
  local head
  head="$(in_box git ls-remote "$STARFALL_URL" "refs/heads/$is_told")"
  select_session "$is_told"; mark waiting
  wait_until_gone "$is_told is paused" 600
  mark waking
  wait_for 'mergeable: no \(' 180; mark told
  for _ in $(seq 600); do
    [ "$(in_box git ls-remote "$STARFALL_URL" "refs/heads/$is_told")" = "$head" ] || break
    sleep 1
  done
  mark pushed; wait_state "$is_told" Idle; mark fixed; sleep 4
}

merge_the_rest() {
  local worker known
  for worker in "${WORKERS[@]}"; do
    if [ "$worker" != "$merges_first" ] && [ "$worker" != "$is_told" ]; then
      known="$(forge_messages "$worker")"
      merge_when_ready "$worker"
      wait_forge_messages "$worker" "$((known + 1))"
    fi
  done
}

add_a_mod() {
  open_session lead; sleep 1
  mark ask-mod
  type_text "Add the thurbox mod Thurbeen/thurbox-mission-control, I want to see every agent at once." .045
  sleep .6; press Enter; mark sent-mod
  merge_the_rest &
  wait_for 'Mission · ' 300; mark installed; sleep 1.5
  press M-o; mark wall; sleep .3
  for _ in $(seq 20); do
    shows '2×2 pages' && break
    press v; sleep .3
  done
  shows '2×2 pages' || die "Mission Control never showed its two by two layout"
  wait "$!"; mark merged-last; sleep 20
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
    ask_once
    answer_the_question
    quit_and_return
    rest_until_there_is_news
    merge_one
    fleet_wakes_the_agent
    merge_when_ready "$is_told"
    add_a_mod
    in_box git -C "$BOX_HOME/starfall" pull -q origin main
    git clone -q "$WORK/home/starfall" "$WORK/game"
    echo "recorded $WORK/take.cast; next: scripts/demo/render-trailer.sh"
    ;;
esac
