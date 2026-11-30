# brizna shell integration for zsh (WSL): the ZDOTDIR trick.
#
# `brizna.sh` points ZDOTDIR here (the user's own, if any, in
# BRIZNA_ZDOTDIR), so zsh reads this directory's .zshenv, .zprofile, .zshrc
# and .zlogin. Each sources the user's file of the same name with ZDOTDIR
# set back to theirs (a ZDOTDIR their .zshenv sets is kept), then points it
# here again so zsh comes back for the next one. .zshrc adds the hooks after
# the user's, and the last file to run puts the user's ZDOTDIR back.

__brizna_dir=$ZDOTDIR
if [[ -n ${BRIZNA_ZDOTDIR+x} ]]; then
    __brizna_zdotdir=$BRIZNA_ZDOTDIR
    __brizna_had_zdotdir=1
    unset BRIZNA_ZDOTDIR
else
    __brizna_zdotdir=$HOME
    __brizna_had_zdotdir=
fi

# Sources the user's startup file `$1`.
__brizna_source() {
    ZDOTDIR=$__brizna_zdotdir
    [[ -r $ZDOTDIR/$1 ]] && source "$ZDOTDIR/$1"
    if [[ $ZDOTDIR != $__brizna_zdotdir ]]; then
        __brizna_zdotdir=$ZDOTDIR
        __brizna_had_zdotdir=1
    fi
    ZDOTDIR=$__brizna_dir
}

# Puts the user's ZDOTDIR back once zsh read every startup file.
__brizna_restore() {
    if [[ -n $__brizna_had_zdotdir ]]; then
        export ZDOTDIR=$__brizna_zdotdir
    else
        unset ZDOTDIR
    fi
    unfunction __brizna_source __brizna_restore
}

__brizna_source .zshenv
# zsh reads nothing else for a non-interactive shell (`zsh -c` inside it
# does not see this file: ZDOTDIR is the user's again for children of an
# interactive one).
[[ -o interactive ]] || __brizna_restore
