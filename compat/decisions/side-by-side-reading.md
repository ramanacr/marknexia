# Side-by-side reading (Rust edition only)

Status: **proposed — requires Task 8 approval**

IDs use the prefix SBS.

Scope: `crates/marknexia-win32/src/split.rs` (new: layout math, divider keys, the F6 rule, the scroll echo guard), `crates/marknexia-win32/src/window/split.rs` (new: the pane windows, the divider, the commands, focus, synchronized scrolling, session restore), the secondary pane placement and focus reports in `crates/marknexia-webview/src/session.rs` and `src/host.rs`, the `Ctrl+\` and `Ctrl+Shift+\` chords in `ShellAccelerator::is_command_chord`, two `ChromeCommand` values in `src/chrome_model.rs`, three View menu items in `src/window/toolbar.rs`, the `split` field of the stored session in `crates/marknexia-core/src/reading_state.rs`, and hooks in `src/window.rs`, `src/window/chrome.rs`, `src/window/chrome/links.rs`, `src/window/input.rs` and `src/window/reading_state.rs`. Owner request: batch 4A, side-by-side reading. The .NET edition has no split view. No .NET source, no frozen fixture and no `settings.json` property is changed.

Evidence class: unit-tested (layout math and minimum widths, pointer and keyboard divider clamping, the F6 rule, the scroll echo guard, session store compatibility, the chords, the secondary pane placement). **Not run locally:** the native gate with a real desktop and WebView2 (`native_split.rs`, CI only), a screen reader.

## Observable differences

| ID | Condition | .NET oracle | Rust edition |
| --- | --- | --- | --- |
| SBS-1 | Splitting the view | None. | View > **Side by side** (`Ctrl+\`, a check item) splits the document area vertically into a left and a right pane. The left pane shows the active tab, as before. The right pane opens with the same document, with its own WebView2 controller, scroll position, find state and reading progress. The command again closes the right pane. The second controller exists only while the view is split: it is created when the split opens and closed when it closes. Without the WebView2 runtime, or without a document, the status bar says why and nothing changes. |
| SBS-2 | A tab in the right pane | None. | View > **Show this tab in the right pane** (`Ctrl+Shift+\`) shows the active tab's document in the right pane (and splits the view first when needed). The tab strip keeps driving the left pane; the right pane's document is not a tab. Links followed in the right pane stay in the right pane. Back and forward (Alt+Left / Alt+Right, mouse buttons) work on the tab strip's documents only. |
| SBS-3 | Divider | — | An 8 DIP divider between the panes. Drag it with the pointer, or Tab to it and use Left and Right (2 % of the width per press; Ctrl for 10 %), Home and End (to the minimum width of either pane). Each pane keeps at least 240 DIPs; the left pane's share is stored as thousandths between 200 and 800 (default 500). The divider paints the accent color while it has the keyboard focus. |
| SBS-4 | Focus and F6 | F6 cycles the command bar, tab strip, repository, document, find bar and status bar (`FocusSurface::ORDER`). | When split, F6 from the left document moves into the right document before it continues to the find bar; the rest of the order is unchanged. A click in a pane, or Tab into it, makes it the pane the reader works in: a 3 DIP band at the top of each pane shows it (the accent color; the border color for the other pane, the window color in high contrast). Find (Ctrl+F, F3), the find count and the status bar's document facts follow that pane. Selecting a tab returns to the left pane. Single-pane focus order and Tab order are unchanged. |
| SBS-5 | Synchronized scrolling | — | View > **Synchronize scrolling** (a check item, available only while split, default off). When on, scrolling one pane scrolls the other to the same heading anchor when its document has it, else to the same share of its scroll range. A 400 ms guard ignores the echo from the pane that followed, so the panes do not chase each other. |
| SBS-6 | Session restore | Not applicable. | When the view is split at exit, the saved session (`reading-state.json`, RS-3) gets a `split` object: the right pane's document `path`, its `position`, `ratio`, `syncScroll` and `rightFocused`. The format version stays 1; a session without `split` is a single-pane session, and a single-pane session writes no `split` property, so older builds read the file unchanged and newer builds read older files. An invalid or wrongly typed `split` is dropped on its own (the tabs and positions survive); the ratio is clamped to 200–800; the path follows the same rules as tab paths (absolute, at most the path limit). At start the right pane opens after the tabs, after the same off-thread existence check; a missing file counts in the skipped-files notice. |
| SBS-7 | Reading progress | RS-4 records the active tab's document. | Both panes record reading progress for their own documents, with the same rules (heading anchor, else share of the scroll range). |
| SBS-8 | Accessibility | — | Each pane is a window with the UI Automation name **Left document** or **Right document**; the divider is a keyboard stop named **Document divider**, with the grip role (UI Automation control type Thumb), a value that says the left pane's share ("Left document 50 percent of the width") and a description of its keys. Reading preferences, the theme, high contrast, interface zoom and per-monitor DPI apply to both panes, because both documents render through the same pipeline and the layout is computed in DIPs at the window's DPI. Reload (F5), a theme change and the settings that reload the document render both panes again; a reading preference change applies to both loaded documents without a reload (RP-8). |
| SBS-9 | Single pane | — | Without a split the shell creates no pane windows, no divider and no second controller; the document area, Tab order, F6 order and layout are unchanged. |

## Help

The handbook (HELP-1) gains a **Side-by-side reading** page. While the window is split, F1 with the focus in either pane, its document or the divider opens that page (a new `HelpContext::SideBySide`). Both chords are in `help::SHORTCUTS`, so the Navigation page lists them.

## Keyboard

`Ctrl+\` and `Ctrl+Shift+\` use the key left of Enter on most layouts (`VK_OEM_5`). They did nothing before in either edition and were not taken by any other chord (`Ctrl+D`, `Ctrl+Shift+D`, `Ctrl+L`, `Ctrl+I` and the interface zoom chords are). Like `Ctrl+I`, they leave the document (WebView2) for the shell. With Alt (AltGr on layouts that type `\` with it) they are not chords. Help > Keyboard shortcuts lists them.

## Privacy

The saved session gains the path of the right pane's document and its position, in the existing local `reading-state.json`. Nothing is sent anywhere.

## Rollback

Removing the feature means reverting its commits. A `reading-state.json` written with a `split` object stays readable: earlier builds ignore the unknown property.
