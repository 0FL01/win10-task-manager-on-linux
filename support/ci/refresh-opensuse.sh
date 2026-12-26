#!/usr/bin/env bash
# Preserve the image's repository definitions and signature policy. Use the
# official origin only when a rolling mirror cannot provide complete metadata.

refresh_opensuse_repositories() {
    local repo_dir=${1:-/etc/zypp/repos.d}
    if zypper --non-interactive refresh --force; then
        return 0
    fi
    printf 'Repository refresh failed; retrying in 15 seconds.\n' >&2
    sleep 15
    if zypper --non-interactive refresh --force; then
        return 0
    fi

    local file repo
    local -a candidates=()
    local section='^[[:space:]]*\[repo-oss\][[:space:]]*$'
    local baseurl='^[[:space:]]*baseurl[[:space:]]*='
    local default_baseurl='^[[:space:]]*baseurl[[:space:]]*=[[:space:]]*https?://download\.opensuse\.org/tumbleweed/repo/oss/?[[:space:]]*$'
    for file in "$repo_dir"/*.repo; do
        if [[ -f $file ]] && grep -Eq "$section" "$file"; then
            candidates+=("$file")
        fi
    done
    if [[ ${#candidates[@]} != 1 ]]; then
        printf 'Cannot safely identify the original Tumbleweed repo-oss.\n' >&2
        return 1
    fi
    repo=${candidates[0]}
    # Do not edit symlinks, service-generated repositories, custom URLs or
    # files containing multiple repo sections / alternative mirror sources.
    if [[ -L $repo ]] ||
        [[ $(grep -Ec '^[[:space:]]*\[' "$repo") != 1 ]] ||
        [[ $(grep -Ec "$baseurl" "$repo") != 1 ]] ||
        ! grep -Eq "$default_baseurl" "$repo" ||
        grep -Eq '^[[:space:]]*(service|mirrorlist|metalink)[[:space:]]*=[[:space:]]*[^[:space:]#;]' "$repo"; then
        printf 'Unexpected repo-oss definition; refusing to replace its URL.\n' >&2
        return 1
    fi
    printf 'Repository refresh still incomplete; retrying repo-oss at the official HTTPS origin.\n' >&2
    sed -E -i "s|$default_baseurl|baseurl=https://downloadcontent.opensuse.org/tumbleweed/repo/oss/|" "$repo" || return
    zypper --non-interactive refresh --force
}
