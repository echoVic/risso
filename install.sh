#!/usr/bin/env sh
set -eu

repo="${RISSO_REPO:-${ORCA_REPO:-echoVic/risso}}"
version="${RISSO_VERSION:-${ORCA_VERSION:-latest}}"
# Both modes use the same prompt-free installer.
non_interactive="${RISSO_NON_INTERACTIVE-${ORCA_NON_INTERACTIVE-}}"
INSTALL_DIR="${INSTALL_DIR:-$HOME/.local/bin}"

say() {
  printf '%s\n' "$*"
}

err() {
  printf 'risso install: %s\n' "$*" >&2
}

need_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    err "missing required command: $1"
    exit 1
  fi
}

detect_target() {
  os="$(uname -s)"
  arch="$(uname -m)"

  case "$os" in
    Darwin) os_part="apple-darwin" ;;
    Linux) os_part="unknown-linux-gnu" ;;
    *)
      err "unsupported operating system: $os"
      exit 1
      ;;
  esac

  case "$arch" in
    arm64|aarch64) arch_part="aarch64" ;;
    x86_64|amd64) arch_part="x86_64" ;;
    *)
      err "unsupported architecture: $arch"
      exit 1
      ;;
  esac

  printf '%s-%s' "$arch_part" "$os_part"
}

download() {
  url="$1"
  out="$2"

  if command -v curl >/dev/null 2>&1; then
    status_file="${out}.http-status"
    error_file="${out}.curl-error"
    if curl -sSL -w '%{http_code}' "$url" -o "$out" >"$status_file" 2>"$error_file"; then
      status=0
    else
      status=$?
    fi
    http_status="$(cat "$status_file" 2>/dev/null || :)"
    if [ "$http_status" != 404 ] && [ -s "$error_file" ]; then cat "$error_file" >&2; fi
    rm -f "$status_file" "$error_file"
    case "$http_status" in
      2??)
        if [ "$status" -eq 0 ]; then return 0; fi
        err "download failed for $url (curl exit $status after HTTP $http_status)"
        return 1
        ;;
      404) return 2 ;;
    esac
    if [ "$http_status" != 000 ] && [ -n "$http_status" ]; then
      err "download failed for $url (HTTP status $http_status)"
    else
      err "download failed for $url (curl exit $status; no HTTP status)"
    fi
    return 1
  elif command -v wget >/dev/null 2>&1; then
    response_file="${out}.wget-response"
    if wget --server-response "$url" -O "$out" > /dev/null 2>"$response_file"; then
      status=0
    else
      status=$?
    fi
    http_status="$(awk '/^[[:space:]]*HTTP\// { status=$2 } END { print status }' "$response_file")"
    if [ "$status" -ne 0 ] && [ "$http_status" != 404 ] && [ -s "$response_file" ]; then cat "$response_file" >&2; fi
    rm -f "$response_file"
    case "$http_status" in
      2??)
        if [ "$status" -eq 0 ]; then return 0; fi
        err "download failed for $url (wget exit $status after HTTP $http_status)"
        return 1
        ;;
      404) return 2 ;;
    esac
    if [ -n "$http_status" ]; then
      err "download failed for $url (HTTP status $http_status)"
    else
      err "download failed for $url (wget exit $status; no HTTP status)"
    fi
    return 1
  else
    err "missing required command: curl or wget"
    return 1
  fi
}

sha256_file() {
  file="$1"
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$file" | awk '{print $1}'
  elif command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$file" | awk '{print $1}'
  else
    err "missing required command: shasum or sha256sum"
    exit 1
  fi
}

version_path() {
  if [ "$version" = "latest" ]; then
    printf 'latest/download'
  else
    case "$version" in
      v*) printf 'download/%s' "$version" ;;
      *) printf 'download/v%s' "$version" ;;
    esac
  fi
}

replace_file() {
  if [ -d "$2" ] && [ ! -L "$2" ]; then
    err "cannot replace directory: $2"
    return 1
  fi
  # Replace a symlink itself even when it points to a directory.
  case "$target" in
    *-apple-darwin) mv -fh "$1" "$2" ;;
    *) mv -fT "$1" "$2" ;;
  esac
}

orca_version() {
  [ -f "$1" ] || return 0
  "$1" --version </dev/null 2>/dev/null | awk 'NR == 1 { print }'
}

