#!/bin/sh
# Makes what a release has, in dist/. The workflow release.yml runs this, and
# the same can be done by hand:
#
#   ./dist.sh omni       omni with all it needs inside, for any Linux
#   ./dist.sh omniterm   omniterm for this system and all that are not older
#   ./dist.sh sums       the checksums of both
#
# omni needs a C compiler for musl (musl-gcc) and the target of Rust for it. On
# a system without Rust `./dist.sh rust` gets the version that releases are made
# with, and `./dist.sh tag v0.1.0` tells whether the tag fits Cargo.toml.
set -eu
unset CDPATH

rust=1.101.0
rustup=1.29.4
rustup_sum=dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13

PATH=$PATH:${CARGO_HOME:-$HOME/.cargo}/bin
cd -P "$(dirname "$0")"

fail() {
    printf 'dist.sh: %s\n' "$*" >&2
    exit 1
}

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
machine=$(uname -m)-linux
built=${CARGO_TARGET_DIR:-target}
# names of functions are of no use to who installs it, and take a third of it
export CARGO_PROFILE_RELEASE_STRIP=symbols

# The licences of all that is inside: each asks to go with the program. A text
# that has been already is only named.
notices() (
    seen=$(mktemp)
    trap 'rm -f "${seen:?}"' EXIT
    printf 'What is inside of %s %s besides its own code.\n' "$1" "$version"
    cargo tree --locked -p "$1" --target "$2" -e normal,no-proc-macro --prefix none \
        --format '{p}|{l}' | sed 's/ (\*)$//' | sort -u |
        while IFS='|' read -r package licence; do
            case $package in *"($PWD"*) continue ;; esac
            name=${package%% *}
            rest=${package#* v}
            printf '\n======== %s %s: %s\n' "$name" "${rest%% *}" "$licence"
            for text in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$name-${rest%% *}"/*; do
                case ${text##*/} in
                    LICEN[CS]E* | licen[cs]e* | COPYING* | COPYRIGHT* | NOTICE*) ;;
                    *) continue ;;
                esac
                [ -f "$text" ] || continue
                sum=$(sha256sum <"$text")
                if known=$(grep "^${sum%% *}" "$seen"); then
                    printf '\nThe same text as in %s\n' "${known#* }"
                else
                    printf '%s %s: %s\n' "${sum%% *}" "$name" "${text##*/}" >>"$seen"
                    printf '\n-------- %s\n\n' "${text##*/}"
                    cat "$text"
                fi
            done
        done
)

# pack NAME TARGET
pack() {
    cargo build --release --locked -p "$1" --target "$2"
    inside=$built/dist/$1
    rm -rf "${inside:?}"
    mkdir -p "$inside" dist
    cp "$built/$2/release/$1" LICENSE "$inside"
    notices "$1" "$2" >"$inside/THIRD-PARTY.txt"
    # the standard library, and musl with it
    copyright=$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html
    [ ! -f "$copyright" ] || cp "$copyright" "$inside/RUST-COPYRIGHT.html"
    chmod 755 "$inside/$1"
    archive=dist/$1-$version-$machine.tar.gz
    (cd "$inside" && tar --sort=name --owner=0 --group=0 --numeric-owner --mode=u+rw,go+r-w -cf - -- *) |
        gzip -9n >"$archive"
    ls -l "$archive"
}

musl=$(uname -m)-unknown-linux-musl

case ${1:-} in
    rust)
        from=https://static.rust-lang.org/rustup/archive/$rustup/x86_64-unknown-linux-gnu
        init=$(mktemp -d)/rustup-init
        curl -fsSL --proto '=https' -o "$init" "$from/rustup-init"
        echo "$rustup_sum  $init" | sha256sum -c -
        chmod +x "$init"
        "$init" -y --no-modify-path --profile minimal --default-toolchain "$rust" --target "$musl"
        ;;
    tag)
        [ "${2:-}" = "v$version" ] || fail "метка ${2:-} не подходит: в Cargo.toml версия $version"
        ;;
    omni)
        pack omni "$musl"
        # a program that needs a library would not be for any Linux
        ! readelf -d "$built/$musl/release/omni" | grep NEEDED || fail "omni не статический"
        ;;
    omniterm)
        pack omniterm "$(uname -m)-unknown-linux-gnu"
        ;;
    sums)
        cd dist
        for name in omni omniterm; do
            [ -f "$name-$version-$machine.tar.gz" ] || fail "нет архива $name $version"
        done
        sha256sum -- *"-$version-$machine.tar.gz" >SHA256SUMS
        cat SHA256SUMS
        ;;
    *) fail "что сделать: omni, omniterm, sums, rust или tag" ;;
esac
