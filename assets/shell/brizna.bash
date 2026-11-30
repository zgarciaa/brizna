# brizna shell integration for bash (WSL).
#
# `brizna.sh` runs `bash --rcfile <this file> -i`. WSL starts the user's
# shell as a login shell, which `--rcfile` cannot be combined with, so this
# file reads what a login shell would (/etc/profile, then the first of
# ~/.bash_profile, ~/.bash_login, ~/.profile; Ubuntu's ~/.profile sources
# ~/.bashrc), then hooks the prompt:
#   - PROMPT_COMMAND starts with `__brizna_precmd` (D with the exit code of
#     the command that ran) and ends with `__brizna_postcmd` (OSC 7 and A,
#     and B at the end of PS1 once the user's own hooks have built it);
#   - PS0 emits C when a command line has been read.
# A prompt that already carries OSC 133 marks (starship and the like) keeps
# its own.

if [ -n "${__brizna_injected-}" ]; then return; fi
__brizna_injected=1

if [ -n "${BRIZNA_LOGIN-}" ]; then
    unset BRIZNA_LOGIN
    [ -r /etc/profile ] && . /etc/profile
    if [ -r ~/.bash_profile ]; then . ~/.bash_profile
    elif [ -r ~/.bash_login ]; then . ~/.bash_login
    elif [ -r ~/.profile ]; then . ~/.profile
    fi
else
    [ -r /etc/bash.bashrc ] && . /etc/bash.bashrc
    [ -r ~/.bashrc ] && . ~/.bashrc
fi

# Set from PS0 (in this shell, by the arithmetic in the substring's length,
# which prints nothing) when a command line was read; an empty line or
# Ctrl+C leaves it unset, so that prompt gets no D.
__brizna_ran=
__brizna_none=
# This prompt carries brizna's marks, not the prompt's own.
__brizna_marks=
# The PS1 `__brizna_postcmd` made, to tell its B from the prompt's marks.
__brizna_ps1=

__brizna_precmd() {
    local status=$?
    if [ -n "$__brizna_ran" ]; then
        printf '\033]133;D;%s\007' "$status"
        __brizna_ran=
    fi
    return $status
}

__brizna_postcmd() {
    local status=$?
    printf '\033]7;file://%s%s\007' "${HOSTNAME-}" "${PWD//%/%25}"
    if [[ "$PS1" == "$__brizna_ps1" ]]; then
        __brizna_marks=1
    elif [[ "$PS1" == *']133;A'* ]]; then
        # The prompt's own marks.
        __brizna_marks=
    else
        PS1="$PS1"'\[\033]133;B\007\]'
        __brizna_ps1=$PS1
        __brizna_marks=1
    fi
    # A is printed here, once per prompt, not from PS1: readline prints PS1
    # again when it redraws the line (a completion list, a paste), and that
    # is not a new prompt.
    [ -n "$__brizna_marks" ] && printf '\033]133;A\007'
    return $status
}

case "${PS0-}" in
    *']133;C'*) ;;
    *) PS0="${PS0-}"'${__brizna_none:0:$((__brizna_ran=1, 0))}\033]133;C\007' ;;
esac

# bash 5.1 also takes PROMPT_COMMAND as an array.
if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
    PROMPT_COMMAND=(__brizna_precmd "${PROMPT_COMMAND[@]}" __brizna_postcmd)
else
    PROMPT_COMMAND="__brizna_precmd${PROMPT_COMMAND:+;$PROMPT_COMMAND};__brizna_postcmd"
fi