install_orca_alias() {
  [ "${RISSO_NO_ORCA_ALIAS-}" != 1 ] || return 0
  if [ -e "$alias_path" ] || [ -L "$alias_path" ]; then
    if [ -L "$alias_path" ] && [ "$alias_path" -ef "$install_path" ]; then
      :
    else
      case "$(orca_version "$alias_path")" in
        "orca 0."*|"risso "*) ;;
        *) say "Left existing command at ${alias_path} in place."; return 0 ;;
      esac
    fi
  else
    case "$(orca_version "$(command -v orca || :)")" in
      "orca 0."*) ;;
      *) return 0 ;;
    esac
  fi

  alias_dir="$(mktemp -d "${INSTALL_DIR}/.risso-alias.XXXXXX")"
  ln -s risso "$alias_dir/orca"
  replace_file "$alias_dir/orca" "$alias_path"
  say "Installed Orca alias at ${alias_path}. Set RISSO_NO_ORCA_ALIAS=1 to skip it."
}

main() {
  need_cmd uname
  need_cmd tar
  need_cmd awk
  need_cmd mktemp

  target="$(detect_target)"
  binary=risso
  archive="${binary}-${target}.tar.gz"
  release_path="$(version_path)"
  base_url="https://github.com/${repo}/releases/${release_path}"
  tmp_dir="$(mktemp -d)"

  staged_binary=""
  alias_dir=""
  cleanup() {
    rm -rf "$tmp_dir"
    if [ -n "$staged_binary" ]; then rm -f "$staged_binary"; fi
    if [ -n "$alias_dir" ]; then rm -rf "$alias_dir"; fi
  }
  trap cleanup EXIT
  trap 'exit 1' INT TERM

  say "Installing Risso for ${target}"
  say "Downloading ${base_url}/${archive}"
  if download "${base_url}/${archive}" "${tmp_dir}/${archive}"; then
    :
  elif [ "$?" -eq 2 ]; then
    risso_archive="$archive"
    binary=orca
    archive="${binary}-${target}.tar.gz"
    say "Downloading legacy archive ${base_url}/${archive}"
    if download "${base_url}/${archive}" "${tmp_dir}/${archive}"; then
      :
    elif [ "$?" -eq 2 ]; then
      err "No release archives for version ${version}: ${risso_archive} and ${archive} returned HTTP 404."
      exit 1
    else
      err "could not download ${archive}"
      exit 1
    fi
  else
    exit 1
  fi
  checksum="${archive}.sha256"
  if ! download "${base_url}/${checksum}" "${tmp_dir}/${checksum}"; then
    err "could not download ${checksum}"
    exit 1
  fi

  expected="$(awk '{print $1}' "${tmp_dir}/${checksum}")"
  actual="$(sha256_file "${tmp_dir}/${archive}")"

  if [ "$expected" != "$actual" ]; then
    err "checksum mismatch for ${archive}"
    err "expected: ${expected}"
    err "actual:   ${actual}"
    exit 1
  fi

  mkdir -p "$INSTALL_DIR"
  tar -xzf "${tmp_dir}/${archive}" -C "$tmp_dir"

  if [ ! -f "${tmp_dir}/${binary}" ]; then
    err "archive did not contain ${binary} binary"
    exit 1
  fi

  install_path="${INSTALL_DIR}/${binary}"
  staged_binary="$(mktemp "${INSTALL_DIR}/.${binary}.XXXXXX")"
  cp "${tmp_dir}/${binary}" "$staged_binary"
  chmod 755 "$staged_binary"
  replace_file "$staged_binary" "$install_path"
  staged_binary=""

  if [ "$binary" = risso ]; then
    alias_path="${INSTALL_DIR}/orca"
    install_orca_alias
    if old_orca="$(command -v orca)" && [ "$old_orca" != "$alias_path" ]; then
      old_version="$(orca_version "$old_orca")"
      case "$old_version" in
        "orca 0."*) say "${old_orca} still runs older Orca (${old_version})." ;;
      esac
    fi
  fi

  say "Installed ${install_path}"

  case ":$PATH:" in
    *":$INSTALL_DIR:"*) ;;
    *)
      say "Add ${INSTALL_DIR} to your PATH to run ${binary} from any directory."
      ;;
  esac

  if [ "$non_interactive" = 1 ]; then
    "$install_path" --version </dev/null || :
  else
    "$install_path" --version || :
  fi
}

main "$@"
