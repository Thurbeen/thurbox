#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
FONT_DIR="${FONT_DIR:-$HOME/.local/share/fonts}"
FONT="${FONT:-$FONT_DIR/JetBrainsMonoNerdFontMono-Regular.ttf}"
BOLD="${BOLD:-$FONT_DIR/JetBrainsMonoNerdFontMono-Bold.ttf}"
TAKE="${TAKE:-$ROOT/media/showcase/take.mp4}"
MARKS="${MARKS:-$ROOT/media/showcase/marks.txt}"
BOOT_SECS="${BOOT_SECS:-10}"
POSTER_AT="${POSTER_AT:-47}"
OUT="$ROOT/media"
BG="0x140a0a"
ACCENT="0xff5f57"
FPS=24
FADE=0.5

for f in "$TAKE" "$MARKS" "$FONT" "$BOLD"; do
    [ -f "$f" ] || {
        echo "error: $f not found (run scripts/demo/record-showcase.sh first)" >&2
        exit 1
    }
done

read -r W H < <(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0:s=x "$TAKE" | tr x ' ')
at() {
    local second
    second="$(awk -v m="$1" '$1 == m { print $2 }' "$MARKS")"
    [ -n "$second" ] || {
        echo "error: no mark '$1' in $MARKS" >&2
        exit 1
    }
    echo $((second - BOOT_SECS))
}

label() {
    local text="$1" from="$2" to="$3"
    printf "drawtext=fontfile='%s':text='%s':fontsize=30:fontcolor=white:box=1:boxcolor=%s@0.92:boxborderw=14:x=w-tw-44:y=h-th-60:alpha='if(lt(t,%s),0,if(lt(t,%s+0.4),(t-%s)/0.4,if(lt(t,%s-0.4),1,if(lt(t,%s),(%s-t)/0.4,0))))'" \
        "$BOLD" "$text" "$ACCENT" "$from" "$from" "$from" "$to" "$to" "$to"
}

labels=(
    "$(label 'Many agents, one screen' 0.5 "$(at brief)")"
    "$(label 'A Task from a brief' "$(at brief)" "$(at question)")"
    "$(label 'A Question, answered' "$(at question)" "$(at children)")"
    "$(label 'Child Tasks and results' "$(at children)" "$(at restart)")"
    "$(label 'Quit. Fleet keeps them running' "$(at restart)" "$(at themes)")"
    "$(label '36 themes, live preview' "$(at themes)" "$(at end)")"
)
body_filter="$(IFS=,; echo "${labels[*]}")"

card() {
    local out="$1" secs="$2" big="$3" small="$4"
    ffmpeg -y -loglevel error -f lavfi -i "color=c=$BG:s=${W}x${H}:r=$FPS:d=$secs" -vf \
        "drawtext=fontfile='$BOLD':text='$big':fontsize=96:fontcolor=$ACCENT:x=(w-tw)/2:y=(h-th)/2-50:alpha='min(1,t/0.6)',drawtext=fontfile='$FONT':text='$small':fontsize=32:fontcolor=white:x=(w-tw)/2:y=(h/2)+50:alpha='min(1,max(0,(t-0.5)/0.6))'" \
        -c:v libx264 -crf 16 -pix_fmt yuv420p "$out"
}

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
card "$TMP/open.mp4" 4 "thurbox" "Many coding agents. One terminal. Run by Fleet."
card "$TMP/close.mp4" 6 "thurbox" "thurbox.thurbeen.eu"
ffmpeg -y -loglevel error -i "$TAKE" -vf "fps=$FPS,$body_filter" -c:v libx264 -crf 16 -pix_fmt yuv420p "$TMP/body.mp4"

body_len="$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$TMP/body.mp4")"
off1=$(awk -v d=4 -v f="$FADE" 'BEGIN { print d - f }')
off2=$(awk -v a="$off1" -v b="$body_len" -v f="$FADE" 'BEGIN { print a + b - f }')
ffmpeg -y -loglevel error -i "$TMP/open.mp4" -i "$TMP/body.mp4" -i "$TMP/close.mp4" -filter_complex \
    "[0][1]xfade=transition=fade:duration=$FADE:offset=${off1}[a];[a][2]xfade=transition=fade:duration=$FADE:offset=$off2,format=yuv420p[v]" \
    -map "[v]" -c:v libx264 -crf 14 -preset slow "$TMP/master.mp4"

ffmpeg -y -loglevel error -i "$TMP/master.mp4" -c:v libx264 -preset slow -crf 26 -pix_fmt yuv420p \
    -movflags +faststart -an "$OUT/thurbox-showcase.mp4"
ffmpeg -y -loglevel error -i "$TMP/master.mp4" -c:v libvpx-vp9 -b:v 0 -crf 38 -row-mt 1 \
    -deadline good -cpu-used 2 -an "$OUT/thurbox-showcase.webm"
ffmpeg -y -loglevel error -ss "$POSTER_AT" -i "$TMP/master.mp4" -frames:v 1 -c:v libwebp -quality 85 \
    "$ROOT/website/assets/thurbox-showcase-poster.webp"

ls -la "$OUT/thurbox-showcase.mp4" "$OUT/thurbox-showcase.webm" "$ROOT/website/assets/thurbox-showcase-poster.webp"
echo "size: ${W}x${H}"
echo "publish: scripts/demo/publish-media.sh media/thurbox-showcase.mp4 media/thurbox-showcase.webm"
