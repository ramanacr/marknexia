# The sample handbook and per-screen help (Rust edition only)

Status: **proposed — requires Task 8 approval**

IDs use the prefix HELP. The .NET edition has no handbook and no F1 help; its Help menu has one dialog of shortcuts.

Scope: `crates/marknexia-win32/src/help.rs` (new: pages, contexts, links, the shortcut table), `crates/marknexia-win32/handbook/*.md` (new: the pages), `src/window/handbook.rs` (new: the handbook tab), the `HomeLink::Handbook` link in `src/documents.rs`, two `ChromeCommand` values and the F1 chord in `src/chrome_model.rs`, the F1 chord in `ShellAccelerator::is_command_chord` (`crates/marknexia-webview/src/host.rs`), two Help menu items in `src/window/toolbar.rs`, the focus rules and the dialog follow-up in `src/window/chrome.rs`, the link gate in `src/window/chrome/links.rs`, and the Help buttons and F1 handling in `src/window/dialogs.rs`, `preferences.rs` and `library_page.rs`. No .NET source, no frozen fixture and no `settings.json` property is changed.

Evidence class: unit-tested (page ids, links, headings, every context maps to a page, every documented shortcut exists in the key tables and every chord of the chrome table is documented, the handbook renders through the document pipeline with only page links). **Not run locally:** the native gate with a real desktop and WebView2 (`native_help.rs`, CI only), a screen reader.

## Observable differences

| ID | Condition | .NET oracle | Rust edition |
| --- | --- | --- | --- |
| HELP-1 | The handbook | None. | Help > **Handbook** opens eleven pages in a tab named "Handbook": contents, getting started, reading, navigation and shortcuts, folders and the library, collections, reading preferences, document details, settings and updates, accessibility, and privacy and offline use. The pages are Markdown in the program (`include_str!`). Nothing is written to the disk and the tab has no path. It is the shell's own Markdown, rendered through the document pipeline like the home page (themed template, sanitizer, page policy, high contrast through forced colors). One handbook tab exists: a second request selects it and shows the new page. The start page has a "Read the handbook" link. The tab follows a change of the theme. It is not saved in the session and has no recent-file entry. |
| HELP-2 | F1 | None. | **F1** (and Help > **Help for this screen**) opens the page for the part of the window that has the focus: the document, the document map and the find bar open Reading; the tab strip opens Navigation; the tree, the filter box and the path bar open Folders and the library; the recent list opens Collections; the theme list opens Reading preferences; any other toolbar or window part, and the start page, open Getting started; the handbook tab opens the contents. F1 also leaves the document (WebView2) for the shell, like Ctrl+I. F1 had no other use before. |
| HELP-3 | Dialogs | None. | The Document details, Reading preferences and Collections dialogs have a **Help** button (Alt+H), and F1 in any of them does the same. The troubleshooting, software components and update dialogs handle F1 (their page is Settings, updates and diagnostics). A modal dialog hides the tab, so Help closes the dialog first (as Close for details and Collections, as Cancel for Reading preferences: its unsaved choices are dropped; the removals made in Collections still apply) and the shell then shows the page. Only one shell dialog is open at a time, as before. |
| HELP-4 | Links stay in the app | — | Handbook links are same-page anchors `#mx-help-<id>`. In the handbook tab the shell follows only the exact ids of the eleven pages (`help::parse_link`); every other link and every other navigation of the page is ignored, so the handbook cannot open a file, a web address or another window. The pages contain no web address and no markup. |
| HELP-5 | Shortcut list | — | The shortcut table of the Navigation page is built from `help::SHORTCUTS`. A unit test checks that each entry is the answer of the key table it names (`route_chrome_key`, `keyboard::route_key`, `find::route_find_key`) and that every chord of `route_chrome_key` is listed, so a new accelerator without a handbook line fails the test. |
| HELP-6 | Wording | — | Own wording in short sentences (ASD-STE100 style: active voice, one idea in a sentence, steps as numbered lists). No marketing claims. The pages describe only behaviour that the program has. |
| HELP-7 | Existing Help menu | .NET `ShowHelp_Click` (a message box with shortcuts). | Unchanged: **Keyboard shortcuts**, Troubleshooting and diagnostics, Software components, Check for updates and About stay. The two new items come first. |
| HELP-8 | Accessibility | — | The Help buttons are standard push buttons, at least 44 DIPs high, with names and Alt+H. The handbook tab is a document like any other: headings, lists, links and a table with real structure. The new menu items have access keys. No control is added to the main window, so the keyboard gate's control set is unchanged. |

## Privacy

The handbook is read from the program. It makes no network request, stores nothing and records which page you read nowhere.

## Rollback

Revert the commits. The program then has no handbook and F1 does nothing, as before.
