# Interface languages (Rust edition only)

Status: **proposed — requires Task 8 approval**

IDs use the prefix I18N (I18N-1 to I18N-10). Every row below is proposed and requires Task 8 approval, except I18N-6, which the owner decided on 2026-12-19.

Scope: `crates/marknexia-win32/src/i18n.rs` (new: the `Key` enum, the English table, lookup with fallback, placeholders, plural rules, the pseudo-locale), `crates/marknexia-win32/locales/<tag>.json` (new: one embedded file per language), the `InterfaceLanguage` property in `crates/marknexia-core/src/settings.rs`, the window text, menus, dialogs and Preferences page in `crates/marknexia-win32/src/`, and the built-in handbook pages. Owner request: phase 4C, interface languages. The plan is `docs/superpowers/plans/2026-12-19-4c-interface-languages.md`. The .NET edition is English only. No .NET source and no frozen fixture is changed.

Evidence class: unit-tested (key table completeness for every locale, placeholder checks, the fallback chain, the plural tables, the pseudo-locale, the settings property, the menu label and mnemonic builder) and a native gate in CI that checks that translated text fits its controls. **Not run locally:** the native gate with a real desktop (CI only), a native-speaker review of each language (owner), a screen reader.

## Observable differences

| ID | Condition | .NET oracle | Rust edition |
| --- | --- | --- | --- |
| I18N-1 | The setting | None: the .NET edition has one language, English. | `settings.json` gains the Rust-only optional string property `InterfaceLanguage`. When it is absent, the interface is English. The value `"system"` means follow Windows. Any other value is a language tag that the program ships. The property is parsed leniently: a value of another type is ignored, and an unknown tag falls back to English. Neither rejects the file. It is written only when the user sets it, so a default settings file stays byte-identical to before. |
| I18N-2 | Follow Windows | Not applicable. | With `"system"`, the program reads the preferred user interface languages from Windows with `GetUserPreferredUILanguages` (language names, most preferred first) and picks the first one that it ships. Each key then falls back in this order: the full tag (for example `de-AT`), the neutral form (`de`), then English. A missing key never stops the program and never shows an empty label. The program only reads this list. It never changes the Windows language settings. |
| I18N-3 | Where the text lives | Not applicable. | The window text lives in one JSON file per language, embedded in the program at build time, with a compile-time `Key` enum. English is the source of truth: the enum and the English table come from one list. A unit test checks that no locale has a key that English lacks, and that every `{placeholder}` of a string appears in its translation. Windows STRINGTABLE resources and MUI language packs are not used, so the tests can check the strings without a linked binary, and handbook pages are not limited to the 4,097-character string size. |
| I18N-4 | When a change applies | Not applicable. | A change of the language applies after the next start of the program. The Preferences page shows a notice that says so. The window text is not rebuilt while the program runs. |
| I18N-5 | System-owned text | Not applicable. | Text that Windows draws (the system file dialogs, the system message-box buttons, the WebView2 context menu) follows the Windows language, not `InterfaceLanguage`. The program does not change the thread or process language to translate it. |
| I18N-6 | First languages | Not applicable. | **Owner decided 2026-12-19.** The first real languages are German, Spanish, Japanese, Telugu and Hindi, with English as the source and a hidden pseudo-locale (`qps-ploc`) for tests. The pseudo-locale is generated from the English table at run time: accented letters, about 40% longer, inside `[!! … !!]`. AI writes the first draft of each translation. The owner, or a native speaker the owner names, reviews each language before it is released. Telugu and Hindi need a font fallback check for Indic scripts (Nirmala UI) and a shaping check in both GDI and DirectWrite text. These scripts are added to the clipping gate. |
| I18N-7 | Text inside the document page | The page text is English. | Strings that the page scripts and templates produce (the bridge, diagnostics inside the page, the diagram shell) stay English. This keeps the page bytes identical to the .NET oracle and the parity fixtures unchanged. Only the native window is translated. |
| I18N-8 | Right-to-left languages | Not applicable. | Right-to-left languages are out of scope for this slice. No shipped language needs them. Mirrored layout is added only when the owner asks for such a language. |
| I18N-9 | Plurals and numbers | Not applicable. | Each language has a small plural rule table (one or other form) chosen by count. Numbers in the interface are plain integers with no digit grouping. The numbering system is not localized. |
| I18N-10 | Handbook | The handbook does not exist in .NET. | The built-in handbook pages (see `help-and-handbook.md`) can be translated per page. A page for the chosen language is used when it exists. Each page falls back to English on its own, so a partly translated handbook still works. The shortcut table shows translated action names and key names (for example Strg for Ctrl in German). |

## Security model

1. No row adds network access. The language files are part of the program. The program reads no translation file from disk, from a folder next to the program or from the network.
2. The strings are plain text from trusted embedded data. They are never passed to the page renderer, the sanitizer or a shell, and a placeholder value is inserted as text only.
3. The settings value is a short tag that is compared with the list of shipped tags. It is never used as a file path.
4. Automation identifiers and control identifiers do not change with the language, so assistive technology and tests that find controls by identifier keep working.

## Help

The handbook gains translated pages only as each language is released (I18N-10). Help > Keyboard shortcuts shows the translated action names for the chosen language.

## Rollback

Remove `InterfaceLanguage` (or set it to an empty value) and restart: the interface is English as before. A settings file with `InterfaceLanguage` stays readable by earlier builds, which ignore unknown properties. Removing the feature means reverting its commits.
