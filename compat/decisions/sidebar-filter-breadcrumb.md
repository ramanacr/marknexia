# Repository filter box and breadcrumb path

Status: **proposed — requires Task 8 approval**

Scope: the Rust edition only (`crates/marknexia-win32`: `tree_filter.rs`, `breadcrumb.rs`, `window/breadcrumb.rs`, `window/chrome.rs`, `window/sidebar.rs`, `layout.rs`). The .NET edition has neither feature, so no v1 expected result changes. This record adds two shell features and states the rules the tests check.

Evidence class: implemented, compiled, and covered by headless tests (`tests/tree_filter.rs`, `tests/breadcrumb.rs`, `tests/chrome_model.rs`, `tests/layout.rs`) and by native UIA tests (`tests/native_chrome.rs`, `tests/native_keyboard.rs`) that run in CI.

## FILT-1 to FILT-5: filter box above the repository tree

| ID | Rule |
| --- | --- |
| FILT-1 | A filter box sits between the sidebar heading and the repository tree. It is shown only in the Repository view. Its UIA name is `Filter repository files`, its control type is Edit, and it is a Tab stop before the tree. |
| FILT-2 | A file matches when its path relative to the repository root, written with `/`, contains the text. The comparison ignores case (Unicode lowercase on both sides). The text is trimmed, and `\` counts as `/`. The relative path ends with the file name, so a match in the name is a match in the path. Folders do not match on their own. |
| FILT-3 | Every folder above a match stays in the tree and is expanded. Folders without matches are hidden. The repository root always stays. An empty box shows the full tree with the lazy expansion of the unfiltered view. |
| FILT-4 | Typing starts a 200 ms debounce timer. The tree is reduced on a worker thread from the in-memory tree (no file I/O), so the window stays responsive in a large repository. The result is dropped when the text or the tree changed meanwhile. At most 2,000 matching files are kept. The heading then says `first 2,000 matches`. Otherwise the heading says the count (`no matches`, `1 match`, `N matches`), and the same text goes to assistive technology as a notification. |
| FILT-5 | Escape in the box clears the text and shows the full tree at once. An empty box leaves Escape to the shell, so it still closes the find bar. Enter and Down apply the text at once and move focus to the tree. |

Reason: the tree holds up to 100,000 files, so a filter that walked the file system or filled every folder on the UI thread would freeze the window. The cap keeps the tree control small.

## CRUMB-1 to CRUMB-5: breadcrumb path

| ID | Rule |
| --- | --- |
| CRUMB-1 | A row below the find bar and above the document shows `Repository › folder › subfolder › document` for the active document. A document outside the repository, or with no repository open, shows only its file name. The row is hidden when the tab has no document. |
| CRUMB-2 | Each folder segment is an owner-drawn Button and a Tab stop. Control IDs are 2060 to 2066. UIA names are `Repository (reveal in tree)` and `<folder> (reveal in tree)`. The document name (ID 2067) is plain text and not a Tab stop. The focus ring is the same two-pixel ring as the toolbar buttons. High contrast uses the system colors. |
| CRUMB-3 | Space, Enter and a click on a folder segment reveal that folder in the tree. The pane opens in the Repository view if it was closed or showing another view, a filter that hides the folder is cleared, the folders above it expand, and the folder is selected with keyboard focus in the tree. A folder that is not in the tree (for example cut off by a scan limit) shows a warning in the diagnostics bar. |
| CRUMB-4 | At most five folders show by name. A deeper path gets an ellipsis segment after `Repository`. Its name is `… (reveal hidden parent folder in tree)`, and it reveals the nearest folder that has no segment. |
| CRUMB-5 | In a narrow window the document name shrinks first, then the widest folder segments shrink to one common width with an end ellipsis, and the last segments are cut off at the row edge. The segment text keeps its full text as the UIA name. |

## Differences from the shell's other rules

* **Target size.** The breadcrumb row is 32 DIPs high, below the 44-DIP target in `shell-chrome-differences.md`. The row is a dense path bar, and a taller row would take vertical space from the document on every window. The filter box is 28 DIPs high inside a 40-DIP row. Both are listed here as exceptions, like the other 44-DIP exceptions in `shell-chrome-differences.md`. They stay keyboard-operable with full UIA names, and the segments have a wide target (at least 56 DIPs).
* **F6.** F6 still cycles the same surfaces as before. It does not stop on the breadcrumb row. Tab and Shift+Tab reach every segment.
* **Order of rows.** The document column is now the find bar, the breadcrumb row, the diagnostics bar and the document.
* **Tab order.** Filter box, tree label, tree (sidebar); find bar; breadcrumb segments; diagnostics; status. The document follows the last chrome stop, as in A11Y-4.

## Tests

* `tests/tree_filter.rs`: matching, case, separators, parents kept, order, cap, summaries, deep trees.
* `tests/breadcrumb.rs`: relative paths, the ellipsis rule, width planning.
* `tests/chrome_model.rs`: `TreeArena::folder_chain`.
* `tests/layout.rs`: the breadcrumb row in the document column.
* `tests/native_chrome.rs`: the filter box through the UIA Value pattern, and a folder segment through the UIA Invoke pattern.
* `tests/native_keyboard.rs`: the new controls in the expected control types and in the required Tab stops.
