#!/bin/sh
# Installs Omni for one person, without root:
#
#   curl -fsSL https://raw.githubusercontent.com/mefoxdev/eomni-vide/main/install.sh | sh
#
# The programs come from a release at GitHub, or are built here with --source.
#
# What was installed is written down in PREFIX/share/omni/installed: what each
# file was, and its name. A file that is not in this list, or is not the same
# any more, belongs to somebody else and is not touched.
#
# Nothing is done before the last line: a script that came only in part does
# nothing at all.
set -eu
unset CDPATH

home=https://github.com/mefoxdev/eomni-vide
# in PREFIX, as all names of what is installed
menu=share/applications/omniterm.desktop

usage() {
    cat <<'END'
install.sh            скачать последний выпуск и установить omni и omniterm
install.sh --source   собрать их из этой копии исходников и установить
install.sh --remove   удалить то, что было так установлено

  --only-omni        только omni, без терминала omniterm: для серверов
  --version 0.1.0    взять этот выпуск; то же делает OMNI_VERSION
  --prefix ПАПКА     куда ставить; то же делает OMNI_PREFIX. Обычно
                     это ~/.local, и программы попадают в ~/.local/bin
  --no-build         с --source: взять уже собранное

Повторный запуск обновляет. Команда term добавляется, только
если это имя свободно.
END
}

say() { printf '%s\n' "$*"; }
fail() {
    printf 'install.sh: %s\n' "$*" >&2
    exit 1
}
has() { command -v "$1" >/dev/null 2>&1; }
is_there() { [ -e "$1" ] || [ -L "$1" ]; }

# A function in round brackets runs in a shell of its own: else its variables
# would be those of the whole script.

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

# Whether PREFIX/$1 is what was installed here.
is_ours() (
    is_there "$prefix/$1" && [ -f "$list" ] || exit 1
    now=$(mark "$prefix/$1")
    while read -r was name; do
        [ "$name" = "$1" ] && [ "$was" = "$now" ] && exit 0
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
        if [ ! -f "$file" ] || [ ! -x "$file" ]; then continue; fi
        [ "$(cd -P "${dir:-.}" && pwd)" != "$here" ] || continue
        case $(readlink "$file") in omni | */omni) continue ;; esac
        say "$file"
        exit
    done
)

# ---- where the programs come from: each leaves them in $from ----

build() {
    cd -P "$(dirname "$0")"
    [ -d crates/omni ] || fail "--source работает только из копии исходников: git clone $home"
    from=${CARGO_TARGET_DIR:-$PWD/target}/release
    if [ -n "$builds" ]; then
        has cargo || fail "для сборки нужен Rust, а команды cargo нет"
        set --
        for name in $programs; do set -- "$@" -p "$name"; done
        cargo build --release --locked "$@"
    fi
    for name in $programs; do
        [ -f "$from/$name" ] || fail "нет $from/$name: сначала соберите его, без --no-build"
    done
}

# get ADDRESS FILE. 1: there is no such file. 2: it did not come, and why is
# told in $work/why.
get() (
    to=$2
    if has curl; then
        # a redirect must not lead out of HTTPS either
        code=$(curl -sSL --proto '=https' --connect-timeout 20 --speed-limit 100 --speed-time 30 \
            -o "$to" -w '%{http_code}' "$1" 2>"$work/why") || exit 2
    else
        # there are three of them: wget, wget2 and that of busybox, which knows
        # only a few options. Not each can be told to stay with HTTPS, but with
        # -S all of them tell where they have been
        set -- "$1" -O "$to" -T 30
        case $(wget --version 2>/dev/null) in
            "GNU Wget"*) set -- "$@" -S -t 2 --https-only ;;
            *) ! wget --help 2>&1 | grep -qe '-S ' || set -- "$@" -S ;;
        esac
        code=200
        LC_ALL=C wget "$@" >"$work/why" 2>&1 || code=000
        if [ "$code" = 000 ]; then
            ! grep -q ' 404' "$work/why" || code=404
        elif [ ! -f "$to" ] || grep -qi 'location: *http:' "$work/why"; then
            say "сервер ведёт на адрес без шифрования" >"$work/why"
            code=000
        fi
    fi
    case $code in
        200) exit 0 ;;
        404) exit 1 ;;
        000) exit 2 ;;
    esac
    say "ответ сервера: $code" >"$work/why"
    exit 2
)

unreachable() {
    fail "не скачалось: $1
$(sed '/^ *$/d' "$work/why" | tail -n 1)"
}

is_version() {
    case $1 in *[!0-9.]* | *..* | .* | *.) return 1 ;; *.*.*) ;; *) return 1 ;; esac
}

