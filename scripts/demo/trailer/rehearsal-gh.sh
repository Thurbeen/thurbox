#!/usr/bin/env bash
set -euo pipefail

ORIGIN="$HOME/.rehearsal/origin.git"
FORGE="$HOME/.rehearsal/forge"
STATE="$FORGE/state.json"
PROJECT=Thurbeen/starfall
URL="https://github.com/$PROJECT/pull"

origin() { env -u GIT_DIR -u GIT_WORK_TREE -u GIT_QUARANTINE_PATH git --git-dir="$ORIGIN" "$@"; }
save_state() { cat >"$STATE.new" && mv "$STATE.new" "$STATE"; }

refresh() {
  local number branch head clean
  while read -r number branch; do
    head="$(origin rev-parse "refs/heads/$branch")"
    clean=true
    origin merge-tree --write-tree main "$branch" >/dev/null || clean=false
    jq --arg key "$PROJECT/$number" --arg head "$head" --argjson clean "$clean" \
      '.changes[$key].head.id = $head
       | .changes[$key].mergeable = {value: $clean, reason: (if $clean then null else "conflicts" end)}' \
      "$STATE" | save_state
  done < <(jq -r --slurpfile branches "$FORGE/branches.json" \
    '.changes | to_entries[] | select(.value.state == "open") | (.key | split("/")[-1]) as $n
     | "\($n) \($branches[0][$n])"' "$STATE")
}

number_of() {
  if [[ "${1:-}" =~ ([0-9]+)$ ]]; then echo "${BASH_REMATCH[1]}"; return; fi
  jq -r --arg branch "$(git branch --show-current)" \
    'to_entries[] | select(.value == $branch) | .key' "$FORGE/branches.json"
}

create() {
  local branch number
  branch="$(git branch --show-current)"
  number="$(number_of)"
  if [ -z "$number" ]; then
    number="$(($(jq length "$FORGE/branches.json") + 1))"
    jq --arg n "$number" --arg branch "$branch" '.[$n] = $branch' "$FORGE/branches.json" >"$FORGE/branches.new"
    mv "$FORGE/branches.new" "$FORGE/branches.json"
    jq --arg key "$PROJECT/$number" --arg head "$(origin rev-parse "refs/heads/$branch")" \
      '.changes[$key] = {state: "open", head: {id: $head, checks: "none"}, reviewDecision: "none",
        mergeable: {value: true, reason: null}, threads: {unresolved: 0},
        branches: {base: "main", default: "main"}}' "$STATE" | save_state
    refresh
  fi
  echo "$URL/$number"
}

merge() {
  local number branch tree commit
  number="$(number_of "${1:-}")"
  branch="$(jq -r --arg n "$number" '.[$n]' "$FORGE/branches.json")"
  if ! tree="$(origin merge-tree --write-tree main "$branch")"; then
    echo "X Pull request $PROJECT#$number is not mergeable: the merge commit cannot be cleanly created." >&2
    exit 1
  fi
  commit="$(origin -c user.name=demo -c user.email=demo@example.invalid \
    commit-tree "$tree" -p main -m "$branch (#$number)")"
  origin update-ref refs/heads/main "$commit"
  jq --arg key "$PROJECT/$number" '.changes[$key].state = "merged"' "$STATE" | save_state
  refresh
  echo "✓ Squashed and merged pull request $PROJECT#$number ($branch)"
}

comment() {
  local number
  number="$(number_of "$1")"
  jq --arg key "$PROJECT/$number" --arg body "$3" --argjson at "$(date +%s000)" \
    '.changes[$key].notes += [{id: "note-\($at)", kind: "comment", author: "owner", at: $at, body: $body}]' \
    "$STATE" | save_state
}

exec 9>"$FORGE/lock"
flock 9
case "${1:-} ${2:-}" in
  "pr create") create ;;
  "pr merge") shift 2; merge "$@" ;;
  "pr comment") shift 2; comment "$@" ;;
  "pr view") jq --arg key "$PROJECT/$(number_of "${3:-}")" '.changes[$key]' "$STATE" ;;
  "pr list") jq -r 'to_entries[] | "\(.key)\t\(.value)"' "$FORGE/branches.json" ;;
  "auth status") echo "Logged in to github.com (rehearsal)" ;;
  "refresh ") refresh ;;
  *) echo "the rehearsal has no gh $*" >&2; exit 1 ;;
esac
