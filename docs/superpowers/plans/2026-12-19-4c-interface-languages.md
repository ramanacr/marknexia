# Phase 4C plan: interface languages (Rust edition)

- Base: `main` 9326d94.
- Written 2026-12-19 by a planning agent; edited by the tech lead.
- Status: draft. It needs the owner's decision on the first languages (I18N-6) before PR 10.
- API behaviour checked on Microsoft Learn:
  - `GetUserPreferredUILanguages` with `MUI_LANGUAGE_NAME` returns a list ending in a double null, most preferred first. Call it once with a NULL buffer to get the size.
  - `LoadStringW` loads only from a module's resource table.
  - The MUI loader picks languages in this order: thread, process, user, system.

## 1. String inventory (approximate)

- **Total:** about 340 lines with English text in 41 files under `crates/marknexia-win32/src`.
- **Pure model files:**
  - `help.rs` 51 (13 page titles, 28 `SHORTCUTS` action texts)
  - `chrome_model.rs` 38
  - `accessibility.rs` 15 (UIA names)
  - `find.rs` 13
  - `documents.rs` 12 (`home_markdown`)
  - `theme.rs` 10
  - `editing.rs` 9
  - `library_search.rs` 8
- **`window/` files:**
  - `toolbar.rs`: about 45 menu items, 6 button names and the tagline.
  - `menu_theme.rs` 4: a static `MSAAMENUINFO` with fixed lengths and mnemonics.
  - `menu_strip.rs` 4.
  - `sidebar.rs` about 20, `dialogs.rs` 21, `chrome.rs` 21, `preferences.rs` 14, `library_page.rs` 12, `chrome/search.rs` 10, `chrome/library.rs` 5, `editing.rs` 5, `split.rs` 5, `shell_ops.rs` 5, `breadcrumb.rs` 4.
  - `caption.rs`, `status_paint.rs`, `tab_look.rs`, `details.rs`, `update_native.rs`: 1–2 each.
- **Dialogs:** they are built in memory (`Template::new(title)`, `item(...)`), so they already take their text at runtime. Widths are fixed in dialog units.
- **Handbook:** 13 pages in `handbook/*.md`, loaded with `include_str!`. `{{shortcuts}}` comes from `help::SHORTCUTS`.
- **Web side** (`bridge.js` 13, `passes.rs` 9, `textdiagram` 7, `math.rs` 5, `reading.rs` 3): stays English, because the parity gates check these bytes (I18N-7).
- **UIA:**
  - Native tests find elements by their English names, so they keep the default language.
  - AutomationIds (control ids, `"2079"`) never change.

## 2. Architecture

**Module.** New `crates/marknexia-win32/src/i18n.rs` (no HWND, unit-testable):
- A `strings!` macro creates `enum Key` and the English table `EN` from one list. English is the source of truth.
- `t(Key) -> &'static str` and `tf(Key, &[(&str, &str)])`, with named `{placeholders}`.
- **Fallback chain:** tag (`de-AT`), then neutral form (`de`), then `en`, per key. A missing key never panics.

**Resources.** One embedded JSON file per locale: `crates/marknexia-win32/locales/<tag>.json`, loaded with `include_str!` and parsed with `serde_json`, which the crate already depends on. STRINGTABLE was rejected for these reasons:
- Resources link only into the binary, so lib tests could not check the strings.
- Language selection by thread language would also change the language of system dialogs.
- Each string is limited to 4,097 characters, which is too short for handbook pages.
- It adds more rc.exe dependency.

**Pseudo-locale.** `qps-ploc` is generated from `EN` at runtime: accented letters, about 40% longer, wrapped in `[!! … !!]`.

**Handbook.** Use `handbook/<tag>/<page>.md`; each page falls back to English separately. Translate `SHORTCUTS` actions and key names (for example Strg).

**Menus.** Build each label as `t(label) + "\t" + chord`. The mnemonic is the `&` in the translated string. The `MSAAMENUINFO` data is built once per process (`'static`).

**Setting.**
- `InterfaceLanguage: Option<String>` in `marknexia-core/src/settings.rs`.
- Parsed leniently: a wrong type is ignored, and an unknown tag falls back to English.
- `skip_serializing_if = "Option::is_none"`, so the default settings.json stays byte-identical.
- Values: absent means English, `"system"` means follow Windows, or a shipped tag.
- "Follow Windows" uses `GetUserPreferredUILanguages`. Never call `Set*PreferredUILanguages` (I18N-5).

