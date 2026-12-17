#!/usr/bin/env bash
# Linux playback demo. Keep only encrypted bytes in the temporary backing directory.
set -euo pipefail
umask 077

recorder=${1:?Pass the path to the room_media_recorder executable}
shift
if [[ ! -x "$recorder" ]]; then
    echo "Build the room_media_recorder example first." >&2
    exit 1
fi
for command in gocryptfs fusermount mountpoint ffplay; do
    command -v "$command" >/dev/null || { echo "Missing $command" >&2; exit 1; }
done

work=$(mktemp -d)
work=$(realpath -- "$work")
cleanup() {
    if mountpoint -q "$work/media"; then
        fusermount -u "$work/media" || { echo "Unmount $work/media before removing $work" >&2; return 1; }
    fi
    # Never walk the mount path, even if unmounting failed.
    rmdir "$work/media" || return 1
    rm -rf -- "$work/vault"
    rmdir "$work"
}
mkdir "$work/vault" "$work/media"
trap cleanup EXIT
key=$(head -c 32 /dev/urandom | base64)
printf '%s\n' "$key" | gocryptfs -quiet -nosyslog -init -passfile /dev/stdin "$work/vault"
printf '%s\n' "$key" | gocryptfs -quiet -nosyslog -passfile /dev/stdin "$work/vault" "$work/media"
unset key
mountpoint -q "$work/media"
echo "Temporary recording. Closing the player removes this take."
"$recorder" --encrypted-output "$work/media" "$@"
ffplay -hide_banner -loglevel error -autoexit "$work"/media/*.mp4
