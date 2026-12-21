# Security policy

## Supported versions

Only the latest release gets security fixes. Before reporting, check that the
problem is still there in it, or on the `main` branch.

## Reporting a vulnerability

Report it privately through GitHub:
[Security → Report a vulnerability](https://github.com/zgarciaa/brizna/security/advisories/new).
Do not open a public issue, pull request or discussion for it.

Include what you can: the affected version or commit, the Windows version,
the shell, the bytes or steps that reproduce it, and the impact you see. You
should get an answer within a week. Once a fix is ready, it is released and
the advisory is published, with credit to you unless you prefer otherwise.

## What is in scope

A terminal turns untrusted output (files, `curl`, SSH sessions) into actions.
Of particular interest:

- escape sequences that run commands, write to the clipboard, change files or
  answer queries in a way that injects input into the shell;
- links (OSC 8 and detected URLs) that open something other than what they
  show;
- the shell integration scripts and the injection into pwsh, PowerShell, WSL
  bash and zsh;
- paste handling that lets a pasted text run without the user pressing Enter;
- crashes or unbounded memory from crafted output;
- any network call the app makes on its own.
