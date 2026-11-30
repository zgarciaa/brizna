# brizna shell integration: the WSL entry point.
#
# brizna runs `wsl.exe [user args] -e sh -c 'exec sh "$BRIZNA_SHELL_DIR/brizna.sh"'`
# with BRIZNA_SHELL_DIR in WSLENV (`/p`), so it arrives as a Linux path. Which
# login shell the distro runs is only known here: bash and zsh get the
# integration, anything else starts plainly, as a login shell the way WSL
# starts it.

dir=$BRIZNA_SHELL_DIR
shell=${SHELL-}
if [ -z "$shell" ] || [ ! -x "$shell" ]; then
    shell=$(getent passwd "$(id -un)" 2>/dev/null | cut -d: -f7)
fi
[ -n "$shell" ] || shell=/bin/sh

case "${shell##*/}" in
    bash)
        export BRIZNA_LOGIN=1
        exec "$shell" --rcfile "$dir/brizna.bash" -i
        ;;
    zsh)
        if [ -n "${ZDOTDIR+x}" ]; then
            export BRIZNA_ZDOTDIR="$ZDOTDIR"
        fi
        export ZDOTDIR="$dir/zsh"
        exec "$shell" -l -i
        ;;
    *)
        exec "$shell" -l
        ;;
esac
