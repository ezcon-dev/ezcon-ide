# Esu IDE

[Tiếng Việt](README.vi.md)

A native code editor for people who keep many projects open at once. One window holds all of them, projects you are not using go to sleep and give their memory back, and each project can use its own Claude account.

Written in Rust on [GPUI](https://www.gpui.rs). No Electron: the editor and everything around it are drawn natively. Web pages you open use the web view of your system.

![Esu IDE with a project open](docs/images/screenshot.png)

> **Early version.** macOS is the most tested system. Linux and Windows builds are newer. Expect rough edges, and please [report them](https://github.com/ezcon-dev/ezcon-ide/issues).

## What it does

- **Many projects, one window.** Switch with one click. Idle projects cool down, then sleep: their language servers and processes stop, and tabs, cursor positions and unsaved text are kept on disk. You set the RAM budget.
- **Code intelligence without setup.** Syntax colours, completion, errors while you type, find references and rename across a project work without a language server. If a language server such as rust-analyzer or gopls is installed, Esu IDE uses it too.
- **Documents you can read, not just edit.** Markdown, LaTeX, PDF, Word, PowerPoint, spreadsheets, CSV, Jupyter notebooks, EPUB and more open as a document. Switch to the source, or see both side by side, with one click.
- **Web pages in a tab.** Click a link in a document or in Claude's answer and the page opens inside the window, handy for a site running on `localhost`. On macOS this is on; on Windows it is new and can be turned on in Settings; on Linux links open in your browser.
- **Claude Code, one account per project.** Several sessions in tabs, `/fork` and `/branch` to copy a conversation into its own tab, permission prompts, plan review, session history, optional AI suggestions while you write a prompt, and a graph of the subagents Claude starts. Esu IDE runs the Claude Code you installed and never reads or stores its tokens.
- **A browser Claude can use.** Ask Claude to try your web app: it opens a tab next to your code, clicks and types, checks phone widths and reads console errors. Sites outside your computer need your permission first. Each Claude session has its own tabs, and each project its own sign-ins. A page for MCP servers lets you add and sign in to other tools. macOS and Windows for the browser.
- **iOS and Android simulators in a tab.** Run your app next to its code. Claude can operate it too: ask it to go through the main flows and it reports what works and what breaks. Missing parts can be downloaded from the tab and removed when you are done. iOS needs macOS and Xcode.
- **Git.** Stage by file or by hunk, commit, diff, branches, a commit graph, and folders that contain several repositories. One GitHub account per project, through GitHub CLI.
- **Terminal, tasks and debugging** through the Debug Adapter Protocol.
- **Security checks.** Known vulnerabilities in your dependencies (matched on your machine), OWASP Top 10 code scanning with Semgrep, leaked-secret search with Gitleaks, and malware search in the project, a commit, a branch or a pull request with YARA-X.
- **Extensions** as sandboxed WebAssembly that must ask for each permission. VS Code extensions do not run here.
- **English and Vietnamese** interface. Other languages can be added by an extension.

## Install

Download a package from the [releases page](https://github.com/ezcon-dev/ezcon-ide/releases). If nothing is listed there yet, build from source.

| System | File |
|---|---|
| macOS 12 or later, Apple Silicon and Intel | `Esu-IDE-<version>-macos.dmg` |
| Windows 10 (1809) or later, x64 | `Esu-IDE-<version>-windows-x64-setup.exe`, or the `.zip` |
| Debian, Ubuntu 22.04 or later, x64 and ARM64 | `.deb` |
| Other Linux with glibc 2.35 or later | `.tar.xz`, extract and run `esu` |

The macOS app is signed and notarized by Apple. The Windows installer is not signed with a Microsoft certificate, so SmartScreen may warn you. `SHA256SUMS` on the release page lets you check any download.

OWASP scanning is not available on Intel Macs, because Semgrep has no build for them.

Optional: [Claude Code](https://claude.com/claude-code) for the Claude panel, and language servers for the languages you use.

## Build from source

You need a current stable [Rust](https://rustup.rs) toolchain and Git.

```sh
git clone https://github.com/ezcon-dev/ezcon-ide.git
cd ezcon-ide
cargo run --release -p esu-app
```

- **macOS:** install the Xcode Command Line Tools (`xcode-select --install`).
- **Linux:** install the packages listed in [release.yml](.github/workflows/release.yml), under the `linux` job.
- **Windows:** install Visual Studio Build Tools with the Windows SDK, and put the folder that holds `fxc.exe` on your `PATH`.

A plain build leaves out the bundled scanners. To make a full package, use `scripts/bundle.sh` (macOS app), `scripts/release-linux.sh` or `scripts/release-windows.sh`.

## What it connects to

There is no telemetry and no Esu IDE account. The app contacts these services:

| Service | When | Turn it off |
|---|---|---|
| GitHub releases of this project | When the app opens, then every 6 hours, to look for a new version. Packaged builds only | Settings |
| OSV, CVE List, CISA KEV, FIRST EPSS | Every few hours, to download vulnerability data. Your dependency names are not sent | Settings |
| semgrep.dev | When you run the first OWASP scan, to download the rules | Do not run the scan |
| GitHub (DataDog/guarddog) | When you search for malware, at most once a day, to download the rules | Do not run the search |
| The Git remote of the project | When you scan a pull request, to fetch it | Do not scan pull requests |
| Extension marketplaces | Only those you add yourself | Remove the marketplace |
| dl.google.com | When you open the Simulator tab without an Android emulator, to show the download size and license; the download starts only when you accept | Do not open the tab |
| Apple, through Xcode | When you press the button that downloads the iOS simulator | Do not press it |
| Websites | Only those you open, or that you allow Claude to open. Tabs left open load again when you come back to them. A page cannot open files on your computer, use the camera or download files | Settings, to open links in your browser |

Claude Code, language servers, Git, GitHub CLI, MCP servers and extensions make their own connections.

## Project layout

| Path | Contents |
|---|---|
| `crates/esu-app` | Windows, views and commands. The only crate that depends on GPUI |
| `crates/esu-core` | Projects, files, Git, language features, terminal, Claude Code protocol |
| `crates/esu-sim` | iOS and Android simulators, and the tools Claude uses to operate them |
| `crates/esu-ext` | Extensions, marketplace, updates and signatures |
| `engines/esu-sec` | Vulnerability matcher, a separate program with its own version |
| `engines/esu-pentest` | Runs security testing tools you installed, against your own systems. Not part of the packages |
| `sdk` | Rust SDK and examples for extensions |
| `docs` | [Writing extensions](docs/EXTENSIONS.md), [marketplace API](docs/MARKETPLACE-API.md), [design notes](docs/ESU-IDE-PLAN.md). In Vietnamese for now |

## Contributing

Bug reports, translations and code are welcome, in English or Vietnamese. Start with [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems [privately](SECURITY.md), not in an issue.

## License

[Apache License 2.0](LICENSE). Release packages also contain Semgrep, Gitleaks, YARA-X and other components under [their own licenses](third-party/NOTICE.md).

Esu IDE is an independent project. It is not made or endorsed by Anthropic, Semgrep, Gitleaks, Microsoft, Apple or Google. Claude is a trademark of Anthropic.
