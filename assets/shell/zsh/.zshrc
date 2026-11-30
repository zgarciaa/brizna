# brizna shell integration for zsh: see .zshenv. The user's .zshrc first,
# then the hooks, so they run after whatever the user's prompt set up:
#   - `__brizna_precmd`, the first precmd hook: D with the exit code of the
#     command that ran;
#   - `__brizna_prompt`, the last one: OSC 7 and A, and B at the end of PS1
#     once the user's hooks have built it (a PS1 with OSC 133 marks of its own
#     keeps them);
#   - `__brizna_preexec`: C when a command line was read.
__brizna_source .zshrc

__brizna_ran=
__brizna_marks=
# The PS1 `__brizna_prompt` made, to tell its marks from the prompt's own.
__brizna_ps1=

__brizna_precmd() {
    local status=$?
    if [[ -n $__brizna_ran ]]; then
        printf '\033]133;D;%s\007' "$status"
        __brizna_ran=
    fi
    return $status
}

__brizna_prompt() {
    printf '\033]7;file://%s%s\007' "${HOST-}" "${PWD//\%/%25}"
    if [[ $PS1 == "$__brizna_ps1" ]]; then
        __brizna_marks=1
    elif [[ $PS1 == *']133;A'* ]]; then
        # The prompt's own marks.
        __brizna_marks=
    else
        PS1="$PS1"$'%{\033]133;B\007%}'
        __brizna_ps1=$PS1
        __brizna_marks=1
    fi
    # A is printed here, once per prompt, not from PS1: zle prints PS1
    # again when it redraws the line, and that is not a new prompt.
    [[ -n $__brizna_marks ]] && printf '\033]133;A\007'
}

__brizna_preexec() {
    __brizna_ran=1
    [[ -n $__brizna_marks ]] && printf '\033]133;C\007'
}

precmd_functions=(__brizna_precmd ${precmd_functions[@]} __brizna_prompt)
preexec_functions+=(__brizna_preexec)

# Not a login shell: no .zlogin comes.
[[ -o login ]] || __brizna_restore
