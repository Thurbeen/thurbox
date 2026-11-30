#!/usr/bin/env sh
# Usage: capture.sh <repo-root> <tape> <out-dir> [--sessions] [--light] [--cols N --rows N]
# Runs one VHS tape against the repo's target/debug build, in a fresh sandbox
# (own HOME, XDG dirs, Fleet store and tmux socket), then tears it down.
set -eu

die() { printf 'capture: %s\n' "$*" >&2; exit 2; }

REPO_ROOT=$(CDPATH= cd -- "${1:?repo root}" && pwd)
TAPE=$(readlink -f "${2:?tape}")
OUT_DIR=${3:?out dir}
shift 3
SEED=0
LIGHT=0
COLS=120
ROWS=32
while [ $# -gt 0 ]; do
    case "$1" in
        --sessions) SEED=1; shift ;;
        --light) LIGHT=1; shift ;;
        --cols) COLS=$2; shift 2 ;;
        --rows) ROWS=$2; shift 2 ;;
        *) die "unknown arg $1" ;;
    esac
done
mkdir -p "$OUT_DIR"
OUT_DIR=$(CDPATH= cd -- "$OUT_DIR" && pwd)
[ -x "$REPO_ROOT/target/debug/thurbox" ] || die "build target/debug first"

export REPO_ROOT
# shellcheck disable=SC1091
. "$REPO_ROOT/scripts/dev/lib/sandbox-env.sh"
tbx_sandbox_init_full fresh
SANDBOX=$TBX_SANDBOX_ROOT
tbx_sandbox_fleet
tbx_sandbox_fleet_up
trap 'tbx_sandbox_teardown' EXIT INT TERM
case "$FLEET_CONFIG" in "$SANDBOX"/*) ;; *) die "FLEET_CONFIG escaped the sandbox" ;; esac

[ -n "${TBX_BIN_DIR:-}" ] && PATH="$TBX_BIN_DIR:$PATH" && export PATH
BIN="$SANDBOX/bin"
mkdir -p "$BIN"
cat > "$BIN/demo-agent" <<'EOF'
#!/bin/sh
printf '\033[1mdemo-agent\033[0m  (stand-in for a coding agent CLI)\n\n'
printf 'cwd: %s\n\n' "$PWD"
printf '> '
exec cat >/dev/null
EOF
chmod +x "$BIN/demo-agent"
PATH="$BIN:$PATH"
export PATH

REPO="$SANDBOX/projects/acme-api"
mkdir -p "$REPO/src"
printf '# acme-api\n' > "$REPO/README.md"
printf 'fn main() {}\n' > "$REPO/src/main.rs"
for v in GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_COMMON_DIR; do unset "$v"; done
git init -q -b main "$REPO"
git -C "$REPO" -c user.email=ux@example -c user.name=ux add -A
git -C "$REPO" -c user.email=ux@example -c user.name=ux commit -q -m init

if [ "$SEED" -eq 1 ]; then
    for name in "fix login bug" "refactor billing" "write docs"; do
        tbx_fleet_session "$name" "$REPO" "$BIN/demo-agent"
    done
    sleep 4
fi

FONT=16
W=$((COLS * 10 + 32))
H=$((ROWS * 21 + 32))
if [ "$LIGHT" -eq 1 ]; then THEME='Set Theme "Builtin Tango Light"'; else THEME='Set Theme "Catppuccin Mocha"'; fi
RUN="$SANDBOX/run.tape"
{
    printf 'Output "%s/_scratch.mp4"\n' "$SANDBOX"
    printf 'Set Shell "bash"\nSet FontSize %s\nSet Width %s\nSet Height %s\nSet Padding 16\n%s\n' \
        "$FONT" "$W" "$H" "$THEME"
    printf 'Hide\nType `cd %s && clear && exec thurbox`\nEnter\nSleep 3s\nShow\n' "$REPO"
    sed "s|@OUT@|$OUT_DIR|g" "$TAPE"
} > "$RUN"
vhs "$RUN" >&2 || printf 'capture: vhs exited non-zero\n' >&2
ls "$OUT_DIR"
