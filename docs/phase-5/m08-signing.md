# Phase 5, milestone 8 — Code signing

[Phase 5](README.md) · Proposed 2026-12-21

## Goal

Get brizna signed by SignPath Foundation, for free, without anything else
waiting for it. Done when: the owner has applied, and either a release is
signed and the workflow checks its signature, or this file says why not and
when to ask again.

## What unsigned means for a user

- **SmartScreen** says *Windows protected your PC*, and the way on is *More
  info*, *Run anyway*. The reputation of an unsigned file
  [starts from zero with every release](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation).
- **Smart App Control**, on the Windows 11 machines that have it on, blocks
  unsigned files with no reputation (same page). That page gives no way around
  it, so for those users 0.2.0 may not install at all. The README has to say
  it.
- **Signing does not remove the warning at once.** A signed file shows its
  publisher and still has to earn a reputation: several weeks and hundreds of
  installs, says the same page. What changes is that the next release can
  inherit it. The more expensive EV certificates no longer skip this.

## Options

Prices and conditions as of 2026-12-21:

| | Cost | Publisher shown | Can the owner use it? |
|---|---|---|---|
| [SignPath Foundation](https://signpath.org/terms) | free | *SignPath Foundation* | if the project is accepted |
| [Azure Artifact Signing](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart) | [USD 9.99 a month](https://azure.microsoft.com/en-us/pricing/details/artifact-signing/) | the person's legal name | only if they live in the USA or Canada |
| [Certum Open Source](https://shop.certum.eu/open-source-code-signing-on-simplysign.html) | €49 for the cloud version | *Open Source Developer* and the person's name | yes, with an identity check |
| [OV certificate](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options) from another authority | USD 150–300 a year | the legal name | yes, if the authority issues them to individuals |
| Microsoft Store | — | — | no: an `.exe` there [must be signed already](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options), and MSIX is out of scope |
| None | — | none: *Unknown publisher* | yes |

For an individual, every paid option puts their legal name in each signed file,
for good. This repo keeps personal data out, so that choice is the owner's
alone.

### SignPath, in detail

What its [terms](https://signpath.org/terms) ask, against brizna:

| Condition | brizna |
|---|---|
| An OSI license, no proprietary code | yes: MIT or Apache-2.0, and the ConPTY files are MIT |
| Only the project's own binaries are signed | `brizna.exe` and the setup file. `conpty.dll` and `OpenConsole.exe` go in as they are, with Microsoft's signature |
| **Already released in the form to be signed** | not for the installer until 0.2.0 is out, so **0.2.0 ships unsigned** |
| A verifiable reputation | the weak point: the first release is from this week |
| Built from the repo on GitHub's own runners | yes |
| Multi-factor authentication; every release approved by hand | up to the owner |
| A *Code signing policy* on the home page, with the roles and a line that credits SignPath | to be written |
| Announce system changes, provide an uninstaller | yes, from milestone 3 |

They can refuse a project without discussion, and revoke the certificate if a
rule is broken.

## Design

- **Decided on 2026-12-21:** no signature in 0.2.0. The owner applies to
  SignPath once it is published and has some users. If they refuse, brizna
  stays unsigned and asks again with a later release, rather than pay for a
  certificate with a personal name.
- If accepted, the order in the workflow is what matters: sign `brizna.exe`,
  build the zip and the installer with it, sign the installer, and only then
  run [milestone 4's check](m04-installer-check.md), so the tested file is
  still the published one.
- Inno Setup's uninstaller is a third file. It
  [can be signed apart](https://jrsoftware.org/ishelp/topic_setup_signeduninstaller.htm)
  by compiling twice. That may mean three approvals per release.
- Signing gets a job of its own with SignPath's
  [action](https://docs.signpath.io/trusted-build-systems/github), a new
  dependency of the workflow, pinned by commit. Its token is the repo's first
  secret, in an environment that only `v*` tags reach. The jobs that compile
  still have a read-only token and no secret, and `docs/repo-settings.md`
  changes to say so.
- Until there is a signature, the README explains the warning and how to
  compare the SHA-256.

## Tests

- On a tag, the workflow fails if `brizna.exe` or the setup file lacks a valid
  signature by the expected publisher, or if the ConPTY files lost
  Microsoft's.
- A dry run needs no signature and has no access to the secret.
- By hand: what SmartScreen shows for the signed installer, downloaded with a
  browser.

## Checked and assumed

- Checked in the linked pages: SignPath's conditions and publisher name, the
  prices, and the countries for individuals. Microsoft's pages disagree about
  the countries for *organizations*, which does not matter here.
- Checked in the pinned package: `conpty.dll` and `OpenConsole.exe` have a
  valid signature by Microsoft Corporation.
- From search results, not read at the source: the name on Certum's
  certificate, and that it lasts one year.
- Not known: whether Certum's cloud version can sign from GitHub Actions
  without a person at a phone; how much reputation SignPath asks for and how
  long it takes to answer; whether it can group the approvals.
