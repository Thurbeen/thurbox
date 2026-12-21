#!/usr/bin/env bash
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

if [ -n "${SETUP_ONLY:-}" ] && [ -z "${SHOWCASE_UNCONTAINED:-}" ]; then
    echo "error: SETUP_ONLY needs SHOWCASE_UNCONTAINED=1: the namespace ends, with its Fleet, when the script exits" >&2
    exit 1
fi
if [ -z "${SHOWCASE_CONTAINED:-}" ] && [ -z "${SHOWCASE_UNCONTAINED:-}" ]; then
    uid="$(id -u)"
    # shellcheck disable=SC2016
    exec unshare --user --map-root-user --mount --pid --fork --mount-proc sh -c '
        set -e
        [ ! -d "/run/user/$1" ] || mount -t tmpfs none "/run/user/$1"
        [ ! -d "/tmp/tmux-$1" ] || mount -t tmpfs -o mode=700 none "/tmp/tmux-$1"
        shift
        exec unshare --user --map-user="$0" --map-group="$(id -g "$0" 2>/dev/null || echo "$0")" \
            env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS SHOWCASE_CONTAINED=1 "$@"
    ' "$uid" "$uid" "${BASH_SOURCE[0]}" "$@"
fi

FONT_DIR="${FONT_DIR:-$HOME/.local/share/fonts}"
FONT_FAMILY="${FONT_FAMILY:-JetBrainsMono Nerd Font Mono}"
COLS="${COLS:-150}"
ROWS="${ROWS:-42}"
FONT_SIZE="${FONT_SIZE:-18}"
FPS="${FPS:-24}"
THEME="${THEME:-doom}"
BOOT_SECS="${BOOT_SECS:-10}"
WIDTH="${WIDTH:-1280}"
SBX="${SBX:-/tmp/thurbox-showcase}"
OUT="$ROOT/media"
if [ -e "$SBX" ] && [ ! -e "$SBX/.thurbox-showcase" ]; then
    echo "error: $SBX exists and is not a sandbox this script made; refusing to wipe it" >&2
    exit 1
fi

for bin in cargo git tmux python3 node asciinema agg ffmpeg; do
    command -v "$bin" >/dev/null 2>&1 || {
        echo "error: $bin not found on PATH" >&2
        exit 1
    }
done
case "$(asciinema --version 2>/dev/null)" in
    "asciinema 2."*) ;;
    *)
        echo "error: asciinema 2.x required (uv tool install 'asciinema==2.4.0')" >&2
        exit 1
        ;;
esac
[ -d "$FONT_DIR" ] || {
    echo "error: FONT_DIR '$FONT_DIR' does not exist (agg ships no font)" >&2
    exit 1
}

echo "==> building thurbox (dev)"
(cd "$ROOT" && cargo build --bin thurbox --bin thurbox-cli --bin fleet --bin runtime-mux --bin workspace-git) || exit 1

REC_SOCKET="thurbox-showcase-rec"
export TMUX_TMPDIR="$SBX/tmux"
export HOME="$SBX/home"
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state" XDG_CACHE_HOME="$HOME/.cache"
export THURBOX_CONFIG_DIR="$XDG_CONFIG_HOME/thurbox"
export THURBOX_DATA_DIR="$XDG_DATA_HOME/thurbox"
export THURBOX_SOCKET="thurbox-showcase"
unset THURBOX_SOCKET_FOR TMUX FLEET_CONFIG
PATH="$SBX/bin:$ROOT/target/debug:$PATH"
export PATH

export TBX_REPO_ROOT="$ROOT"
# shellcheck source=scripts/dev/lib/sandbox-env.sh
# shellcheck disable=SC1091
. "$ROOT/scripts/dev/lib/sandbox-env.sh"

cleanup() {
    tmux -L "$REC_SOCKET" kill-server 2>/dev/null
    _tbx_stop_fleet "$SBX"
    tmux -L "$THURBOX_SOCKET" kill-server 2>/dev/null
    tmux -L runtime-mux kill-server 2>/dev/null
    pkill -f "^$SBX/" 2>/dev/null
    [ -n "${KEEP_SANDBOX:-}" ] || for _ in 1 2 3 4 5; do
        rm -rf "$SBX" 2>/dev/null && break
        sleep 1
    done
}
KEEP_SANDBOX= cleanup
trap cleanup EXIT
trap 'exit 130' INT TERM
SCENES="$SBX/scenes"
mkdir -p "$TMUX_TMPDIR" "$HOME" "$THURBOX_CONFIG_DIR" "$THURBOX_DATA_DIR" "$SBX/bin" "$SCENES" "$OUT"
touch "$SBX/.thurbox-showcase"

git_q() { git -c user.email=demo@example.invalid -c user.name=demo -c commit.gpgsign=false "$@"; }
make_repo() {
    git init -q -b main "$1"
    printf '# %s\n' "$(basename "$1")" > "$1/README.md"
    git_q -C "$1" add -A
    git_q -C "$1" commit -qm init
}
for repo in api web docs infra; do make_repo "$HOME/$repo" || exit 1; done


