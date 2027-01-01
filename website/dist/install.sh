#!/bin/sh
# Zia installer for Linux (glibc) and macOS (Apple Silicon).
# Usage: sh install.sh [vX.Y.Z]
# Optional: ZIA_INSTALL_DIR and ZIA_VERSION.
set -eu

die() { printf 'zia: %s\n' "$*" >&2; exit 1; }

main() {
  [ "$#" -le 1 ] || die "usage: sh install.sh [vX.Y.Z]"
  for cmd in curl tar mktemp uname grep; do
    command -v "$cmd" >/dev/null 2>&1 || die "required command not found: $cmd"
  done

  case "$(uname -s):$(uname -m)" in
    Linux:x86_64|Linux:amd64) target=x86_64-unknown-linux-gnu ;;
    Linux:aarch64|Linux:arm64) target=aarch64-unknown-linux-gnu ;;
    Darwin:arm64|Darwin:aarch64) target=aarch64-apple-darwin ;;
    Darwin:x86_64) die "no Intel macOS binary is available; see https://spellsaif.github.io/zia/docs/#installation" ;;
    *) die "unsupported OS/architecture; see https://spellsaif.github.io/zia/docs/#installation" ;;
  esac
  if [ "$(uname -s)" = Linux ] && ! (getconf GNU_LIBC_VERSION 2>/dev/null | grep -q '^glibc '); then
    die "official Linux binaries require glibc (not musl/Alpine)"
  fi
  if command -v sha256sum >/dev/null 2>&1; then
    hash_tool=sha256sum
  elif command -v shasum >/dev/null 2>&1; then
    hash_tool=shasum
  else
    die "sha256sum or shasum is required"
  fi

  repo=https://github.com/spellsaif/zia
  version=${1:-${ZIA_VERSION:-latest}}
  if [ "$version" = latest ]; then
    effective=$(curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 -o /dev/null -w '%{url_effective}' "$repo/releases/latest") || die "could not resolve latest release"
    case "$effective" in
      "$repo/releases/tag/"*) version=${effective#"$repo/releases/tag/"} ;;
      *) die "unexpected latest release URL" ;;
    esac
  fi
  printf '%s\n' "$version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([.-][A-Za-z0-9.-]+)?$' || die "invalid version: $version (expected vX.Y.Z)"

  install_dir=${ZIA_INSTALL_DIR:-"$HOME/.local/bin"}
  case "$install_dir" in /*) ;; *) die "ZIA_INSTALL_DIR must be an absolute path" ;; esac
  asset="zia-$target.tar.gz"
  base="$repo/releases/download/$version"
  tmp=$(mktemp -d) || die "could not create temporary directory"
  stage=
  cleanup() {
    [ -z "$stage" ] || rm -f -- "$stage"
    rm -rf -- "$tmp"
  }
  trap cleanup EXIT
  trap 'exit 1' HUP INT TERM

  printf 'Installing Zia %s (%s)\n' "$version" "$target"
  curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 -o "$tmp/$asset" "$base/$asset" || die "release archive download failed"
  curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 -o "$tmp/$asset.sha256" "$base/$asset.sha256" || die "checksum download failed"
  read -r expected rest < "$tmp/$asset.sha256" || die "invalid checksum file"
  printf '%s\n' "$expected" | grep -Eq '^[0-9a-fA-F]{64}$' || die "invalid SHA-256 checksum"
  expected=$(printf '%s' "$expected" | tr 'A-F' 'a-f')
  if [ "$hash_tool" = sha256sum ]; then
    output=$(sha256sum "$tmp/$asset") || die "could not hash archive"
  else
    output=$(shasum -a 256 "$tmp/$asset") || die "could not hash archive"
  fi
  actual=${output%% *}
  [ "$actual" = "$expected" ] || die "SHA-256 verification failed; nothing installed"

  members=$(tar -tzf "$tmp/$asset") || die "invalid archive"
  [ "$members" = zia ] || die "unexpected archive contents"
  mkdir -p -- "$install_dir"
  [ ! -d "$install_dir/zia" ] || die "$install_dir/zia is a directory"
  stage=$(mktemp "$install_dir/.zia-install.XXXXXXXX") || die "could not create staging file"
  tar -xOzf "$tmp/$asset" zia > "$stage" || die "could not extract binary"
  [ -s "$stage" ] || die "empty binary"
  chmod 755 "$stage"
  mv -f -- "$stage" "$install_dir/zia"
  stage=

  printf 'Installed: %s/zia\n' "$install_dir"
  "$install_dir/zia" --version
  case ":${PATH:-}:" in
    *":$install_dir:"*) ;;
    *) printf '\nAdd %s to your PATH to run zia from anywhere.\n' "$install_dir"
       printf 'For this session (POSIX shells): export PATH="%s:$PATH"\n' "$install_dir" ;;
  esac
}

main "$@"
