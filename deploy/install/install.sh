#!/bin/sh
# Installs xherd on Linux or macOS (R-1313):
#
#   curl -fsSL https://github.com/xionjames/xherd/releases/latest/download/install.sh | sh
#
# It downloads the release archive for this computer, checks its sha256 and
# puts `xherd` in ~/.local/bin. It never asks for root.
#
# XHERD_INSTALL_VERSION=0.9.0 installs another release,
# XHERD_INSTALL_DIR=/some/dir installs somewhere else:
#
#   curl -fsSL …/install.sh | XHERD_INSTALL_DIR="$HOME/bin" sh

set -eu
unset CDPATH

# The release workflow writes its tag's version on this line.
version='@VERSION@'

releases=https://github.com/xionjames/xherd/releases/download

say() { printf 'xherd: %s\n' "$1" >&2; }
die() {
	say "$1"
	exit 1
}

have() { command -v "$1" >/dev/null 2>&1; }

detect_target() {
	system=$(uname -s) || die "could not tell which system this is"
	machine=$(uname -m) || die "could not tell which processor this is"
	case $system in
	Linux) system=unknown-linux-musl ;;
	Darwin) system=apple-darwin ;;
	*) die "no build for $system: xherd runs on Linux and macOS (on Windows, use WSL2)" ;;
	esac
	case $machine in
	x86_64 | amd64) machine=x86_64 ;;
	aarch64 | arm64) machine=aarch64 ;;
	*) die "no build for $machine: xherd is built for x86_64 and arm64" ;;
	esac
	target=$machine-$system
}

choose_version() {
	version=${XHERD_INSTALL_VERSION:-$version}
	case $version in
	@*) die "this copy of the script has no version: set XHERD_INSTALL_VERSION" ;;
	esac
	version=${version#v}
	case $version in
	'' | *[!0-9A-Za-z.-]*) die "not a version: $version" ;;
	esac
}

# Everything that can be refused is refused here, before any download.
prepare_dir() {
	dir=${XHERD_INSTALL_DIR:-}
	if [ -z "$dir" ]; then
		[ -n "${HOME:-}" ] || die "HOME is not set: set XHERD_INSTALL_DIR"
		dir=$HOME/.local/bin
	fi
	case $dir in
	/*) ;;
	*) dir=$PWD/$dir ;;
	esac
	mkdir -p "$dir" || die "could not create $dir"
	[ -w "$dir" ] || die "cannot write to $dir: set XHERD_INSTALL_DIR to a folder of yours"
	[ ! -d "$dir/xherd" ] || die "$dir/xherd is a directory"
}

choose_tools() {
	if have curl; then
		fetcher=curl
	elif have wget; then
		fetcher=wget
	else
		die "curl or wget is needed"
	fi
	if have sha256sum; then
		hasher=sha256sum
	elif have shasum; then
		hasher=shasum
	else
		die "sha256sum or shasum is needed to check the download"
	fi
}

# download <url> <file>
download() {
	case $fetcher in
	curl) curl -fsSL --proto '=https' -o "$2" "$1" || die "download failed: $1" ;;
	wget) wget -q -O "$2" "$1" || die "download failed: $1" ;;
	esac
}

# verify <file> <sum file>
verify() {
	want=
	read -r want _ <"$2" || [ -n "$want" ] || die "the checksum file is empty"
	case $want in
	*[!0-9a-f]*) die "the checksum file does not hold a sha256" ;;
	esac
	[ "${#want}" -eq 64 ] || die "the checksum file does not hold a sha256"
	case $hasher in
	sha256sum) got=$(sha256sum "$1") || die "could not compute the checksum" ;;
	shasum) got=$(shasum -a 256 "$1") || die "could not compute the checksum" ;;
	esac
	[ "${got%% *}" = "$want" ] || die "checksum mismatch: the download is damaged"
}

cleanup() {
	rm -rf "$tmp"
	if [ -n "$new" ]; then
		rm -f "$new"
	fi
}

main() {
	detect_target
	choose_version
	choose_tools
	prepare_dir

	new=
	tmp=$(mktemp -d) || die "could not create a temporary folder"
	trap cleanup EXIT
	trap 'exit 1' HUP INT TERM

	name=xherd-$version-$target
	url=$releases/v$version/$name.tar.gz
	say "downloading xherd $version for $target"
	download "$url" "$tmp/$name.tar.gz"
	download "$url.sha256" "$tmp/$name.tar.gz.sha256"
	verify "$tmp/$name.tar.gz" "$tmp/$name.tar.gz.sha256"
	tar -xzf "$tmp/$name.tar.gz" -C "$tmp" || die "could not unpack the archive"

	# Copied beside the old binary first, so `mv` replaces it in one step.
	new=$dir/.xherd.new.$$
	cp "$tmp/$name/xherd" "$new" || die "could not write to $dir"
	chmod 755 "$new" || die "could not make xherd executable"
	mv -f "$new" "$dir/xherd" || die "could not replace $dir/xherd"
	say "installed xherd $version in $dir/xherd"
}

# In braces, so that a script cut off in the download runs nothing.
{ main "$@"; }
