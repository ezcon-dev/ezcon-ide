# Changelog

Notable changes to Esu IDE. Versions follow [Semantic Versioning](https://semver.org); before 1.0, minor versions may change behaviour.

## 0.4.0 (2026-12-26)

### Added

- Simulator tab: run iOS and Android apps inside the window, with touch, two-finger gestures (hold Alt), scrolling, keyboard, paste, rotation, dark mode, screenshots and drag and drop of `.app` and `.apk` files. Open it with "View: iOS and Android Simulator" in "All commands". iOS needs macOS and Xcode; Android works with the SDK you have, or Esu IDE downloads one from Google after you accept the license. Android on Windows and Linux is new and little tested.
- Claude can test your app in the simulator. It taps, types, swipes and rotates, reads the screen and the app's log, goes through the main flows, and reports what passed and what failed in the tab. It only uses the device open in that project's tab.
- A GitHub account for each project. Pick it in the Git panel, in Settings or with "Git: Choose GitHub Account for Project"; every GitHub repository in the project then fetches and pushes with that account, in the IDE, the terminal, Claude and other apps. Commits use that account's private GitHub address unless you set an email for the repository or folder. An SSH key that belongs to another account is bypassed with HTTPS. The choice is kept in `.esu/local/config.json`, only on your computer. Needs GitHub CLI (`gh`), which signs in and holds the tokens; Esu IDE does not read or store them.
- Claude can use a browser inside Esu IDE. It opens your site in a tab, reads the page, clicks, types, takes screenshots, tries phone and tablet widths, and reads console errors and failed requests. Pages on your computer work right away; for any other site Esu IDE asks you first, and passwords, card numbers and one-time codes there are left for you to type. You see each step in the tab and can stop it at any time, or hand Claude a tab you already opened. macOS and Windows; not tested on Windows yet.
- Claude sessions do not get in each other's way: each has its own browser tabs, up to six, and can open several at once. They open in the background, so you stay in the project you are working on; when Claude needs your permission for a site, the project shows "!" and a click takes you to the question. A page that opens a new window becomes another tab. Closing a session closes the tabs it opened, except the one you are looking at.
- MCP page ("Claude: MCP Servers and Browser", or `/mcp`): see each server's status, add one from an address, a command or JSON copied from its docs, sign in, turn it off or remove it. A list of popular servers is included. Esu IDE shows the command and asks before adding a server that runs on your computer. Claude Code keeps the configuration and keys.
- A switch lets Claude use your own Chrome through the Claude in Chrome extension.
- Clean up simulators: see the disk space they use, then erase data, delete devices or remove downloaded parts. Devices you created yourself are not touched. Closing the tab asks whether to turn the device off, and devices Esu IDE started turn off when it quits.

### Changed

- Each project keeps its own cookies and sign-ins for web pages in tabs, so two projects on `localhost` no longer sign each other out. You need to sign in to those pages again once. On macOS 13 and earlier, projects still share them.

### Fixed

- Shortcuts work right away after opening Settings or another page from a tab that had the keyboard.

## 0.3.0 (2026-12-24)

### Added

- Reading view for Markdown, LaTeX, reStructuredText, AsciiDoc, Org, HTML, Jupyter notebooks, CSV, SVG and Mermaid. Switch between source, side by side and reading with one click or Shift+Cmd/Ctrl+V. A setting opens the source first instead.
- Viewers for PDF, Word, PowerPoint, OpenDocument, spreadsheets, EPUB, RTF and the file list of archives. PDFs reload when the file changes.
- Formulas and Mermaid diagrams are drawn in the app. Images from the network are never loaded.
- Malware search. It checks source code with YARA rules (GuardDog's, refreshed daily, plus rules for things that run by themselves when you open a folder, install a package or start CI) and dependencies against the OpenSSF list of malicious packages. It can scan the whole project, one commit, a branch, or a pull request, which is read without being checked out.
- When you change the Claude account of a project, Esu IDE offers to copy or move Claude's memories about that project to the new account. Nothing in the new account is overwritten.
- `/fork [task]` gives a task to a copy of the conversation in another tab while you stay where you are, and `/branch [name]` copies the conversation and switches to the copy.
- Clicking a web link opens the page in a tab inside the app on macOS, with an address bar for `localhost` and other sites. Cmd-click opens your browser instead, and a setting turns this off. Windows can turn it on in Settings; Linux keeps using your browser.
- Prompt suggestions. Turn them on with the sparkle button under the prompt box: pause while typing and Claude proposes how to finish the request, with what to change, limits and how to check the result. Tab accepts all of it, Alt+Right (Ctrl+Right on Windows and Linux) one word, Esc dismisses it. Off by default, because unsent text goes to Claude and counts toward your usage limit.
- Prompt suggestions learn from the project: your earlier requests, `CLAUDE.md`, the README, file names and commits. Requests you send and suggestions you dismiss are kept in `.esu/local/`, only on your computer and hidden from Git; text that looks like a key or password is not kept. A team can share goals, terms and conventions in `.esu/context.md`; "All commands" has an entry that asks Claude to write it for you to review.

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
