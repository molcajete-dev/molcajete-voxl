#!/usr/bin/env bash
set -euo pipefail

export DISPLAY=":1"
export LANG="C.utf8"
export LC_ALL="C.utf8"

Xvfb :1 -screen 0 1280x800x24 -shmem -nolisten tcp -ac +extension RANDR +extension DAMAGE +extension XFIXES +extension XTEST &
XVFB_PID=$!

for _ in $(seq 1 50); do
  if [ -S /tmp/.X11-unix/X1 ]; then
    break
  fi
  sleep 0.1
done

if [ ! -S /tmp/.X11-unix/X1 ]; then
  echo "Xvfb failed to start on :1" >&2
  kill "$XVFB_PID" 2>/dev/null || true
  exit 1
fi

openbox &
xclock -digital -update 1 -geometry 220x80+40+40 &
xterm -u8 -fa "NanumGothicCoding" -fs 12 -geometry 90x28+40+150 -e bash -lc 'echo voxl-test-ready; exec bash' &

exec voxl \
  --addr=0.0.0.0 \
  --port=6901 \
  --allowed-hosts="${VOXL_ALLOWED_HOSTS:-*}" \
  --basic-auth-password="${VOXL_PASSWORD:-voxl-test-pass}" \
  --enable-resize=true \
  --files-root=/home/voxl \
  --upload-dir=Downloads
