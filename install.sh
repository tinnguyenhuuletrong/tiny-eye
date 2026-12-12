#!/bin/sh
# Install tiny-eye from a GitHub release: the binary (web UI embedded) and the pinned DuckDB
# extensions it loads, so it runs offline. No root, no build tools.
#
#   curl -fsSL https://raw.githubusercontent.com/tinnguyenhuuletrong/tiny-eye/main/install.sh | sh
#   curl -fsSL .../install.sh | sh -s -- --version v0.1.0 --dir /opt/tiny-eye
#
# Options (or environment variables):
#   --version <tag>   TINY_EYE_VERSION       release tag, e.g. v0.1.0 (default: the latest release;
#                                            before the first full release, the newest pre-release)
#   --dir <dir>       TINY_EYE_INSTALL_DIR   install directory: new, empty, or an earlier install
#                                            (default: ~/.tiny-eye)
#   (TINY_EYE_DOWNLOAD_URL replaces the release URL, e.g. for a mirror: files are read from <url>/<file>)
#
# Downloads tiny-eye-<os>-<arch>.tar.gz and SHA256SUMS from the release, checks the checksum, then
# writes <dir>/tiny-eye, <dir>/duckdb_ext/, LICENSE and README.md, and <dir>/dashboards/ only when
# it does not exist yet (dashboards are yours to edit). Nothing else in <dir> is touched, so a
# ./data directory next to it survives an upgrade.
#
# Everything is inside main(), which runs on the last line: a download cut short runs nothing.

set -eu

REPO="tinnguyenhuuletrong/tiny-eye"
PROTO="=https" # curl and wget: HTTPS only, redirects too (a TINY_EYE_DOWNLOAD_URL of http://... allows HTTP)
USAGE="usage: install.sh [--version <tag>] [--dir <dir>]   (default: the latest release into ~/.tiny-eye)"

say() { printf '%s\n' "$*" >&2; }
die() { say "install.sh: $*"; exit 1; }

# fetch <url> <file>: curl or wget, failing on HTTP errors.
fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl --proto "$PROTO" --proto-redir "$PROTO" -fsSL -o "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then
    # --https-only keeps redirects on HTTPS too (a wget without it fails rather than downgrade).
    if [ "$PROTO" = "=https" ]; then
      wget -q --https-only -O "$2" "$1"
    else
      wget -q -O "$2" "$1"
    fi
  else
    die "needs curl or wget"
  fi
}

# The newest release's tag, pre-releases included (GitHub's /releases/latest skips them, so it
# does not exist before the first full release). Prints nothing if there is none.
newest_tag() {
  fetch "https://api.github.com/repos/$REPO/releases?per_page=1" "$1" || return 1
  sed -n 's/^ *"tag_name": *"\(v[0-9][A-Za-z0-9.+-]*\)".*/\1/p' "$1" | head -n 1
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d' ' -f1
  else
    die "needs sha256sum or shasum to check the download"
  fi
}

platform() {
  os=$(uname -s)
  arch=$(uname -m)
  case "$os" in
    Linux) os=linux ;;
    Darwin) os=darwin ;;
    *) die "no prebuilt binary for $os; use the container image or build from source (see the installation docs)" ;;
  esac
  case "$arch" in
    x86_64 | amd64) arch=amd64 ;;
    aarch64 | arm64) arch=arm64 ;;
    *) die "no prebuilt binary for $arch; use the container image or build from source" ;;
  esac
  # A shell running under Rosetta reports x86_64 on Apple silicon.
  if [ "$os" = darwin ] && [ "$arch" = amd64 ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then
    arch=arm64
  fi
  case "$os-$arch" in
    linux-amd64 | linux-arm64 | darwin-arm64) ;;
    *) die "no prebuilt binary for $os-$arch (Intel Macs: use the container image or build from source)" ;;
  esac
  echo "$os-$arch"
}