export TBX_SANDBOX_ROOT="$SBX"
tbx_sandbox_fleet
case "$FLEET_CONFIG" in
    "$SBX"/*) ;;
    *)
        echo "error: FLEET_CONFIG '$FLEET_CONFIG' is outside the sandbox" >&2
        exit 1
        ;;
esac
cat > "$SBX/bin/showcase-agent" <<EOF
#!/usr/bin/env bash
export SHOWCASE_SCENES="$SCENES" SHOWCASE_CHILD_REPO="$HOME/docs" PATH="$PATH" FLEET_CONFIG="$FLEET_CONFIG"
exec "$ROOT/scripts/demo/showcase-agent.sh" "\$@"
EOF
chmod +x "$SBX/bin/showcase-agent"
mkdir -p "$SBX/fleet/harnesses"
cat > "$SBX/fleet/harnesses/showcase.toml" <<EOF
name = "showcase"
program = "$SBX/bin/showcase-agent"
authority = "full"

[payload]
prompt = ["prompt"]
conversation = ["session_id"]
EOF
tbx_sandbox_fleet_up

cat > "$THURBOX_CONFIG_DIR/settings.toml" <<'TOML'
[features]
version_check = false
auto_update = false
TOML

working_loop() {
    printf 'think %s\nwait 1\ntool %s\nout %s\nwait 1.5\ndiff %s\ndiff %s\nwait 2\nsay %s\nwait 2\ntool Bash cargo test\nout %s\nwait 6\nrepeat\n' "$@"
}
working_loop "Reading the request middleware" "Edit src/middleware/rate_limit.rs" "Added 42 lines" \
    "+ let bucket = TokenBucket::new(limit, window);" "- // TODO: throttle" \
    "Running the integration tests against a local server." "148 passed; 0 failed" > "$SCENES/api-rate-limit.scene"
working_loop "Looking at the colour tokens" "Edit web/styles/tokens.css" "Updated 18 tokens" \
    "+ --surface: light-dark(#fff, #0d1117);" "- --surface: #fff;" \
    "Checking contrast on every page in both themes." "62 passed; 0 failed" > "$SCENES/web-dark-mode.scene"
working_loop "Outlining the quickstart" "Write docs/quickstart.md" "Wrote 96 lines" \
    "+ ## Install in one command" "+ ## Your first Task" \
    "Every snippet now runs as written." "31 passed; 0 failed" > "$SCENES/docs-quickstart.scene"
working_loop "Profiling the CI pipeline" "Edit .ci/build.yml" "Cache keyed on the lockfile" \
    "+ cache: { key: lockfile-hash }" "- cache: none" \
    "Cold build 7m 40s, warm build 1m 55s." "17 passed; 0 failed" > "$SCENES/infra-ci-cache.scene"
cat > "$SCENES/schema-migration.scene" <<'EOF'
think Planning the users table migration
tool Read db/schema.sql
out 214 lines
say Two ways to move 3.1M rows without downtime.
cue ask
ask Backfill in place (A) or copy through a shadow table (B)?
think Writing the shadow table migration
tool Write db/migrations/0042_users_shadow.sql
out Created 61 lines
say Shadow table in sync; switching reads next.
wait 30
EOF
cat > "$SCENES/release-v2.scene" <<'EOF'
think Reading the milestone
tool Read CHANGELOG.md
out 37 merged changes since v1.9
say Splitting the release into three pieces of work.
cue fanout
spawn changelog Write the v2 changelog
spawn upgrade-guide Write the v2 upgrade guide
spawn launch-post Draft the v2 launch post
tool Started 3 child Tasks
out changelog · upgrade-guide · launch-post
think Waiting for the children
cue children-done
done Release notes ready: 3 of 3 children shipped
EOF
child_scene() {
    printf 'think %s\ntool %s\nout %s\nwait %s\nsay %s\ndone %s\n' "$@"
}
child_scene "Grouping 37 changes" "Write CHANGELOG.md" "+112 lines" 6 "Grouped by area, breaking changes first." "Changelog written" > "$SCENES/changelog.scene"
child_scene "Listing breaking changes" "Write docs/upgrade-v2.md" "+64 lines" 9 "Each step has a before and after." "Upgrade guide written" > "$SCENES/upgrade-guide.scene"
child_scene "Drafting the post" "Write blog/v2.md" "+48 lines" 12 "Three demos and one chart." "Launch post drafted" > "$SCENES/launch-post.scene"

task() {
    local name="$1" repo="$2" brief="$3"
    printf '{"apiVersion":"fleet/v1alpha1","kind":"Task","metadata":{"name":"%s","labels":{"thurbox.dev/name":"%s"}},"spec":{"harness":"showcase","host":"local","workspace":["git+file://%s?branch=%s#main"],"brief":"%s","dispatch":true}}\n' \
        "$name" "$name" "$HOME/$repo" "$name" "$brief" | fleet apply --create-only -f - >/dev/null || exit 1
}
task api-rate-limit api "Add a per-client rate limit to the public API"
task web-dark-mode web "Give the web app a dark mode"
task docs-quickstart docs "Write a five-minute quickstart"
task infra-ci-cache infra "Cut CI build time with a dependency cache"
task schema-migration api "Migrate the users table without downtime"

python3 - "$THURBOX_CONFIG_DIR/interface.json" "$THEME" api-rate-limit web-dark-mode \
    docs-quickstart infra-ci-cache schema-migration <<'PY' || exit 1
import json, sys
json.dump({"theme": sys.argv[2], "order": sys.argv[3:]}, open(sys.argv[1], "w"), indent=2)
PY

[ -n "${SETUP_ONLY:-}" ] && {
    echo "sandbox ready at $SBX (SETUP_ONLY)"
    trap - EXIT INT TERM
    exit 0
}

CAST="$SBX/showcase.cast"
echo "==> recording thurbox (${COLS}x${ROWS})"
{
    printf '#!/usr/bin/env bash\n'
    printf 'export TERM=xterm-256color\n'
    for var in HOME TMUX_TMPDIR XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME \
        THURBOX_CONFIG_DIR THURBOX_DATA_DIR THURBOX_SOCKET FLEET_CONFIG PATH; do
        printf 'export %s=%q\n' "$var" "${!var}"
    done
    printf 'thurbox\nclear\n'
    printf 'printf %q\n' $'\n  $ thurbox  \e[2m# quit: Fleet keeps every agent running\e[0m\n'
    printf 'sleep 2\nexec thurbox\n'
} > "$SBX/bin/showcase-session" || exit 1
chmod +x "$SBX/bin/showcase-session"
tmux -L "$REC_SOCKET" new-session -d -x "$COLS" -y "$ROWS" -c "$HOME" -s r \
    "$(printf '%q ' asciinema rec --overwrite --quiet --cols "$COLS" --rows "$ROWS" \
        -c "$SBX/bin/showcase-session" "$CAST")"
START=$SECONDS
MARKS="$SBX/marks"
: > "$MARKS"
mark() { echo "$1 $((SECONDS - START))" >> "$MARKS"; }

send() { tmux -L "$REC_SOCKET" send-keys -t r "$@"; }
cue() { touch "$SCENES/cue.$1"; }
type_slowly() {
    local s="$1" k
    for ((k = 0; k < ${#s}; k++)); do
        send -l "${s:k:1}"
        sleep 0.09
    done
}
next_session() { send C-j; }

sleep "$((BOOT_SECS - 1))"
next_session
sleep 1
mark sessions
for _ in 1 2 3; do
    next_session
    sleep 2.6
done

mark brief
task release-v2 docs "Prepare the v2 release notes"
sleep 3
next_session
sleep 8

mark question
cue ask
sleep 1
for _ in 1 2 3 4 5; do send C-k; sleep 0.25; done
sleep 4.5
type_slowly "B"
sleep 0.5
send Enter
sleep 7.5

mark children
for _ in 1 2 3; do send C-j; sleep 0.25; done
cue fanout
sleep 14
cue children-done
sleep 3

mark restart
send C-q
sleep 6

mark themes
send C-p
sleep 0.8
type_slowly "#"
sleep 0.6
for _ in 1 2 3 4 5 6 7 8; do send Down; sleep 1.1; done
send Escape
sleep 1.5
mark end
END=$((SECONDS - START))
send C-q
sleep 3

[ -s "$CAST" ] || {
    echo "error: no cast recorded at $CAST" >&2
    exit 1
}
cat "$MARKS"
echo "$END" > "$SBX/end"

TRIMMED="$SBX/trimmed.cast"
node "$ROOT/scripts/demo/trim-cast.mjs" "$CAST" "$TRIMMED" "$BOOT_SECS" "$END" || exit 1
echo "==> rasterising with agg"
agg --font-dir "$FONT_DIR" --font-family "$FONT_FAMILY" --font-size "$FONT_SIZE" \
    --fps-cap "$FPS" --theme asciinema "$TRIMMED" "$SBX/take.gif" || exit 1
ffmpeg -y -loglevel error -i "$SBX/take.gif" -r "$FPS" -c:v libx264 -crf 16 -pix_fmt yuv420p \
    -vf "scale=$WIDTH:-2:flags=lanczos" "$SBX/take.mp4" || exit 1
mkdir -p "$OUT/showcase" || exit 1
cp "$SBX/take.mp4" "$OUT/showcase/take.mp4" || exit 1
cp "$MARKS" "$OUT/showcase/marks.txt" || exit 1
echo "take: $OUT/showcase/take.mp4; edit with scripts/demo/edit-showcase.sh"
