# brizna shell integration for pwsh 7 and Windows PowerShell 5.1.
#
# brizna runs it with `-NoExit -Command ". '<this file>'"`, so it runs after
# the user's profile. It wraps the `prompt` function to emit the OSC 133
# marks around every prompt (D with the previous command's exit code, A, the
# original prompt, the cwd as OSC 9;9, B) and `PSConsoleHostReadLine`, the
# function the host reads each command line with, to emit C once a command
# line has been read. A prompt that already emits OSC 133 (oh-my-posh or
# starship with their shell integration) is left alone: its marks win.
#
# Written for PowerShell 5.1 too: no `e escape, no ternaries.

if ($global:__brizna_injected -or $Host.Name -ne 'ConsoleHost') { return }
$global:__brizna_injected = $true

$global:__brizna_esc = [string][char]27
$global:__brizna_bel = [string][char]7
# A command line was read since the last prompt (it gets a D).
$global:__brizna_ran = $false
# This prompt carries brizna's marks (not the prompt's own), so its command
# gets a C.
$global:__brizna_marks = $false
$global:__brizna_last_history = -1

# PSReadLine provides `PSConsoleHostReadLine`. With `-Command` the host may
# not have loaded it yet: load it now so there is one function to wrap.
if (-not (Get-Command PSConsoleHostReadLine -ErrorAction SilentlyContinue) -and
    (Get-Module -ListAvailable -Name PSReadLine)) {
    Import-Module PSReadLine -ErrorAction SilentlyContinue
}

$global:__brizna_readline = (Get-Command PSConsoleHostReadLine -CommandType Function -ErrorAction SilentlyContinue).ScriptBlock

function global:PSConsoleHostReadLine {
    if ($global:__brizna_readline) {
        $line = & $global:__brizna_readline
    } else {
        $line = $Host.UI.ReadLine()
    }
    # An empty line runs nothing: the next prompt replaces this one.
    if ($null -ne $line -and $line.Trim().Length -gt 0) {
        $global:__brizna_ran = $true
        if ($global:__brizna_marks) {
            [Console]::Write("$global:__brizna_esc]133;C$global:__brizna_bel")
        }
    }
    $line
}

$global:__brizna_prompt = $function:prompt

function global:prompt {
    # First, before anything resets it.
    $ok = $?
    $code = 0
    if (-not $ok) {
        $code = 1
        $last = Get-History -Count 1
        $psError = $Error.Count -gt 0 -and $Error[0].InvocationInfo -and $last -and
            $Error[0].InvocationInfo.HistoryId -eq $last.Id
        if (-not $psError -and $global:LASTEXITCODE) { $code = $global:LASTEXITCODE }
    }
    $e = $global:__brizna_esc
    $b = $global:__brizna_bel
    $ran = $global:__brizna_ran
    $global:__brizna_ran = $false

    # The original prompt sees the previous command's $?: a failed command
    # is made to fail again right before it runs, as any statement in
    # between (an assignment, an `if` test) sets $? back to true.
    $text = ''
    $original = $global:__brizna_prompt
    if (-not $original) { $original = {} }
    if ($ok) {
        $text = [string](& $original)
    } else {
        Write-Error 'brizna' -ErrorAction Ignore
        $text = [string](& $original)
    }

    # A prompt with marks of its own emits all four. D and A are written
    # here, once per prompt, not returned with the prompt text: PSReadLine
    # writes that text again when it redraws the line, which is not a new
    # prompt.
    $global:__brizna_marks = -not $text.Contains("$e]133;A")
    if ($global:__brizna_marks) {
        $marks = "$e]133;A$b"
        if ($ran) { $marks = "$e]133;D;$code$b" + $marks }
        [Console]::Write($marks)
    }
    $out = $text
    if ($PWD.Provider.Name -eq 'FileSystem') {
        $out += "$e]9;9;`"$($PWD.ProviderPath)`"$b"
    }
    if ($global:__brizna_marks) {
        $out += "$e]133;B$b"
    }
    $out
}
