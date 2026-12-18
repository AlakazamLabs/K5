# provision-k5-mode.sh — provision-k2-server.sh's K5 mode (0.47.6), sourced
# by it when K2_PROVISION_PRODUCT=k5. Not a script of its own.
#
# scripts/provision-k5-server.sh is the only caller that sets that mode.
# Before it hands over, it has checked K5's release:
# - the manifest is a K5 release (0.47.0 or newer) from K5's feed;
# - the k5 program k5-cli-linux-<arch> has its U2 signature for exactly that
#   file and version, its sha256 and K5's brand mark.
# It passes:
#   K5_CLI_BIN                the checked k5 program (a root-owned folder
#                             the service user can read, never write)
#   K5_MANIFEST_URL           file://<that folder>/daemon-latest.json
#   K5_ROOT_HELPER_INSTALLER  the release's install-root-helper.sh (K5's copy)
#   K2_VERSION                the release's version
#
# What differs from K2's provisioning, and nothing else:
# - init: the home is ~/.k5 (a fresh K5 server: no ~/.k2, so K5's
#   home_choice gives ~/.k5); a box with K2's ~/.k2 is refused (a K2
#   server moves with `k5-cli daemon install --from-k2`); the unit's
#   description says K5;
# - step 4: the root helper from the release's own installer, which checks it
#   against the root-helper keys and writes its sudoers line and
#   daemon.toml for this user, this unit and system scope. Then the daemon
#   and the k5 program from the checked program's
#   `daemon install --manifest-url <file> --no-service --bin-dir ~/.local/bin`,
#   run as the service user. It checks the daemon again (U2 signature,
#   sha256, K5's brand mark), refuses to replace another product's daemon,
#   and puts the k5 program beside the daemon;
# - step 5: /usr/local/bin/k5 is root's own copy of K5's command, written by
#   the root helper from the copy it carries, and /usr/local/bin/k2 a link to
#   it. Never a link to the k5 program beside the daemon: the daemon's user
#   can rewrite that, and root and sudo run /usr/local/bin.
#   After readiness, k5_check_command runs both as the service user.
# Everything else (packages, user, frpc, the system unit and its
# hardening, the root helper's mode checks in 7a, tunnel.json, readiness,
# Apps, Sew, the callback) is provision-k2-server.sh's own, unchanged.

K5_CLI_DIR="${K2_INSTALL_ROOT:-}/usr/local/bin"

# k5_k2_home_is_k2s <home>: ~/.k2 there is K2's: a folder, or a link to
# anything but this home's ~/.k5 (K5's daemon makes ~/.k2 -> ~/.k5 itself on
# a fresh box, for the programs that still look there).
k5_k2_home_is_k2s() {
	local h="$1"
	if [ -L "$h/.k2" ]; then
		[ "$(readlink "$h/.k2")" != "$h/.k5" ]
	else
		[ -e "$h/.k2" ]
	fi
}

k5_mode_init() {
	[ -n "${K5_CLI_BIN:-}" ] && [ -x "$K5_CLI_BIN" ] \
		|| die "the K5 mode is provision-k5-server.sh's (it checks K5's release first): run that script, not K2_PROVISION_PRODUCT=k5 by hand"
	case "${K5_MANIFEST_URL:-}" in
		file://*) [ -f "${K5_MANIFEST_URL#file://}" ] || die "K5_MANIFEST_URL names no file: $K5_MANIFEST_URL" ;;
		*) die "K5_MANIFEST_URL must be the checked manifest (file://…), from provision-k5-server.sh" ;;
	esac
	[ -f "${K5_ROOT_HELPER_INSTALLER:-}" ] || die "K5_ROOT_HELPER_INSTALLER names no file (provision-k5-server.sh passes it)"
	[ -n "${K2_VERSION:-}" ] || die "K2_VERSION is the K5 release provision-k5-server.sh checked; it is empty"
	if k5_k2_home_is_k2s "$K2_HOME"; then
		die "$K2_HOME/.k2 is here: this box runs K2 (or was moved from it). A K2 server moves to K5 in place with k5-cli-linux-<arch> daemon install --from-k2 (docs/k5-server-move.md); nothing was changed"
	fi
	K2_DATA="$K2_HOME/.k5"
	K2_PRODUCT_NAME="K5"
	# The name a box gets when the control plane sends none: its label in
	# K5's zone. A box the control plane names in k2.dev (tunnel-names.json)
	# answers there instead; this only feeds the closing summary.
	K2_ADDRESS_ZONE="k5.dev"
}