download() {
    [ "$(uname -s)" = Linux ] || fail "Omni работает только в Linux, а это $(uname -s)"
    machine=$(uname -m)
    [ "$machine" = x86_64 ] || fail "готовых сборок для $machine нет, есть только для x86_64.
Собрать самому: git clone $home, затем ./install.sh --source"
    machine=$machine-linux
    has curl || has wget || fail "для скачивания нужен curl или wget"
    for tool in tar gzip; do
        has "$tool" || fail "нужна команда $tool"
    done

    release=$home/releases/latest/download
    [ -z "$version" ] || release=$home/releases/download/v$version
    code=0
    get "$release/SHA256SUMS" "$work/sums" || code=$?
    if [ "$code" = 1 ] && [ -n "$version" ]; then
        fail "выпуска $version нет. Какие есть: $home/releases"
    elif [ "$code" = 1 ]; then
        fail "готовых сборок Omni ещё нет: $home/releases
Собрать самому: git clone $home, затем ./install.sh --source"
    elif [ "$code" != 0 ]; then
        unreachable "$release/SHA256SUMS"
    fi
    # all is taken from one release, even if another one comes at this moment
    found=$(sed -n "s/^[0-9a-f]\{64\}  omni-\([0-9.]*\)-$machine\.tar\.gz\$/\1/p" "$work/sums")
    is_version "$found" || fail "в выпуске нет omni для $machine: $home/releases"
    [ "${version:=$found}" = "$found" ] || fail "в выпуске $version лежит версия $found"
    release=$home/releases/download/v$version

    from=$work/new
    mkdir "$from"
    for name in $programs; do
        archive=$name-$version-$machine.tar.gz
        sum=$(sed -n "s/^\([0-9a-f]\{64\}\)  $archive\$/\1/p" "$work/sums")
        [ -n "$sum" ] || fail "в выпуске $version нет $name для $machine"
        say "Скачиваю $name $version"
        code=0
        get "$release/$archive" "$work/$archive" || code=$?
        case $code in
            0) ;;
            1) fail "в выпуске $version нет файла $archive" ;;
            *) unreachable "$release/$archive" ;;
        esac
        [ "$(mark "$work/$archive")" = "$sum" ] ||
            fail "контрольная сумма $archive не сходится: файл испорчен. Ничего не установлено"
        # only the program itself, whatever else is there
        tar -xzf "$work/$archive" -C "$from" "$name" 2>"$work/why" ||
            fail "архив $archive не распаковался. Ничего не установлено
$(tail -n 1 "$work/why")"
        if [ ! -f "$from/$name" ] || [ -L "$from/$name" ]; then
            fail "в архиве $archive $name — не программа"
        fi
    done
}

# ---- where they go ----

# Like mkdir -p. What was not there is written down, the last one first.
make() {
    [ ! -d "$1" ] || return 0
    make "$(dirname "$1")"
    mkdir "$1"
    say "$1" | cat - "$work/made" >"$work/made.new"
    mv -f "$work/made.new" "$work/made"
}

# At the end, whatever it was. When it was a failure nothing of it stays.
clean() {
    [ -z "$new" ] || rm -f "${new:?}"
    while read -r dir; do
        rmdir "$dir" 2>/dev/null || :
    done <"$work/made"
    rm -rf "${work:?}"
}

# Takes away what was installed here and is not wanted any more.
drop() {
    ! is_ours "$1" || rm -f "${prefix:?}/${1:?}"
}

# Menus of programs know nothing of commands: they show such files.
entry() {
    cat <<END
[Desktop Entry]
Type=Application
Name=omniterm
GenericName=Терминал
Comment=Терминал, сессии которого переживают закрытие окна
Keywords=omni;term;terminal;терминал;
Exec="$bin/omniterm"
Icon=utilities-terminal
Categories=System;TerminalEmulator;
StartupWMClass=omniterm
END
}

