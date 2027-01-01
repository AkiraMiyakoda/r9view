# Translating r9view

r9view uses [Project Fluent](https://projectfluent.org/fluent/guide/). You can contribute a translation by editing a UTF-8 text file. No Rust changes are required.

1. Start with [the English catalog](i18n/en/r9view.ftl). For a new language, copy it to `i18n/<language>/r9view.ftl`. Use a language tag such as `fr` or `pt-BR`. Prefer the base language when the translation works across regions.
2. Translate the values after `=`. Keep message IDs and variable names unchanged. You can move variables to suit the grammar of your language.
3. For a partial translation, omit entire untranslated messages. Missing entries fall back to English. Keep comments that explain the variables.
4. Submit the catalog in a pull request. Mention any strings that need more space or context.

## Example

The application supplies the file extension without a dot. The translation controls where the dot and the warning appear.

```ftl
status-extension = { $label } ⚠ Extension .{ $extension }
```

The [Japanese catalog](i18n/ja/r9view.ftl) uses the same variables.

```ftl
status-extension = { $label } ⚠ 拡張子 .{ $extension }
```

## Preview on Linux

The catalogs are embedded at build time. Rebuild after editing them. Replace `ja` with your language tag.

```sh
cargo test --locked
LANGUAGE=ja LC_ALL=ja_JP.UTF-8 cargo run --locked
```

Check the empty window, right-click menu, filter submenu and file chooser. Drop a non-image file into the window to see an error toast. Menu labels have limited space. The application adds keyboard shortcuts separately.

The desktop portal supplies its own buttons and may follow the desktop session's language. System and decoder diagnostics inside error messages may also use a different language.
