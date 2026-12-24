#!/usr/bin/env bash
# Serves the interface with sample files for documentation screenshots, on http://127.0.0.1:18089.
#
# The server runs in a sandbox where the user is "sam", the computer is "studio" and the home folder holds only the
# sample files. So no capture can show a name, a path or a drive of the person who takes it. Build it first, with the
# web build inside, because the checkout is not in the sandbox:
#
#   (cd apps/web && bun run build) && cargo build --bin wing-server --bin wing-daemon --features wing-server/embed-web
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
state="${WINGDRIVE_DEMO_ROOT:-${XDG_CACHE_HOME:-$HOME/.cache}/wingdrive-demo}"
port="${WINGDRIVE_DEMO_PORT:-18089}"
binaries="${CARGO_TARGET_DIR:-$repo_root/target}/debug"

command -v bwrap >/dev/null || { echo "Install bubblewrap first." >&2; exit 1; }
[[ -x "$binaries/wing-server" && -x "$binaries/wing-daemon" ]] || {
	echo "Build first: (cd apps/web && bun run build) && cargo build --bin wing-server --bin wing-daemon --features wing-server/embed-web" >&2
	exit 1
}

sandbox="$state/root"
mkdir -p "$sandbox/home/sam" "$sandbox/data" "$sandbox/opt/wingdrive" "$sandbox/etc" "$sandbox/usr" "$sandbox/dev" "$sandbox/proc" "$sandbox/tmp" "$sandbox/run" "$sandbox/sys"
for link in bin:usr/bin sbin:usr/bin lib:usr/lib lib64:usr/lib; do ln -sfn "${link#*:}" "$sandbox/${link%%:*}"; done
command cp -f --reflink=auto "$binaries/wing-server" "$binaries/wing-daemon" "$sandbox/opt/wingdrive/"
bun "$repo_root/scripts/doc-images/demo-home.mjs" "$sandbox/home/sam"
cat >"$sandbox/home/sam/.bashrc" <<'RC'
PS1='\[\e[35m\]sam@studio\[\e[0m\] \W \$ '
RC
printf 'root:x:0:0::/root:/bin/bash\nsam:x:%s:%s::/home/sam:/bin/bash\n' "$(id -u)" "$(id -g)" >"$sandbox/etc/passwd"
printf 'root:x:0:\nsam:x:%s:\n' "$(id -g)" >"$sandbox/etc/group"
printf 'studio\n' >"$sandbox/etc/hostname"
printf 'NAME="Linux"\nID=linux\nPRETTY_NAME="Linux"\n' >"$sandbox/etc/os-release"
printf '127.0.0.1 localhost studio\n' >"$sandbox/etc/hosts"
command cp -fL /etc/resolv.conf "$sandbox/etc/"
command cp -f /etc/ld.so.cache /etc/ld.so.conf "$sandbox/etc/" 2>/dev/null || true

# The sample client ids make the sign-in cards look as in a release. No sign-in works with them.
# The folder of the sandbox is its root, so the only drive that the interface finds is one root file system.
exec bwrap \
	--bind "$sandbox" / --ro-bind /usr /usr --ro-bind-try /etc/ssl /etc/ssl --ro-bind-try /etc/ca-certificates /etc/ca-certificates \
	--dev /dev --proc /proc --tmpfs /tmp --tmpfs /run --ro-bind-try /sys /sys \
	--unshare-pid --unshare-ipc --unshare-uts --hostname studio --die-with-parent --new-session \
	--clearenv --setenv HOME /home/sam --setenv USER sam --setenv LOGNAME sam --setenv SHELL /bin/bash \
	--setenv PATH /usr/bin --setenv LANG C.UTF-8 --setenv TERM xterm-256color --setenv XDG_RUNTIME_DIR /tmp \
	--setenv WINGDRIVE_GOOGLE_CLIENT_ID sample.apps.googleusercontent.com --setenv WINGDRIVE_GOOGLE_CLIENT_SECRET sample \
	--setenv WINGDRIVE_MICROSOFT_CLIENT_ID 00000000-0000-0000-0000-000000000000 \
	--chdir /home/sam \
	/opt/wingdrive/wing-server --data-dir /data --instance demo --host 127.0.0.1 --port "$port" --auth disabled