# Step 4: the root helper, then the daemon and the k5 program.
k5_install_daemon_and_helper() {
	local rh_args
	rh_args=(--version "$K2_VERSION" --user "$K2_RUN_USER" --unit "${K2_UNIT_NAME}.service" --scope system)
	if [ -n "${K2_ROOT_HELPER_BIN:-}" ]; then
		[ -f "$K2_ROOT_HELPER_BIN" ] || die "root helper: K2_ROOT_HELPER_BIN is set but missing: $K2_ROOT_HELPER_BIN"
		rh_args+=(--file "$K2_ROOT_HELPER_BIN")
		ROOT_HELPER_SRC="$K2_ROOT_HELPER_BIN"
	fi
	log "installing K5's root helper v${K2_VERSION} (the release's install-root-helper.sh, verified) for ${K2_RUN_USER}"
	bash "$K5_ROOT_HELPER_INSTALLER" "${rh_args[@]}" </dev/null \
		|| die "install-root-helper.sh failed (output above) — provisioning stopped. Fix it and re-run provision-k5-server.sh (idempotent)."

	log "installing K5's daemon and k5 program v${K2_VERSION} (verified by the k5 program) for ${K2_RUN_USER}"
	runuser -u "$K2_RUN_USER" -- mkdir -p "$K2_HOME/.local/bin"
	runuser -u "$K2_RUN_USER" -- env -i HOME="$K2_HOME" USER="$K2_RUN_USER" LANG=C.UTF-8 LC_ALL=C \
		PATH="/usr/local/bin:/usr/bin:/bin" \
		"$K5_CLI_BIN" daemon install --manifest-url "$K5_MANIFEST_URL" --no-service \
		--bin-dir "$K2_HOME/.local/bin" </dev/null \
		|| die "the k5 program's daemon install failed (output above) — provisioning stopped. Nothing of the unit was written; re-run provision-k5-server.sh (idempotent)."
	local f
	for f in k2-daemon k5-cli; do
		[ -f "$K2_HOME/.local/bin/$f" ] && [ ! -L "$K2_HOME/.local/bin/$f" ] \
			|| die "daemon install reported success but $K2_HOME/.local/bin/$f is missing"
	done
}

# k5_is_shell_cli <file>: a copy of the shell command, as the root helper
# reads one (k2-root-proto cli_version_of): bash on line 1 and a version
# line in the first 30.
k5_is_shell_cli() {
	[ "$(head -n 1 "$1" 2>/dev/null)" = '#!/bin/bash' ] || return 1
	head -n 30 "$1" | grep -Eq '^(K2|K2SO)_CLI_VERSION='
}

# Step 5: /usr/local/bin/k5 is root's own copy of K5's command, and
# /usr/local/bin/k2 a link to it: what a server moved from K2 has too
# (0.47.7). Root and sudo run what is there, so it is never a file, or a
# link to a file, the daemon's user can rewrite (the k5 program beside the
# daemon is that user's). Nothing is fetched for it: root writes a
# placeholder at version 0.0.0, and the root helper (step 4, verified
# against its own keys) replaces it with the copy it carries, the same
# call the daemon makes after each boot to keep it current.
k5_install_command() {
	local k5="$K5_CLI_DIR/k5" k2="$K5_CLI_DIR/k2" to tmp out got
	local helper="${K2_INSTALL_ROOT:-}/usr/local/libexec/k2-root-helper"
	mkdir -p "$K5_CLI_DIR" || die "could not make $K5_CLI_DIR"
	# k2 first: a box that isn't a fresh one is refused before k5 changes.
	if [ -L "$k2" ]; then
		to="$(readlink "$k2")"
		case "$to" in
			"$k5"|/usr/local/bin/k5|k5) ;;
			*) die "$k2 is a link to $to, not to K5's command; move it aside and re-run" ;;
		esac
	elif [ -e "$k2" ]; then
		die "$k2 is here and is not a link to K5's command (K2's command?): this box isn't a fresh one. A K2 server moves with --from-k2 (docs/k5-server-move.md); else move it aside and re-run"
	fi
	if [ -L "$k5" ]; then
		to="$(readlink "$k5")"
		[ "${to##*/}" = k5-cli ] || die "$k5 is a link to $to, not to K5's program; move it aside and re-run"
	elif [ -e "$k5" ]; then
		{ [ -f "$k5" ] && k5_is_shell_cli "$k5"; } || die "$k5 is here and is not K5's command; move it aside and re-run"
	fi
	if [ -L "$k5" ] || [ ! -e "$k5" ]; then
		tmp="$(mktemp "$K5_CLI_DIR/.k5.new.XXXXXX")" || die "could not write in $K5_CLI_DIR"
		printf '%s\n' '#!/bin/bash' 'K2_CLI_VERSION="0.0.0"' \
			'echo "k5: the install did not finish; run provision-k5-server.sh again" >&2' 'exit 1' >"$tmp" \
			&& chmod 0755 "$tmp" && mv -f "$tmp" "$k5" \
			|| { rm -f "$tmp"; die "could not write $k5"; }
	fi
	out="$(runuser -u "$K2_RUN_USER" -- sudo -n "$helper" helper cli-refresh </dev/null 2>&1)" \
		|| die "the root helper could not put K5's command at $k5: ${out:-no answer}"
	got="$(sed -n -E 's/^K2_CLI_VERSION="?([^"]*)"?$/\1/p' "$k5" | head -n 1)"
	[ ! -L "$k5" ] && [ "$got" = "$K2_VERSION" ] \
		|| die "$k5 is at ${got:-no version}, not $K2_VERSION, after the root helper's refresh: $out"
	[ -L "$k2" ] || ln -s /usr/local/bin/k5 "$k2" || die "could not link $k2 to /usr/local/bin/k5"
	log "command: $k5 is root's copy of K5's command v$got; $k2 -> /usr/local/bin/k5"
}

# After readiness: both commands answer as the daemon user, at this release.
k5_check_command() {
	local c out
	for c in k5 k2; do
		out="$(runuser -u "$K2_RUN_USER" -- env -i HOME="$K2_HOME" USER="$K2_RUN_USER" LANG=C.UTF-8 \
			PATH="/usr/local/bin:/usr/bin:/bin" "$K5_CLI_DIR/$c" --version </dev/null 2>&1 || true)"
		case "$out" in
			*"$K2_VERSION"*) ;;
			*) die "$K5_CLI_DIR/$c --version as ${K2_RUN_USER} doesn't answer ${K2_VERSION}: ${out:-nothing}" ;;
		esac
	done
	log "command: k5 and k2 answer v${K2_VERSION}"
}
