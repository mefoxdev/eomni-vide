#!/bin/sh
# Builds omni and omniterm here and installs them for one person, without root.
#
# What was installed is written down in PREFIX/share/omni/installed: what each
# file was, and its name. A file that is not in this list, or is not the same
# any more, belongs to somebody else and is not touched.
set -eu
unset CDPATH

usage() {
    cat <<'END'
./install.sh            собрать и установить omni и omniterm
./install.sh --remove   удалить то, что было так установлено

  --prefix ПАПКА   куда ставить; обычно это ~/.local,
                   и программы попадают в ~/.local/bin
  --no-build       взять уже собранное из target/release

Команда term добавляется, только если это имя свободно.
END
}

say() { printf '%s\n' "$*"; }
fail() {
    printf 'install.sh: %s\n' "$*" >&2
    exit 1
}

prefix=${HOME:-}/.local
does_remove= builds=yes
while [ $# -gt 0 ]; do
    case $1 in
        --prefix)
            [ $# -gt 1 ] && [ -n "$2" ] || fail "после --prefix нужна папка"
            prefix=$2
            shift
            ;;
        --prefix=?*) prefix=${1#--prefix=} ;;
        --remove) does_remove=yes ;;
        --no-build) builds= ;;
        -h | --help)
            usage
            exit
            ;;
        *)
            usage >&2
            fail "нет такого ключа: $1"
            ;;
    esac
    shift
done
case $prefix in
    /*) ;;
    *) prefix=$PWD/$prefix ;;
esac
bin=$prefix/bin
own=$prefix/share/omni
list=$own/installed

# The functions run in shells of their own, in round brackets: else their
# variables would be those of the whole script.

# What is at this path now: a checksum, or where a link leads. Nothing: there
# is nothing, or it is of a kind that is never installed.
mark() (
    if [ -L "$1" ]; then
        printf -- '->%s\n' "$(readlink "$1")"
    elif [ -f "$1" ]; then
        sum=$(sha256sum <"$1")
        say "${sum%% *}"
    fi
)

is_there() { [ -e "$1" ] || [ -L "$1" ]; }

# Whether bin/$1 is what was installed here.
is_ours() (
    is_there "$bin/$1" && [ -f "$list" ] || exit 1
    now=$(mark "$bin/$1")
    while read -r then name; do
        [ "$name" = "bin/$1" ] && [ "$then" = "$now" ] && exit 0
    done <"$list"
    exit 1
)

# Another program of this name in PATH, if there is one. A link to omni is no
# other one: the shells of omni have such a term.
other() (
    here=$(cd -P "$bin" && pwd)
    rest=$PATH:
    while [ -n "$rest" ]; do
        dir=${rest%%:*}
        rest=${rest#*:}
        file=${dir:-.}/$1
        [ -f "$file" ] && [ -x "$file" ] || continue
        [ "$(cd -P "${dir:-.}" && pwd)" != "$here" ] || continue
        case $(readlink "$file") in omni | */omni) continue ;; esac
        say "$file"
        exit
    done
)

if [ -n "$does_remove" ]; then
    if [ ! -f "$list" ]; then
        say "В $prefix ничего не установлено этим способом."
        exit
    fi
    for name in term omniterm omni; do
        if is_ours "$name"; then
            rm -f "$bin/$name"
            say "Удалено: $bin/$name"
        elif is_there "$bin/$name"; then
            say "Не тронуто, это другой файл: $bin/$name"
        fi
    done
    rm -f "$list"
    rmdir "$own" 2>/dev/null || :
    say "Открытые окна и сессии работают дальше."
    for left in "${XDG_CONFIG_HOME:-$HOME/.config}/omni" "${XDG_DATA_HOME:-$HOME/.local/share}/omni/find"; do
        [ ! -d "$left" ] || say "Осталось: $left"
    done
    exit 0
fi

cd -P "$(dirname "$0")"
built=${CARGO_TARGET_DIR:-target}/release
if [ -n "$builds" ]; then
    command -v cargo >/dev/null || fail "для сборки нужен Rust, а команды cargo нет"
    cargo build --release --locked -p omni -p omniterm
fi
for name in omni omniterm; do
    [ -f "$built/$name" ] || fail "нет $built/$name: сначала соберите его, без --no-build"
    # nothing is done at all before all of it can be
    if is_there "$bin/$name" && ! is_ours "$name" &&
        [ "$(mark "$bin/$name")" != "$(mark "$built/$name")" ]; then
        fail "$bin/$name уже есть, и поставлен он не отсюда. Ничего не изменено"
    fi
done

mkdir -p "$bin" "$own"
new=$bin/.omni-new.$$
trap 'rm -f "$new"' EXIT
trap 'exit 1' HUP INT TERM
for name in omni omniterm; do
    # a running program keeps its file, and nobody sees half of the new one
    cp "$built/$name" "$new"
    chmod 755 "$new"
    mv -f "$new" "$bin/$name"
done

taken=$(other term)
if is_there "$bin/term" && ! is_ours term && [ "$(mark "$bin/term")" != "->omni" ]; then
    taken=$bin/term
elif [ -n "$taken" ]; then
    # it was free when this was installed the last time
    ! is_ours term || rm -f "$bin/term"
elif ! is_there "$bin/term"; then
    ln -s omni "$bin/term"
fi

for name in omni omniterm term; do
    [ "$name" = term ] && [ -n "$taken" ] || say "$(mark "$bin/$name") bin/$name"
done >"$new"
mv -f "$new" "$list"

say "Установлено в $bin: omni и omniterm."
if [ -z "$taken" ]; then
    say "Команда term открывает окно omniterm, а внутри omni — терминал рядом."
else
    say "Имя term занято, этот файл не тронут: $taken"
    say "Окно открывает команда omniterm. Внутри omni term работает."
fi
case :$PATH: in
    *:"$bin":*) ;;
    *) say "Папки $bin нет в PATH: добавьте её в настройках своей оболочки." ;;
esac
for name in omni omniterm; do
    found=$(other "$name")
    [ -z "$found" ] ||
        say "В PATH есть ещё один $name: $found. Запустится тот, чья папка стоит раньше."
done
say "Агент Find ставится отдельно: omni install find"
