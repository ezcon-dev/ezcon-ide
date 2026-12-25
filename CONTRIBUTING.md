# Contributing to Esu IDE

Thank you for helping. You can write in English or Vietnamese, in issues, pull requests and code comments. / Bạn có thể viết bằng tiếng Việt.

## Reporting a bug

Open an [issue](https://github.com/ezcon-dev/ezcon-ide/issues/new/choose) and include the version text from **Help > About Esu IDE**. For security problems, follow [SECURITY.md](SECURITY.md) instead.

## Sending a change

1. For anything larger than a small fix, open an issue first so we can agree on the approach.
2. Build the app as described in the [README](README.md#build-from-source).
3. Make the change, with a test for new behaviour in `esu-core` or `esu-ext`.
4. Run the tests:

   ```sh
   cargo test --workspace --locked
   ```

   If you touched an engine or the SDK, test that too. They are separate workspaces:

   ```sh
   cargo test --locked --manifest-path engines/esu-sec/Cargo.toml
   ```

5. Open a pull request that says what changes for the user and how you checked it.

## Rules that are easy to miss

- **Interface text is written in Vietnamese in the source** and translated in `crates/esu-app/i18n/en.json`. Wrap it in `t("…")` or `tr!("…")`. A test fails when a string has no English translation. If you do not write Vietnamese, say so in the pull request and we will add it.
- **Only `esu-app` may depend on GPUI.** Logic that can be tested without a window belongs in `esu-core`, `esu-doc`, `esu-ext` or `esu-sim`.
- **Nothing slow on the drawing thread.** Reading many files, running programs and network calls go to a background thread.
- **Prefer missing an error to showing a false one.** This applies to the built-in error checker.
- **Never read, store or forward Claude tokens.** Sign-in belongs to Claude Code.
- **Do not copy code from Zed's editor crates.** They are GPL. GPUI itself is Apache-2.0 and fine to use.
- **New dependencies** need a license compatible with Apache-2.0. Avoid GPL and AGPL.
- **Paths, programs and permissions differ by system.** Use the helpers in `crates/esu-core/src/os.rs`.

## Adding a language to the interface

Interface translations can be shipped as an extension without changing this repository. See [docs/EXTENSIONS.md](docs/EXTENSIONS.md) and the French sample in `sdk/examples/ocean-theme`.

## License of contributions

Contributions are accepted under the [Apache License 2.0](LICENSE), as described in section 5 of the license. There is no separate agreement to sign.

Everyone taking part is expected to follow the [code of conduct](CODE_OF_CONDUCT.md).
