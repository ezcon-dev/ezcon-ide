# Security policy

## Reporting a vulnerability

Please report it privately through [GitHub's private report form](https://github.com/ezcon-dev/ezcon-ide/security/advisories/new). Do not open a public issue.

Include the version from **Help > About Esu IDE**, your operating system, the steps to reproduce, and what an attacker could gain. English and Vietnamese are both fine.

Only the latest release receives security fixes.

## What we most want to hear about

- An extension reaching files, programs or network addresses it was not granted.
- Opening an untrusted project causing code to run without the user asking.
- Installing an extension, engine or app update that fails its signature or checksum check.
- Another local user, or a website, reaching the app's local socket or its MCP server.
- Claude Desktop reading a project that is not shared, or a file that holds secrets.

Problems in Semgrep, Gitleaks, Claude Code or a language server should go to those projects. Tell us as well if Esu IDE makes them worse.

## How updates are checked

- **macOS:** the new app must carry a valid Apple signature from the same team as the running app.
- **Windows and Linux:** `SHA256SUMS` must carry an Ed25519 signature that matches the key built into the app. Without a key or a valid signature, the app only links to the download page.
- Every download is compared with its SHA-256 checksum. An update is installed only after the user asks for it.

## `engines/esu-pentest`

This program runs security testing tools that are already on your machine. It targets the local machine unless you confirm that you may test another address. It is not part of the released packages. Use it only on systems you own or are authorised to test.
