#!/usr/bin/env bash
set -euo pipefail

ROOT="$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel)"
SRC="$ROOT/scripts/demo/trailer"
WORK="$(realpath -m "${WORK:-$ROOT/media/trailer}")"
PARTS="${PARTS:-5}"
GAME_SKIP="${GAME_SKIP:-35}"
GAME_SEED="${GAME_SEED:-37}"
PLAYWRIGHT_VERSION=1.66.1
XTERM_VERSION=6.0.0
NAME=thurbox-trailer
POSTER_AT=63.7
MP4_BITRATE=850k
SOCIAL="scale=1200:-1,crop=1200:630:0:6,drawtext=font='JetBrains Mono ExtraBold':text=thurbox:fontsize=120:fontcolor=0xff5c54:x=70:y=190"
LOOP_FROM=20.5
LOOP_SECONDS=12

[ -f "$WORK/take.cast" ] || { echo "no take in $WORK: run scripts/demo/record-trailer.sh first" >&2; exit 1; }

cp "$SRC"/*.{mjs,js,html} "$ROOT/website/assets/logo-mark.svg" "$WORK/"
cd "$WORK"
[ -d node_modules ] || npm install --silent --no-save --prefix . \
  "playwright-core@$PLAYWRIGHT_VERSION" "@xterm/xterm@$XTERM_VERSION"

rm -rf frames
node play-game.mjs "$SRC/starfall" frames/before 5.2 0 nobody 1
node play-game.mjs game frames/after 9.2 "$GAME_SKIP" bot "$GAME_SEED"

jobs=()
trap 'kill "${jobs[@]}" 2>/dev/null || true' EXIT
for ((part = 0; part < PARTS; part++)); do
  node render-part.mjs "$WORK" "$part" "$PARTS" &
  jobs+=($!)
done
for job in "${jobs[@]}"; do wait "$job"; done
trap - EXIT
for ((part = 0; part < PARTS; part++)); do echo "file 'part$part.mp4'"; done >parts.txt
ffmpeg -v error -y -f concat -i parts.txt -c copy master.mp4

cd "$ROOT"
encode_mp4() {
  ffmpeg -v error -y -i "$WORK/master.mp4" -an -c:v libx264 -preset slow -b:v "$MP4_BITRATE" -maxrate 4M -bufsize 8M \
    -pix_fmt yuv420p -passlogfile "$WORK/x264" -pass "$1" "${@:2}"
}
encode_mp4 1 -f null /dev/null
encode_mp4 2 -movflags +faststart "media/$NAME.mp4"
SVT_LOG=1 ffmpeg -v error -y -i "$WORK/master.mp4" -an -c:v libsvtav1 -preset 6 -crf 50 -pix_fmt yuv420p "media/$NAME.webm"
ffmpeg -v error -y -ss "$POSTER_AT" -i "$WORK/master.mp4" -frames:v 1 -vf scale=1280:-1 -c:v libwebp -quality 82 \
  "website/assets/$NAME-poster.webp"
ffmpeg -v error -y -ss "$POSTER_AT" -i "$WORK/master.mp4" -frames:v 1 -vf "$SOCIAL" -q:v 3 \
  "website/assets/$NAME-social.jpg"
ffmpeg -v error -y -ss "$LOOP_FROM" -t "$LOOP_SECONDS" -i "$WORK/master.mp4" \
  -vf "fps=10,scale=720:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=64[p];[b][p]paletteuse=dither=none:diff_mode=rectangle" \
  "media/$NAME-loop.gif"
ls -l media/"$NAME"* website/assets/"$NAME"*