main() {
  version="${TINY_EYE_VERSION:-}"
  dir="${TINY_EYE_INSTALL_DIR:-}"
  while [ $# -gt 0 ]; do
    case "$1" in
      --version) [ $# -ge 2 ] || die "--version needs a value"; version="$2"; shift 2 ;;
      --dir) [ $# -ge 2 ] || die "--dir needs a value"; dir="$2"; shift 2 ;;
      -h | --help) say "$USAGE"; return 0 ;;
      *) die "unknown option $1; $USAGE" ;;
    esac
  done
  if [ -z "$dir" ]; then
    [ -n "${HOME:-}" ] || die "HOME is not set; pass --dir"
    dir="$HOME/.tiny-eye"
  fi
  case "$version" in
    "" | v[0-9]*) ;;
    *) die "--version takes a release tag such as v0.1.0, not '$version'" ;;
  esac
  case "$version" in
    *[!A-Za-z0-9.+-]*) die "--version '$version' has characters a release tag does not" ;;
  esac

  plat=$(platform)
  name="tiny-eye-$plat"
  if [ -n "${TINY_EYE_DOWNLOAD_URL:-}" ]; then
    url="${TINY_EYE_DOWNLOAD_URL%/}"
    case "$url" in http://*) PROTO="=http,https" ;; esac
  elif [ -n "$version" ]; then
    url="https://github.com/$REPO/releases/download/$version"
  else
    url="https://github.com/$REPO/releases/latest/download"
  fi

  tmp=$(mktemp -d 2>/dev/null || mktemp -d -t tiny-eye)
  trap 'rm -rf "$tmp"' EXIT
  trap 'exit 1' INT TERM

  say "downloading $url/$name.tar.gz"
  if ! fetch "$url/$name.tar.gz" "$tmp/$name.tar.gz" 2>/dev/null; then
    # No full release yet: take the newest pre-release instead.
    if [ -z "$version" ] && [ -z "${TINY_EYE_DOWNLOAD_URL:-}" ] && version=$(newest_tag "$tmp/releases.json") && [ -n "$version" ]; then
      url="https://github.com/$REPO/releases/download/$version"
      say "no full release yet; downloading the newest pre-release, $version"
      fetch "$url/$name.tar.gz" "$tmp/$name.tar.gz" || die "download failed: $url/$name.tar.gz"
    else
      die "download failed: $url/$name.tar.gz"
    fi
  fi
  fetch "$url/SHA256SUMS" "$tmp/SHA256SUMS" || die "download failed: $url/SHA256SUMS"
  want=$(awk -v f="$name.tar.gz" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
  [ -n "$want" ] || die "SHA256SUMS has no entry for $name.tar.gz"
  got=$(sha256 "$tmp/$name.tar.gz")
  [ "$got" = "$want" ] || die "checksum mismatch for $name.tar.gz: expected $want, got $got"
  say "checksum ok ($got)"

  mkdir "$tmp/x"
  tar -xzf "$tmp/$name.tar.gz" -C "$tmp/x"
  src="$tmp/x/$name"
  [ -f "$src/tiny-eye" ] && [ -d "$src/duckdb_ext" ] || die "unexpected archive layout (no $name/tiny-eye)"
  # Run the new binary before touching <dir>: one that cannot start here never replaces a working install.
  chmod 755 "$src/tiny-eye"
  installed=$("$src/tiny-eye" --version) ||
    die "the binary does not start on this system (Linux needs glibc 2.35 or newer); nothing was changed; use the container image instead"

  # Files are written into <dir> itself: never into a directory that holds something else.
  if [ -d "$dir" ] && [ ! -f "$dir/tiny-eye" ] && [ -n "$(ls -A "$dir")" ]; then
    die "$dir is not empty and holds no tiny-eye install; pick a new or empty --dir"
  fi
  mkdir -p "$dir" || die "cannot create $dir"
  [ -w "$dir" ] || die "$dir is not writable; pick another --dir"
  dir=$(cd "$dir" && pwd)
  # Replace the binary with a rename (a running copy keeps its file), then the extensions.
  cp "$src/tiny-eye" "$dir/.tiny-eye.new"
  chmod 755 "$dir/.tiny-eye.new"
  mv -f "$dir/.tiny-eye.new" "$dir/tiny-eye"
  rm -rf "$dir/duckdb_ext.new"
  cp -R "$src/duckdb_ext" "$dir/duckdb_ext.new"
  rm -rf "$dir/duckdb_ext"
  mv "$dir/duckdb_ext.new" "$dir/duckdb_ext"
  cp "$src/LICENSE" "$src/README.md" "$dir/"
  if [ ! -e "$dir/dashboards" ]; then
    cp -R "$src/dashboards" "$dir/dashboards"
  fi

  say ""
  say "installed $installed into $dir"
  say ""
  say "start it (data goes to ./data under the directory you start it from):"
  say "  cd $dir && ./tiny-eye"
  say "then open http://127.0.0.1:7070"
  case ":${PATH:-}:" in
    *":$dir:"*) ;;
    *) say "" && say "to run it from anywhere, add $dir to your PATH or link it: ln -s $dir/tiny-eye ~/.local/bin/" ;;
  esac
}

main "$@"
