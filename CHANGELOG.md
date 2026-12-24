# Changelog

Notable changes to Esu IDE. Versions follow [Semantic Versioning](https://semver.org); before 1.0, minor versions may change behaviour.

## Unreleased

### Added

- Malware search. It checks source code with YARA rules (GuardDog's, refreshed daily, plus rules for things that run by themselves when you open a folder, install a package or start CI) and dependencies against the OpenSSF list of malicious packages. It can scan the whole project, one commit, a branch, or a pull request, which is read without being checked out.
- When you change the Claude account of a project, Esu IDE offers to copy or move Claude's memories about that project to the new account. Nothing in the new account is overwritten.
- `/fork [task]` gives a task to a copy of the conversation in another tab while you stay where you are, and `/branch [name]` copies the conversation and switches to the copy.
- Clicking a web link opens the page in a tab inside the app on macOS, with an address bar for `localhost` and other sites. Cmd-click opens your browser instead, and a setting turns this off. Windows can turn it on in Settings; Linux keeps using your browser.
- Prompt suggestions. Turn them on with the sparkle button under the prompt box: pause while typing and Claude proposes how to finish the request, with what to change, limits and how to check the result. Tab accepts all of it, Alt+Right (Ctrl+Right on Windows and Linux) one word, Esc dismisses it. Off by default, because unsent text goes to Claude and counts toward your usage limit.
- Prompt suggestions learn from the project: your earlier requests, `CLAUDE.md`, the README, file names and commits. Requests you send and suggestions you dismiss are kept in `.esu/local/`, only on your computer and hidden from Git; text that looks like a key or password is not kept. A team can share goals, terms and conventions in `.esu/context.md`; "All commands" has an entry that asks Claude to write it for you to review.

## 0.3.0 (2026-12-24)

### Added

- Reading view for Markdown, LaTeX, reStructuredText, AsciiDoc, Org, HTML, Jupyter notebooks, CSV, SVG and Mermaid. Switch between source, side by side and reading with one click or Shift+Cmd/Ctrl+V. A setting opens the source first instead.
- Viewers for PDF, Word, PowerPoint, OpenDocument, spreadsheets, EPUB, RTF and the file list of archives. PDFs reload when the file changes.
- Formulas and Mermaid diagrams are drawn in the app. Images from the network are never loaded.

## 0.2.1 (2026-12-24)

### Added

- The project bar moves when something happens: a green wave while Claude works, a fast orange pulse when Claude waits for you, and a bouncing dot when a project you are not looking at has changed. Claude sessions running in VS Code or a terminal count too.

### Fixed

- The border of a project tile no longer covers its account dot and the waiting mark.

## 0.2.0 (2026-12-24)

First version prepared for public release.

### Added

- Several projects in one window, with sleep and a RAM budget.
- Editor with syntax colours, completion, errors while typing, find references and rename across a project. Works without a language server and uses one when it is installed.
- Claude Code panel with one account per project, session tabs, history, and a list and graph of subagents.
- Git staging by hunk, diffs, branches, a commit graph, and folders with several repositories.
- Terminal, tasks and debugging.
- Dependency vulnerability matching, OWASP Top 10 scanning and secret search.
- Sandboxed WebAssembly extensions, a signed marketplace protocol and a Rust SDK.
- Notice when a new version is available, with one-click update and restart.
- Packages for macOS, Windows and Linux.