put() {
    # nothing is done at all before all of it can be
    for name in $programs; do
        if is_there "$bin/$name" && ! is_ours "bin/$name" &&
            [ "$(mark "$bin/$name")" != "$(mark "$from/$name")" ]; then
            fail "$bin/$name уже есть, и поставлен он не отсюда. Ничего не изменено"
        fi
    done
    make "$bin"
    make "$own"
    new=$bin/.omni-new.$$
    broken=
    for name in $programs; do
        # a running program keeps its file, and nobody sees half of the new one
        cp "$from/$name" "$new"
        chmod 755 "$new"
        # in curly brackets: the shell itself may have something to tell too
        if ! { "$new" --version </dev/null >/dev/null; } 2>"$work/why"; then
            broken=$(head -n 1 "$work/why")
            broken=${broken##*"$new: "}
            : "${broken:=без объяснения}"
            [ "$name" != omni ] || fail "omni здесь не запускается: $broken. Ничего не изменено"
        fi
        mv -f "$new" "$bin/$name"
    done

    all=$programs taken= in_menu=
    if [ -n "$only" ]; then
        drop bin/omniterm
        drop bin/term
        drop "$menu"
    else
        taken=$(other term)
        if is_there "$bin/term" && ! is_ours bin/term && [ "$(mark "$bin/term")" != "->omni" ]; then
            taken=$bin/term
        elif [ -n "$taken" ]; then
            # it was free when this was installed the last time
            drop bin/term
        elif ! is_there "$bin/term"; then
            ln -s omni "$bin/term"
        fi
        [ -n "$taken" ] || all="$programs term"

        # one that somebody has changed is left as it is
        ! is_there "$prefix/$menu" || is_ours "$menu" || in_menu=other
        # these would have to be written in another way there
        case $bin in *[\"\`\$\\%]*) in_menu=other ;; esac
        if [ -z "$in_menu" ]; then
            make "$prefix/${menu%/*}"
            entry >"$new"
            mv -f "$new" "$prefix/$menu"
            in_menu=yes
        fi
    fi
    {
        for name in $all; do
            say "$(mark "$bin/$name") bin/$name"
        done
        [ "$in_menu" != yes ] || say "$(mark "$prefix/$menu") $menu"
    } >"$new"
    mv -f "$new" "$list"
}

report() {
    if [ -n "$only" ]; then
        say "Установлено в $bin: omni."
    else
        say "Установлено в $bin: omni и omniterm."
        if [ -z "$taken" ]; then
            say "Команда term открывает окно omniterm, а внутри omni — терминал рядом."
        else
            say "Имя term занято, этот файл не тронут: $taken"
            say "Окно открывает команда omniterm. Внутри omni term работает."
        fi
        [ "$in_menu" != yes ] || say "В меню программ появится omniterm."
    fi
    if [ -n "$broken" ]; then
        say "Внимание: omniterm здесь не запускается: $broken"
        say "Ему нужны glibc 2.28 или новее, libxkbcommon, libwayland-client и fontconfig."
    fi
    for name in $programs; do
        found=$(other "$name")
        [ -z "$found" ] ||
            say "В PATH есть ещё один $name: $found. Запустится тот, чья папка стоит раньше."
    done
    say "Агент Find ставится отдельно: omni install find"
    case :$PATH: in *:"$bin":*) return ;; esac

    shown=$bin
    case $bin in "${HOME:-/}"/*) shown="\$HOME${bin#"$HOME"}" ;; esac
    line="export PATH=\"$shown:\$PATH\""
    case ${SHELL:-} in
        */zsh) file=.zshrc ;;
        */bash) file=.bashrc ;;
        */fish) file=.config/fish/config.fish line="fish_add_path \"$shown\"" ;;
        *) file=.profile ;;
    esac
    say
    say "Папки $bin нет в PATH. Добавьте в ~/$file строку и откройте новый терминал:"
    say
    say "    $line"
}

remove() {
    if [ ! -f "$list" ]; then
        say "В $prefix ничего не установлено этим способом."
        return
    fi
    for name in "$menu" bin/term bin/omniterm bin/omni; do
        if is_ours "$name"; then
            rm -f "${prefix:?}/${name:?}"
            say "Удалено: $prefix/$name"
        elif is_there "$prefix/$name"; then
            say "Не тронуто, это другой файл: $prefix/$name"
        fi
    done
    rm -f "${list:?}"
    rmdir "$own" "$prefix/${menu%/*}" 2>/dev/null || :
    say "Открытые окна и сессии работают дальше."
    for left in "${XDG_CONFIG_HOME:-${HOME:-}/.config}/omni" \
        "${XDG_DATA_HOME:-${HOME:-}/.local/share}/omni/find"; do
        [ ! -d "$left" ] || say "Осталось: $left"
    done
}

main() {
    prefix=${OMNI_PREFIX:-}
    version=${OMNI_VERSION:-}
    does_remove='' only='' source='' builds=yes
    while [ $# -gt 0 ]; do
        case $1 in
            --prefix=?*) prefix=${1#*=} ;;
            --version=?*) version=${1#*=} ;;
            --prefix | --version)
                [ -n "${2:-}" ] || fail "после $1 нужно значение"
                if [ "$1" = --prefix ]; then prefix=$2; else version=$2; fi
                shift
                ;;
            --only-omni) only=yes ;;
            --source) source=yes ;;
            --no-build) source=yes builds='' ;;
            --remove) does_remove=yes ;;
            -h | --help)
                usage
                return
                ;;
            *) fail "нет такого ключа: $1. Какие есть, покажет --help" ;;
        esac
        shift
    done
    version=${version#v}
    if [ -n "$version" ]; then
        is_version "$version" || fail "версия пишется так: 0.1.0, а не $version"
        [ -z "$source" ] || fail "--source собирает то, что здесь лежит: версию задать нельзя"
    fi
    if [ -z "$prefix" ]; then
        [ -n "${HOME:-}" ] || fail "неизвестно, где домашняя папка: задайте --prefix"
        prefix=$HOME/.local
    fi
    case $prefix in /*) ;; *) prefix=$PWD/$prefix ;; esac
    bin=$prefix/bin
    own=$prefix/share/omni
    list=$own/installed
    has sha256sum || fail "нужна команда sha256sum"
    if [ -n "$does_remove" ]; then
        remove
        return
    fi

    programs="omni omniterm"
    [ -z "$only" ] || programs=omni
    new=
    work=$(mktemp -d)
    : >"$work/made"
    trap clean EXIT
    trap 'exit 1' HUP INT TERM
    if [ -n "$source" ]; then build; else download; fi
    put
    # what was made has a use now
    : >"$work/made"
    report
}

main "$@"