**Restart, not live switch.** Settings > Interface language shows a notice: "applies after restart".

## 3. Scope

- **Ship first:** `en` and the hidden `qps-ploc`, plus 2–3 real languages. Suggested: German, Spanish and Japanese. **Owner decision**, including who translates and who reviews.
- **RTL:** out of scope unless the owner asks.
- **Plurals:** a one/other rule table per language.
- **Numbers:** plain integers.

## 4. Tests

- **Unit tests in `i18n.rs`:**
  - every key exists in every locale;
  - placeholders match English;
  - mnemonics are unique within each menu;
  - no empty strings;
  - no unknown JSON keys;
  - every handbook page has a fallback;
  - pseudo text is longer than English and keeps its placeholders.
- **Source guard test:** fails on any new English literal in `src/**/*.rs` outside an allowlist.
- **Settings tests:** default document byte-identical; lenient parsing; written only when set.
- **New CI-only gate `tests/native_i18n.rs`:**
  - runs the app with `"InterfaceLanguage":"qps-ploc"` and finds controls by AutomationId;
  - checks that every UIA name is the full pseudo string;
  - checks that text fits inside its control and parent, for the toolbar, menu strip, status bar, sidebar header and all dialogs;
  - writes only JSON and PNG files.

## 5. PR order (each green on "CI result" and "Rust CI result")

1. Docs: `compat/decisions/interface-languages.md` (proposed) plus a README entry. Risk: low.
2. Core setting `InterfaceLanguage` with tests. Risk: low.
3. `i18n.rs`: keys, `EN`, resolver, pseudo-locale, unit tests, no callers yet. Risk: low.
4. Pure model strings (`chrome_model`, `documents`, `find`, `editing`, `library_search`, `theme`, `help` titles). Risk: medium.
5. Menus (`toolbar`, `menu_theme`, `menu_strip`, `chrome/library`). Risk: high (MSAA data, mnemonics, keyboard gate).
6. Dialogs (`dialogs`, `dialog_look`, `preferences`, `library_page`, `chrome/search`, `details`, `update_native`, `diagnostics`). Risk: medium (DLU widths).
7. Chrome (`sidebar`, `caption`, `breadcrumb`, `split`, `status_paint`, `tab_look`, `accessibility.rs`). Risk: high (UIA gates).
8. Language picker, restart notice, `native_i18n.rs` and the source guard. Risk: medium.
9. Handbook per locale, translated `SHORTCUTS` and key names. Risk: medium.
10. Real locales: one PR per language after the owner decides. Risk: low for code.

## 6. Decision records to propose

- **I18N-1:** opt-in `InterfaceLanguage`; default English; written only when set.
- **I18N-2:** "Follow Windows" uses `GetUserPreferredUILanguages`; fallback: tag, then neutral form, then English.
- **I18N-3:** embedded JSON with a compile-time `Key` enum; no STRINGTABLE or MUI.
- **I18N-4:** the language changes after a restart.
- **I18N-5:** system-owned UI follows the Windows language.
- **I18N-6:** first languages and the pseudo-locale (owner).
- **I18N-7:** web-side strings stay English (parity bytes).
- **I18N-8:** RTL out of scope.
- **I18N-9:** plural and number rules.
- **I18N-10:** translated handbook, with each page falling back to English.

## 7. Constraints

- Write all wording ourselves. Do not copy wording or look from Markvy, VS Code, Typora or Obsidian, and do not import their translation files.
- AutomationIds and control ids do not change.
- AV safety: tests write only JSON and PNG files; no PE bytes; no `.exe` or `.dll` files; no resource DLLs.
- Agents check API behaviour in Context7 and Microsoft Learn, use rust-analyzer when available, and run `cargo clippy -D warnings`.

## Owner decision I18N-6 (answered 2026-12-19, 10:50 IST)

- First real languages: **German, Spanish, Japanese, Telugu and Hindi**, plus English and the hidden `qps-ploc`.
- Translation: **AI drafts, owner reviews**. Agents write the translations. The owner, or a native speaker, checks each language before release.
- For Telugu and Hindi, check the font fallback for Indic scripts (Nirmala UI) and the shaping in GDI and DirectWrite text. Add these scripts to the clipping gate.
