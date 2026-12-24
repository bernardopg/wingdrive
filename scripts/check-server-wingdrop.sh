#!/usr/bin/env bash
# Sends files between two containers of the server image, as a paired device does
# to a server without a screen.
#
#   scripts/check-server-wingdrop.sh wingdrive-server:check
#
# Needs Docker, curl and jq. Everything it creates has the prefix below and is
# removed at the end.
set -euo pipefail

image="${1:?usage: check-server-wingdrop.sh IMAGE}"
prefix="wingdrop-check-$$"
shelf="$prefix-shelf"
sender="$prefix-sender"
volume="$prefix-data"
credentials="ci:check"
work="$(mktemp -d)"

finish() {
	local status=$?
	if [ "$status" -ne 0 ]; then
		for container in "$shelf" "$sender"; do
			echo "--- $container" >&2
			docker logs --tail 60 "$container" >&2 2>&1 || true
		done
	fi
	docker rm -f "$shelf" "$sender" >/dev/null 2>&1 || true
	docker volume rm "$volume" >/dev/null 2>&1 || true
	docker network rm "$prefix" >/dev/null 2>&1 || true
	rm -rf "$work"
	exit "$status"
}
trap finish EXIT

fail() {
	echo "FAIL: $*" >&2
	exit 1
}

# wing CONTAINER ARGS...: the command line inside a container, as JSON. It has to
# find the daemon on the port of the compose file by itself.
wing() {
	local container="$1"
	shift
	docker exec "$container" wing --data-dir /data --format json "$@"
}

# until_true SECONDS WHAT COMMAND...
until_true() {
	local deadline=$((SECONDS + $1)) what="$2"
	shift 2
	until "$@" >/dev/null 2>&1; do
		[ "$SECONDS" -lt "$deadline" ] || fail "$what"
		sleep 0.5
	done
}

start() {
	local container="$1"
	shift
	docker run -d --name "$container" --network "$prefix" \
		-e WING_AUTH="$credentials" -e WING_DAEMON_PORT=6979 -e RUST_LOG=info -p 127.0.0.1::8080 "$@" "$image" >/dev/null
	until_true 120 "$container never answered" wing "$container" status
}

# The shelf again, from the same volume, as an upgrade does.
recreate_shelf() {
	docker rm -f "$shelf" >/dev/null
	start "$shelf" -v "$volume:/data" "$@"
	until_true 90 "the sender did not find the shelf again" connected
}

connected() {
	wing "$sender" network wingdrop peers | jq -e '.[0].is_connected'
}

folder() {
	wing "$shelf" status | jq -r ".wingdrop.$1"
}

# expect WHAT ACTUAL WANTED
expect() {
	[ "$2" = "$3" ] || fail "$1: got '$2' instead of '$3'"
	echo "ok: $1"
}

# offer NAME BYTES: sends a new file. The command returns before the end.
offer() {
	docker exec "$sender" sh -c "head -c $2 /dev/urandom > /tmp/$1"
	wing "$sender" network wingdrop send "$shelf_id" "/tmp/$1" >/dev/null
}

pending_id() {
	wing "$shelf" network wingdrop pending | jq -er '.[0].id'
}

ended() {
	wing "$sender" network wingdrop outgoing |
		jq -er '.[0].state | select(. == "completed" or . == "failed" or . == "cancelled")'
}

# ending NAME: how the last drop ended, as "state cause".
ending() {
	until_true 120 "$1 did not end" ended
	wing "$sender" network wingdrop outgoing | jq -r '.[0] | "\(.state) \(.cause)"'
}

# arrived NAME: whether the shelf holds what was sent.
arrived() {
	local sent received
	sent="$(docker exec "$sender" sha256sum "/tmp/$1" | cut -d' ' -f1)"
	received="$(docker exec "$shelf" sha256sum "/data/Wingdrop/$1" | cut -d' ' -f1)"
	expect "$1 arrived unchanged in /data/Wingdrop" "$received" "$sent"
}

# rpc METHOD PAYLOAD [CURL ARGS...]: what the web UI sends.
rpc() {
	local kind=Query method="$1" payload="$2"
	shift 2
	case "$method" in action:*) kind=Action ;; esac
	curl -sS "$@" -H 'Content-Type: application/json' \
		-d "{\"$kind\":{\"method\":\"$method\",\"library_id\":null,\"payload\":$payload}}" \
		"http://$(docker port "$shelf" 8080/tcp | head -1)/rpc"
}

docker network create "$prefix" >/dev/null
docker volume create "$volume" >/dev/null
start "$shelf" -v "$volume:/data"
start "$sender"

expect "the default folder is on the volume" "$(folder path)" /data/Wingdrop
expect "it comes from the image" "$(folder source)" environment
expect "it can receive" "$(folder state)" ready
expect "it outlives the container" "$(folder lost_with_container)" false

code="$(wing "$shelf" network pair generate | jq -r .code)"
wing "$sender" network pair join "$code" >/dev/null
until_true 60 "the devices did not connect" connected
shelf_id="$(wing "$sender" network wingdrop peers | jq -r '.[0].device_id')"
sender_id="$(wing "$shelf" network wingdrop peers | jq -r '.[0].device_id')"

# Without the credentials of the web UI nothing can be read or answered.
offer by-web.bin 3000000
until_true 60 "no offer arrived" pending_id
drop="$(pending_id)"
answer="{\"drop_id\":\"$drop\",\"accept\":true}"
for request in "query:network.wingdrop.pending null" \
	"action:network.wingdrop.respond.input $answer" \
	"action:network.wingdrop.trust.input {\"device_id\":\"$sender_id\",\"auto_accept\":true}" \
	"action:config.app.update.input {\"wingdrop_destination\":\"/tmp\"}"; do
	status="$(rpc "${request%% *}" "${request#* }" -o /dev/null -w '%{http_code}')"
	expect "${request%% *} needs a sign-in" "$status" 401
done
expect "the offer still waits" "$(pending_id)" "$drop"

rpc action:network.wingdrop.respond.input "$answer" -u "$credentials" >"$work/answer"
expect "a drop answered in the web UI" "$(ending by-web.bin)" "completed null"
arrived by-web.bin

offer by-command.bin 3000000
until_true 60 "no offer arrived" pending_id
wing "$shelf" network wingdrop accept "$(pending_id)" >/dev/null
expect "a drop answered with docker exec" "$(ending by-command.bin)" "completed null"
arrived by-command.bin

wing "$shelf" network wingdrop trust "$sender_id" --yes >/dev/null
offer trusted.bin 3000000
expect "a drop of a trusted device, with nobody there" "$(ending trusted.bin)" "completed null"
arrived trusted.bin

recreate_shelf
arrived by-web.bin
arrived trusted.bin
offer after.bin 3000000
expect "the trust survives a new container" "$(ending after.bin)" "completed null"
arrived after.bin

mkdir "$work/locked"
recreate_shelf -v "$work/locked:/locked:ro" -e WING_WINGDROP_DIR=/locked
expect "a read-only folder is reported" "$(folder state)" not_writable
offer locked.bin 3000000
expect "a drop to a read-only folder" "$(ending locked.bin)" "failed not_writable"

recreate_shelf --tmpfs /small:size=300m,mode=1777 -e WING_WINGDROP_DIR=/small
expect "a nearly full folder is reported" "$(folder state)" low_space
offer large.bin 60000000
expect "a drop that does not fit" "$(ending large.bin)" "failed no_space"

recreate_shelf -e WING_WINGDROP_DIR=/home/wingdrive/drops
expect "a folder inside the container is reported" "$(folder lost_with_container)" true

echo "Wingdrop works between two containers of $image"
