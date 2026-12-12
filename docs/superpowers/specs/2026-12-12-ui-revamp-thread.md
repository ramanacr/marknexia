# Marknexia Rust + Win32 edition: UI revamp design spec

Status: **design approved by the owner (2026-12-12)**. Owner decisions: D-1 yes, D-3 yes (list rows and dialog buttons 36 DIPs; toolbar buttons stay 44), D-7 no (no dark popup menus); the other D-items follow the recommendation column of section 11. The implementation is recorded phase by phase in `compat/decisions/ui-revamp.md` (UI-1 ...), which still needs Task 8 approval.

Companion file: `assets/2026-12-12-ui-revamp-thread-mockup.html` (static, no network). Open it in Edge on Windows 11, so that Segoe UI Variable and Segoe Fluent Icons render.

Source basis (read from `origin/main`): `crates/marknexia-win32/src/{theme.rs, layout.rs, window.rs, chrome_model.rs, accessibility.rs}`, `src/window/{chrome.rs, toolbar.rs, style.rs, sidebar.rs, menu_theme.rs, split.rs, breadcrumb.rs, dialogs.rs, preferences.rs, library_page.rs, details.rs}`, `src/window/chrome/{library.rs, search.rs, bookmarks.rs}`, `crates/marknexia-rendering/{assets/github-markdown.css, src/template.rs}`, `crates/marknexia-win32/tests/native_{chrome,accessibility,keyboard,high_contrast}.rs`, `tests/theme.rs`, `crates/marknexia-rendering/tests/support/asset_patches.rs`, `compat/decisions/{accessibility-gates, shell-chrome-differences, library-and-home}.md`, `branding-docs/brand/BRAND-GUIDELINES.md`, `branding-docs/logo/marknexia-symbol.svg`, and the screenshots in `.claude/screenshots/2026-12-12/`.

---

## 1. Diagnosis of the current UI

Facts from the screenshots and the code:

1. Five stacked horizontal bands take 172 DIPs (device-independent pixels) before the document starts: system caption (32), native menu bar (about 20), command bar (44), document tabs (44), breadcrumb row (32).
2. Every band has a different fill and a one-pixel rule. The window reads as a stack of unrelated strips.
3. The dark theme uses the "metallic radium" lime accent (`#B7FF3C`). It is not a brand colour and it has no relation to the blue and cyan symbol.
4. The light theme uses cyan (`#06B6D4`) as the accent. Cyan on white is 2.4:1, so the selected-tab line and focus marks are weak.
5. The theme selector is a large bordered combo box ("Theme: System") that is the heaviest object in the command bar.
6. The sidebar selector, the tree, the lists and the dialogs use default control geometry and default system dialogs. The dialogs look like Windows 7 property sheets.
7. The document CSS is a lightly recoloured GitHub stylesheet. Headings use GitHub rules, so the page reads as "GitHub in a window".
8. The home page is a plain Markdown list.

## 2. Visual direction: "Thread"

The Marknexia symbol has a document "M" and, below it, a cyan line with a node at each end. That line stands for links, anchors and repository navigation. The revamp makes this **thread** the one signature element, and keeps everything else quiet.

* **The thread** is a 2-DIP cyan line with round nodes. It marks "where you are": under the selected tab, as the outline's reading path (read sections filled, the current heading a filled node), as the document's section markers, as the reading-progress meter in the status bar, and as the `hr` rule in documents.
* **Two layers, not five strips.** A single "deck" surface holds the title band, command bar, sidebar and status bar. The document is a "sheet" that sits on the deck: lighter in both themes, with a hairline edge and an 8-DIP rounded top-left corner. On Windows 11 the deck shows the Mica Alt backdrop in the title band.
* **Ink and blue.** Neutrals are custom blue-grey inks (not stock slate). Brand blue `#2563EB` is the only action colour (links, focus, primary buttons, selection). Brand cyan is reserved for the thread. Nothing else is coloured.
* **Native geometry.** Windows 11 metrics: 4-DIP grid, 4/6/8-DIP radii, Segoe UI Variable optical sizes, Segoe Fluent Icons, DWM rounded corners and shadows for popups and dialogs. It must read as a Windows app, not as a web page in a frame.

Self-review against generic defaults: no cream background, no lime or acid accent on near-black, no gradient washes, no identical card grid with one radius, no all-caps eyebrows. The dark theme is blue-ink navy (`#0C1320`), taken from the brand "Dark" colour, not a neutral near-black. It is not the VS Code layout (no activity bar, no menu inside the caption), not Typora (no chrome-less page), not Obsidian (no ribbon or graph-view styling). The thread is from the Marknexia symbol, so it belongs to no other product.

## 3. Design tokens

All sizes are DIPs. Code converts with `Dip::to_pixels` and the interface zoom factor. Hairlines are `max(1, floor(scale))` physical pixels and snap to the pixel grid.

### 3.1 Colour roles

New `Palette` roles. The left column is the new name; "was" gives the current field that the role replaces, so the migration is mechanical.

| Role | Was | Use |
| --- | --- | --- |
| `deck` | `background` | Base layer: title band, command bar, sidebar, status bar. |
| `deck_hover` | `hover` | Hover fill on the deck (buttons, rows, tabs). |
| `deck_pressed` | `accent_pressed` (misused) | Pressed fill on the deck. |
| `sheet` | `surface` | Document column, find bar, dialogs' content area, popups. |
| `sheet_subtle` | `elevated` | Code blocks, table headers, dialog footer band, input fields. |
| `raised` | new | Selected tab pill, selected segment, tooltip. |
| `hairline` | `subtle_border` | Dividers, sheet edge, card edges (decorative, no contrast rule). |
| `stroke_strong` | `border` | Input and control borders (3:1 against its background). |
| `text` | `text` | Primary text. |
| `text_secondary` | `text_secondary` | Captions, inactive tabs, metadata (4.5:1). |
| `text_tertiary` | `text_disabled` | Disabled text and placeholder. |
| `primary` | `accent` | Links, focus ring, selected-state marks, primary button fill. |
| `primary_hover` | `accent_hover` | |
| `primary_pressed` | `accent_pressed` | |
| `on_primary` | `on_accent` | Text on `primary` fill. |
| `selection` | new | Selected list row fill. |
| `thread` | new | The thread line and nodes (3:1 against `deck` and `sheet`). |
| `success`, `warning`, `danger`, `info`, `important` | same (+`important`) | Severity text, glyphs and callout tones. |

### 3.2 Light theme ("Daylight")

| Role | Hex | Contrast (measured) |
| --- | --- | --- |
| deck | `#EDF1F6` | |
| deck_hover | `#E1E7EF` | |
| deck_pressed | `#D6DEE8` | |
| sheet | `#FFFFFF` | |
| sheet_subtle | `#F5F7FA` | |
| raised | `#FFFFFF` | |
| hairline | `#D5DCE5` | decorative |
| stroke_strong | `#8592A3` | 3.16:1 on sheet |
| text | `#0F172A` (brand Ink) | 15.7:1 on deck |
| text_secondary | `#4B5768` | 6.5:1 on deck, 7.3:1 on sheet |
| text_tertiary | `#8A95A5` | disabled only |
| primary | `#2563EB` (brand Primary) | 5.2:1 on sheet, 4.6:1 on deck |
| primary_hover | `#1D4ED8` | |
| primary_pressed | `#1E40AF` (brand Primary Dark) | |
| on_primary | `#FFFFFF` | 5.2:1 |
| selection | `#DCE7FB` | text 14.3:1 on it |
| thread | `#0891B2` | 3.25:1 on deck, 3.7:1 on sheet |
| success / warning / danger | `#1A7F37` / `#9A6700` / `#C42B1C` | 5.1 / 4.9 / 5.7:1 on sheet |
| info / important | `#2563EB` / `#7C3AED` | 5.2 / 5.7:1 |

### 3.3 Dark theme ("Ink")

| Role | Hex | Contrast (measured) |
| --- | --- | --- |
| deck | `#0C1320` (from brand Dark `#0B1220`) | |
| deck_hover | `#18212F` | |
| deck_pressed | `#1E2838` | |
| sheet | `#111A29` | |
| sheet_subtle | `#172234` | |
| raised | `#1C2739` | |
| hairline | `#233047` | decorative |
| stroke_strong | `#62728D` | 3.6:1 on sheet |
| text | `#E6ECF4` | 14.7:1 on sheet |
| text_secondary | `#9DAABD` | 7.4:1 on sheet, 6.8:1 on sheet_subtle |
| text_tertiary | `#66748A` | disabled only |
| primary (text, focus) | `#7AAEFF` | 7.8:1 on sheet |
| primary fill (buttons) | `#2563EB` with `#FFFFFF` text | 5.2:1 |
| primary_hover / pressed | `#8DB8FF` / `#5C95F5` | |
| selection | `#1D3357` | text 10.6:1 |
| thread | `#22D3EE` | 9.7:1 on sheet |
| success / warning / danger | `#5BD98A` / `#F2C14E` / `#FF7A85` | 9.8 / 10.4 / 7.0:1 |
| info / important | `#7AAEFF` / `#B79CFF` | 7.8 / 7.7:1 |

Dark needs two primary values: `primary` (text and marks) and `primary_fill` (button fills). Add `primary_fill` to `Palette`; in light both are `#2563EB`.

### 3.4 Sepia and Dusk (kept; re-mapped)

The Rust-only Sepia and Dusk themes stay (RP-1). Their existing values map to the new roles; only `thread`, `selection`, `raised` and `stroke_strong` are new.

| Role | Sepia | Dusk |
| --- | --- | --- |
| deck / sheet / sheet_subtle / raised | `#EFE6D4` / `#FBF6EC` / `#F4ECDD` / `#FFFCF5` | `#1A1E26` / `#222730` / `#2A2F38` / `#2E333D` |
| hairline / stroke_strong | `#DCCDB0` / `#8C7B60` (3.8:1) | `#363B46` / `#7A8394` (3.9:1) |
| text / secondary | `#3B2F22` / `#6B5C48` | `#C9CDD4` / `#979CA6` |
| primary / selection | `#9A5B1E` / `#EADBC0` | `#8FB8DE` / `#2D3A4D` |
| thread | `#2F7A80` (4.0:1) | `#7FC8D6` (8.9:1) |

### 3.5 High contrast mapping

High contrast keeps system colours only (gate `uia-native-high-contrast`). No Mica, no transparency, no shadows, no thread colour, classic frame (section 5.1).

| Role | System colour |
| --- | --- |
| deck, sheet, sheet_subtle | `COLOR_WINDOW` |
| raised | `COLOR_BTNFACE` |
| hairline, stroke_strong | `COLOR_WINDOWTEXT` (one pixel) |
| text, text_secondary | `COLOR_WINDOWTEXT` |
| text_tertiary | `COLOR_GRAYTEXT` |
| primary, thread, selection | `COLOR_HIGHLIGHT` |
| on_primary, text on selection | `COLOR_HIGHLIGHTTEXT` |
| links (document) | `COLOR_HOTLIGHT` (Chromium forced colours) |
| hover | one-pixel `COLOR_HIGHLIGHT` frame, no fill |
| button text / face | `COLOR_BTNTEXT` / `COLOR_BTNFACE` |
| severities | `COLOR_WINDOWTEXT`; the glyph carries the meaning |

The thread in high contrast is a `COLOR_HIGHLIGHT` line. Reading-progress fill uses `COLOR_HIGHLIGHT` on a `COLOR_WINDOWTEXT` one-pixel track.

### 3.6 Typography

Faces: Segoe UI Variable (named instances Small, Text, Display); fallback Segoe UI. Icons: Segoe Fluent Icons; fallback Segoe MDL2 Assets (`style::icon_face` already does this). Code: Cascadia Code, then Cascadia Mono, then Consolas.

| Token | Face | Size / line | Weight | Use |
| --- | --- | --- | --- | --- |
| `caption` | Variable Small | 12 / 16 | Regular | Status bar, secondary row text, shortcut hints |
| `body` | Variable Text | 14 / 20 | Regular | Buttons, tabs, lists, inputs |
| `body_strong` | Variable Text | 14 / 20 | Semibold | Selected tab, current outline row, dialog labels |
| `section` | Variable Text | 12 / 16 | Semibold | Sidebar heading ("Document map"), dialog group headings |
| `wordmark` | Variable Display | 14 / 20 | Semibold | "Marknexia" in the title band |
| `dialog_title` | Variable Display | 20 / 28 | Semibold | Dialog headline |
| `icon` | Fluent Icons | 16 | | Command and row glyphs |
| `icon_small` | Fluent Icons | 12 | | Chevrons, close-tab glyph |

Sentence case everywhere. No all-caps labels.

### 3.7 Spacing, radii, metrics

Spacing scale: 2, 4, 8, 12, 16, 20, 24, 32, 40, 48.

Radii: `r_control` 4 (inputs, checkboxes, crumbs), `r_button` 6 (buttons, tabs, list-row pills, segments), `r_surface` 8 (sheet corner, dialogs, cards, code blocks, callouts), `r_pill` height/2 (progress track, thread nodes).

| Metric | Value | Was |
| --- | --- | --- |
| Title band (integrated frame) | 44 | system caption 32 + menu bar ~20 |
| Command bar | 44 (button faces 32, hit area 44 × 40 minimum) | 44 |
| Document tab pill | 32 high, 120–240 wide, hit area full band height | 44-DIP strip row |
| Sidebar width | 280 (220–520) | same |
| Sidebar list and tree rows | 36 | 44 (outline, recent), 32 (tree) — owner decision D-3 |
| Document header (breadcrumb row) | 36 | 32 |
| Find bar | 44 | 44 |
| Status bar | 28 | 24 |
| Splitter | 6 hit, 1 visible | same |
| Dialog buttons | 32 face, 36 hit; min width 96 | 44 |

### 3.8 Elevation

| Level | Object | How |
| --- | --- | --- |
| E0 | deck | Mica Alt in the title band (integrated frame), solid `deck` elsewhere |
| E1 | sheet | `sheet` fill + `hairline` edge, 8-DIP top-left corner |
| E2 | selected tab, selected segment, tooltip | `raised` fill + `hairline` stroke + one-pixel lower stroke at 8% `text` |
| E3 | menus, combo drop-downs, tooltips, dialogs | top-level windows: DWM shadow, `DWMWA_WINDOW_CORNER_PREFERENCE` (`DWMWCP_ROUNDSMALL` popups, `DWMWCP_ROUND` dialogs) |

No blur or drop shadows are drawn inside the client area. This keeps GDI-hosted child controls and Direct2D surfaces consistent.

### 3.9 Motion

| Token | Duration | Curve | Use |
| --- | --- | --- | --- |
| `fast` | 83 ms | decelerate (0, 0, 0, 1) | Hover fill in, pressed |
| `normal` | 167 ms | decelerate | Thread slide between tabs, segment slide, selection move |
| `slow` | 250 ms | decelerate | Sidebar show/hide width, find bar reveal |
| exit | 0.6 × enter | accelerate (1, 0, 1, 1) | Hover out, close |

Motion runs only when `SPI_GETCLIENTAREAANIMATION` is on and the Reading preferences "Reduce motion" is off. Otherwise state changes are instant. No idle or looping animation. One animation clock per window (`SetTimer` at 15 ms while any transition runs, stopped when idle), so nothing ticks at rest.

### 3.10 Iconography

Segoe Fluent Icons code points (same as MDL2 where the current code already uses them):

| Command | Glyph | Command | Glyph |
| --- | --- | --- | --- |
| Toggle sidebar | `E8A0` | Find | `E721` |
| Back / Forward | `E72B` / `E72A` | Theme (light / dark) | `E706` / `E708` |
| Reload | `E72C` | Close tab | `E711` (12 DIPs) |
| Open file | `E8E5` | Favorite (off / on) | `E734` / `E735` |
| Open folder | `ED25` | Side by side | `E89A` |
| Copy anchor | `E8C8` | Reveal in Explorer | `E8A7` |
| Chevron right / down | `E76C` / `E70D` | Recent | `E823` |
| Info / Warning / Error | `E946` / `E7BA` / `EA39` | Caption min / max / restore / close | `E921` / `E922` / `E923` / `E8BB` |

## 4. Window anatomy

### 4.1 Integrated frame (Windows 11, not high contrast)

```
+--------------------------------------------------------------------------------------------+
| [M] Marknexia  ( README.md  x ) ( guide.md  x ) ( api.md  x )        drag area   [_][#][X]  | 44  title band (Mica Alt)
|                  ●────────●                                                                 |
| [|] File View Settings Help  |  <  >  (R)                    [Open] [Folder]  | (F) [*System v]| 44  command bar (deck)
+---------------------+----------------------------------------------------------------------+
| [Outline|Repository|Recent files]  ╭ OpenPDF › docs › guide.md                    (☆) (⧉) |  36  document header
| Document map    (⎘) │                                                                     |
| ●  Marknexia        │           # Getting started                                         |
| ●  Overview         │                                                                     |
| ●  Install          │           Body text, 16/26, 72 characters per line ...              |
| ◉  Configure  <cur> │                                                                     |
| ○  Troubleshoot     │                                                                     |
| ○  Reference        │                                                       (sheet)        |
|      (deck)         │                                                                     |
+---------------------+----------------------------------------------------------------------+
| 2,101 words   10 min read   Modified 12 Dec 2026          ●━━━━━○──── 34%    100%          | 28  status bar (deck)
+--------------------------------------------------------------------------------------------+
```

* The sidebar, command bar and status bar have no fill change and no rules between them: they are one deck.
* The sheet starts at the document header. Its top-left corner is rounded (8 DIPs) and drawn by the header row, because the WebView2 window is rectangular and starts below that row.
* With the sidebar hidden the sheet's left edge has an 8-DIP deck margin, so the corner still shows.

### 4.2 Classic frame (high contrast, Windows 10, or the fallback setting)

The system caption and the native menu bar (`SetMenu`) stay, as today. The tab strip becomes a 44-DIP row under the command bar, with the same pills. All other components are the same. The high-contrast gate therefore keeps measuring the system caption and the native menu.

## 5. Components

Each component lists anatomy, states, accessibility and the files that own it. "Keep" means the control ID (AutomationId), UIA name, UIA control type and keyboard behaviour do not change.

### 5.1 Title band and window frame

Anatomy (integrated frame, 44 DIPs): 12 padding, symbol 20 × 20 (brand PNG, drawn as now by `toolbar::paint_brand`, moved), 8 gap, wordmark "Marknexia" (`wordmark`, static 2041, keep "exposed once"), 16 gap, tab strip, drag area, caption buttons 46 × 44 each.

Techniques:
1. `DwmSetWindowAttribute(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TABBEDWINDOW)` (Mica Alt; "tabbed window" fits a tabbed reader). Skip when the build is below 22621, when transparency effects are off (`HKCU\...\Personalize\EnableTransparency = 0`), or in high contrast. Fallback: solid `deck`.
2. `DWMWA_USE_IMMERSIVE_DARK_MODE` follows the effective theme (exists in `apply_window_theme`). Stop setting `DWMWA_CAPTION_COLOR` in the integrated frame (it would cover Mica). Keep `DWMWA_BORDER_COLOR` = `hairline`.
3. `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND`.
4. `WM_NCCALCSIZE` removes the caption only (keeps the resize borders). `DwmExtendFrameIntoClientArea` with top margin = band height. The band area is painted with alpha 0 (black via `BLACK_BRUSH` on the extended frame, or a Direct2D clear with alpha 0) so Mica shows through.
5. The tab strip window (`MarknexiaRustTabStrip`) moves into the band. To show Mica behind it, it is created with `WS_EX_NOREDIRECTIONBITMAP` and draws through a DirectComposition visual with a premultiplied-alpha flip-model swap chain (Direct2D device context). If DirectComposition fails, it paints an opaque `deck` fill (the band then shows solid `deck`, which is the high-contrast and Windows 10 look too).
6. Hit testing (`WM_NCHITTEST` in the shell window proc): caption buttons return `HTMINBUTTON`, `HTMAXBUTTON` (this enables the Windows 11 snap-layouts flyout), `HTCLOSE`; the band outside tabs and buttons returns `HTCAPTION`; the top 4 physical pixels return `HTTOP` (resize). The tab strip child returns `HTTRANSPARENT` from its own `WM_NCHITTEST` for points between and after tabs, so dragging works there.
7. Caption buttons are painted by the shell (no child windows), as Windows does. Hover `deck_hover`; close hover `#C42B1C` with white glyph; pressed one step darker. `WM_NCMOUSELEAVE` clears hover. Right-click on the band and Alt+Space open the system menu (`GetSystemMenu` + `TrackPopupMenu`, then `WM_SYSCOMMAND`).
8. Window title (`SetWindowTextW`, `window_title`) is unchanged: the taskbar, Alt+Tab and UIA still read "Marknexia — README.md".

States: active / inactive window (inactive: wordmark and tab text use `text_tertiary`, the thread uses `text_tertiary`), maximized (no top resize band; band keeps 44), full screen is not in scope.

Accessibility: caption buttons need UIA elements. Use the system's own non-client UIA (the shell keeps `WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX` styles; only the painting and the non-client size change), so Narrator still reports "Minimize", "Maximize", "Close" title-bar buttons. The native keyboard gate must confirm this (risk R-6).

### 5.2 Document tab strip

Keep: the strip window class, the `AccessibilityTree` provider (TabControl "Document tabs", TabItems, one "Close Tab" button per item), Ctrl+Tab / Ctrl+Shift+Tab / Ctrl+W, keyboard focus behaviour (A11Y-3), width rules (`Dip::TAB_MIN_WIDTH`, `TAB_MAX_WIDTH`, no scrolling).

Anatomy per tab: pill 32 high, `r_button` 6, 12 padding left, title (`body`, end ellipsis), 8 gap, close button 24 × 24 (glyph `E711` at 12). Pills sit on the band's lower 38 DIPs, 4 apart.

| State | Fill | Text | Extra |
| --- | --- | --- | --- |
| rest | none | `text_secondary` | close glyph hidden (shown at hover / selected / keyboard focus) |
| hover | `deck_hover` | `text` | close glyph shown |
| pressed | `deck_pressed` | `text` | |
| selected | `raised` + E2 strokes | `text`, `body_strong` | **thread**: 2-DIP line from 12 DIPs in to 12 DIPs before the end, 3 DIPs above the pill bottom, with a 5-DIP node at each end |
| keyboard focus | as state | | 2-DIP `primary` focus ring, 1 DIP outside the pill |
| close hover | close button `deck_pressed` circle | | |

Motion: when the selection changes, the thread slides from the old pill to the new one (`normal`). Without motion it jumps.

New element (optional, owner decision D-4): an "Open file in new tab" button (`E710`, 32 × 32, UIA Button) right after the last pill, same as Ctrl+T.

Owner: `window.rs` `paint_tabs`, `tab_proc`, `track_tab_hover`, `select_tab_at`; `accessibility.rs` `update_tab_strip_bounds` (bounds now in the band).

### 5.3 Command bar

Keep every button ID, name and tooltip: 2001 Toggle sidebar, 2002 Back, 2003 Forward, 2004 Reload document, 1001 Open Markdown file, 2005 Open repository folder, 2008 Find in document, 2007 Theme (ComboBox).

Order: Toggle sidebar · menu strip (integrated frame only, 5.4) · divider · Back · Forward · Reload · flexible gap · Open · Folder · divider · Find · Theme.

| Element | Face | Rest | Hover | Pressed | Disabled |
| --- | --- | --- | --- | --- | --- |
| Icon button | 36 × 32, `r_button` | no fill, glyph `text` | `deck_hover` | `deck_pressed`, glyph `text_secondary` | glyph `text_tertiary`, no hover |
| Labelled button (Open, Folder) | 32 high, 12 padding, glyph + 8 + label | `sheet` fill + `hairline` stroke | `sheet_subtle` | `deck_pressed` | |
| Divider | 1 × 20, `hairline` | | | | |
| Theme field | 32 high, glyph (sun `E706` / moon `E708` / half `E793` for System) + label "System" + chevron `E70D` | no fill | `deck_hover` | `deck_pressed` | |

Every button's hit area stays at least 44 × 44 DIPs (native gate), larger than its face; the face is centred. The Theme field is an owner-drawn `CBS_DROPDOWNLIST` combo box as now (UIA ComboBox "Theme"), 120 DIPs wide (was 150 with the "Theme:" prefix; the glyph replaces the prefix). Its drop-down list is a rounded E3 popup with rows 32 high, each with the theme glyph, the selected row with the `primary` check `E73E`.

Compact layout (< 720 DIPs): labels collapse (Open and Folder become 44-DIP icon buttons), the wordmark hides, the Theme field shows the glyph only (44 wide). Same breakpoint as today.

The brand symbol and tagline move out of the command bar: the symbol and wordmark go to the title band (5.1); the tagline (2042) moves to the home page and About. In the classic frame the symbol and wordmark stay at the left of the command bar, after Toggle sidebar.

Owner: `toolbar.rs` `BUTTONS`, `OPEN_FACE`, `plan`, `layout`, `draw_button`, `bar_line` (removed: no rule under the bar), `draw_theme_item`, `paint_brand`, `create_tooltips` (tool count changes if D-4 or 5.6 header buttons are added).

### 5.4 Menu strip (integrated frame only)

The native menu bar cannot live under a custom caption. In the integrated frame it is replaced by a **menu strip**: four text buttons "File", "View", "Settings", "Help" (32 high, 10 padding, `body`) inside the command bar.

* The strip opens the **existing** popup menus (`GetSubMenu` of the HMENU built by `toolbar::create_menu`) with `TrackPopupMenuEx(TPM_LEFTALIGN | TPM_TOPALIGN | TPM_VERTICAL, ...)`, anchored under the item. All menu IDs, items, check marks, accelerators text and `sync_menu` updates are unchanged; `WM_COMMAND` arrives as today.
* Keyboard: Alt or F10 alone focuses "File" with the strip in menu mode; Left/Right move; Down/Enter/Space open; Esc closes; Alt+F/V/S/H open the menu directly (`menu_char` logic moves to the strip). While a popup is open, Left/Right switch to the next popup (`WM_MENUSELECT` + `MN_GETHMENU`, standard menu-bar emulation via a `WH_MSGFILTER` hook).
* UIA: a small fragment provider exposes a MenuBar "Application" with four MenuItems (names "File", "View", "Settings", "Help", access keys Alt+F …, ExpandCollapse pattern). The popups remain system menus, so their items stay UIA MenuItems.
* The classic frame keeps `SetMenu` and `menu_theme.rs`.

Owner: new `window/menu_strip.rs`; `menu_theme.rs` (classic only); `chrome.rs` `menu_handle`, `route_accelerator`; `accessibility.rs` (new provider).

### 5.5 Sidebar

Container: on `deck`, no right border (the sheet's edge is the divider). Padding 8 left and right.

**View selector** (keep: native tab control 1003, UIA TabControl "Sidebar view", items "Outline", "Repository", "Recent files", 44-DIP item height as hit area). Painted as a segmented control: track 32 high, `r_button`, `deck_hover` fill; selected segment `raised` + E2, label `body_strong` `text`; rest labels `text_secondary`. The selected segment slides (`normal`). Focus ring around the focused segment.

**Heading row** (keep: static heading, 2018 Copy heading anchor, 2019 Reveal in File Explorer, 44-DIP buttons): 36 high, label `section` `text_secondary` ("Document map", "Repository", "Recent files"; "Repository (incomplete)" kept), icon button at right (face 28, hit 44 × 36 — owner decision D-3 covers this).

**Filter box** (keep: edit 2050, label 2051): a borderless `EDIT` child inside a painted field: 32 high, `r_control`, `sheet` fill, `stroke_strong` one-pixel border, search glyph `E721` at left in `text_secondary`, placeholder "Filter files" in `text_tertiary` (`EM_SETCUEBANNER`). Focus: border becomes 2-DIP `primary` bottom edge plus 1-DIP `primary` frame.

**Outline list** (keep: list 2011 "Document outline", owner-drawn list box, click / Enter jumps): the **reading thread**.
* Rows 36 high. One vertical thread line at x = 20, 2 DIPs wide, through all rows.
* Each heading has a node on the line: level 1 ring 10, level 2 ring 8, level 3+ dot 6.
* Sections above the current position: line and nodes in `thread` (filled). Current heading: filled node 10 with a 3-DIP `sheet` halo, row text `body_strong` `text`, row fill `selection`. Below: line `hairline`, nodes `stroke_strong` rings.
* Text starts at 36 + 14 × (level − 1), `body`; level ≥ 3 in `text_secondary`. Ellipsis at the end.
* Hover: `deck_hover` pill (inset 4, `r_button`). Selected (keyboard) = current.
* The position comes from the page's `scrollChanged` report that reading progress already uses (`reading_state.rs`), so no new bridge message is needed.

**Repository tree** (keep: `SysTreeView32` 2012, names, lazy expand, filter, reveal): restyled through `NM_CUSTOMDRAW` (`CDDS_ITEMPREPAINT` → draw the row, return `CDRF_SKIPDEFAULT`). Rows 36 (`TVM_SETITEMHEIGHT`), 16-DIP indent step, chevron `E76C`/`E70D` (`icon_small`, `text_secondary`), folder glyph `E8B7` and Markdown file glyph `E8A5` in `text_secondary`, name in `body`. Selected: `selection` pill + 3-DIP `primary` bar at the left of the pill. Hover: `deck_hover` pill. Library roots (LIB) show their folder name in `body_strong`; an unavailable root shows "Unavailable" in `warning` caption text after the name.

**Recent files** (keep: list 2013): rows 52 high (two lines: name `body`, folder `caption` `text_secondary` with path ellipsis), the clock glyph `E823` at left.

**Splitter** (keep: 2014 "Resize sidebar", keyboard resize): 6-DIP hit area, invisible at rest; hover and drag show a 2-DIP `primary` line; keyboard focus shows the same line plus a focus ring.

Owner: `sidebar.rs` `create_mode_selector`, `paint_selector`, `selector_item_width`, `draw_row`, `draw_outline_item`, `draw_recent_item`, `paint_splitter`, tree creation in `create`; `chrome.rs` `on_draw_item`, `on_notify` (custom draw), `control_color`; `style.rs` `sidebar_colors`, `indicator`.

### 5.6 Document header (breadcrumb row)

Keep: crumb buttons 2060–2067 (Buttons, tab stops), document name static, the model in `crate::breadcrumb`.

36 high, top of the sheet, `sheet` fill. The left end draws the sheet's 8-DIP rounded corner and its `hairline` edge. Crumbs: 28 high, 8 padding, `body` `text_secondary`, hover `sheet_subtle` + `text`; separator chevron `E76C` 12 in `text_tertiary`; the document name in `body_strong` `text`. A `hairline` under the row only when the document is scrolled (the page's `scrollChanged` report), otherwise none.

Right end (new, optional, owner decision D-5): "Favorite document" toggle (`E734`/`E735`, Ctrl+D) and "Side by side" toggle (`E89A`), 28 faces, 36 hit, UIA Buttons with toggle state, same commands as the menu items. They make two existing commands visible.

Owner: `window/breadcrumb.rs`, `breadcrumb.rs` (width rules: subtract the new buttons), `layout.rs` `BREADCRUMB_HEIGHT`.

### 5.7 Find bar

Keep: find edit 1004, count 1010, Previous / Next / Close buttons and names, Ctrl+F, F3, Shift+F3, Enter, Esc.

A 44-DIP row at the top of the sheet (under the header), `sheet` fill, `hairline` under it. Left-aligned group: field 280 × 32 (`r_control`, search glyph, the edit inside, `stroke_strong` border, focus as filter box), count `caption` `text_secondary` ("3 of 12"; "No results" in `danger`), Previous `E70E`, Next `E70D`, then the Close button `E711` at the right end of the row. Reveal: the row height animates 0 → 44 (`slow`) when motion is on.

Owner: `find.rs` (model), `input.rs` (find controls), `layout.rs` `find_bar`.

### 5.8 Diagnostics bar (info bar)

Keep: 2020 text (starts with the severity word), 2021 Close, 2022 icon, behaviour from CHROME-6.

An inset card inside the sheet: 8 margin, `r_surface`, fill = tone at 10% over `sheet`, one-pixel border = tone at 35%, glyph (`E946` / `E7BA` / `EA39`) in the tone colour, text `body` `text`, Close 32 face. Tones: info `info`, warning `warning`, error `danger`. Height 44 (single line) as now.

### 5.9 Status bar

Keep: status static 1005 (not a tab stop, A11Y-1), its texts from `doc_details`.

28 high on `deck`, no rule above. Left: the status text in `caption` `text_secondary`. Right (painted, not separate UIA elements; the text already says the percentage): reading-progress meter 96 × 4, `r_pill`, track `hairline`, fill `thread`, a 6-DIP node at the fill end; then the interface zoom "100%" in `caption` (shown only when zoom ≠ 100%, ZOOM-x). While rendering, the status text shows "Rendering …" and the meter is hidden.

Owner: `window.rs` status painting, `window/details.rs`, `layout.rs` `STATUS_HEIGHT` (24 → 28).

### 5.10 Side-by-side divider and panes

Keep: pane windows "Left document" / "Right document", divider keyboard stop and keys, ratio persistence (SBS).

Two sheets side by side with an 8-DIP `deck` gutter between them (no visible bar). The divider is the gutter: hit area 8 wide; at hover and drag a 2-DIP `primary` line with a 24 × 4 grip of three dots in its middle; keyboard focus adds the focus ring. Each pane gets its own document header row; the focused pane's header shows the thread (2 DIPs) along its bottom edge, the other pane none. That makes "which pane has focus" visible without colour fills.

Owner: `split.rs` `paint_divider`, `paint_pane`, `divider_proc`, `place`.

### 5.11 Search documents dialog and other dialogs

All dialogs keep the in-memory `DLGTEMPLATE` system dialog (native Tab order, access keys, Enter/Esc, UIA names from labels), their control IDs and their texts. They get one shared look from `dialogs.rs`:

1. Frame: `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND`, immersive dark mode in dark themes, `DWMWA_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW` (Mica on the caption only; the client stays opaque). Classic look in high contrast.
2. Font: `DS_SETFONT` "Segoe UI Variable Text" 9 pt (14 DIP body). A `dialog_title` static (new, `SS_NOPREFIX`) at the top of the content when the dialog has a heading.
3. Layout: 24 padding; label column 132 wide; field column fills; 12 between rows; group headings `section` with 20 above.
4. Footer band: `sheet_subtle` fill, 64 high, `hairline` top edge, buttons right-aligned 8 apart; a secondary action (Restore defaults, Remove) at the left.
5. Buttons: standard `BUTTON` push buttons painted through `NM_CUSTOMDRAW` (so `BS_DEFPUSHBUTTON` and the dialog manager still work): 32 face, min width 96, `r_button`. Default (primary) button: `primary_fill` with `on_primary` text; others `sheet` + `hairline` stroke. Focus ring 2 DIPs `primary`.
6. Combo boxes: `CBS_OWNERDRAWFIXED`, 32 high, `r_control`, `stroke_strong` border, chevron `E70D`; the Color theme combo draws a 16 × 12 swatch (sheet + thread line) before each theme name.
7. Check boxes ("Reduce motion"; "Remote images"): keep `BS_AUTOCHECKBOX` (UIA CheckBox, Toggle pattern) and paint a toggle switch through `NM_CUSTOMDRAW`: 40 × 20 track, `r_pill`; off = `stroke_strong` border + `text_secondary` knob; on = `primary_fill` track + white knob; label right of it.
8. Colours: `WM_CTLCOLORDLG` / `WM_CTLCOLORSTATIC` / `WM_CTLCOLOREDIT` / `WM_CTLCOLORLISTBOX` from the tokens; high contrast returns the system brushes, as today.

Dialog-specific:
* **Reading preferences** (preferences.rs): groups "Appearance" (Color theme), "Text" (Body font, Text size, Line spacing, Reading width), "Motion" (Reduce motion toggle). Optional (D-6): a 120-DIP preview card at the right that paints one heading and two lines with the chosen font, size and spacing (owner-drawn static, decorative, not a UIA element beyond its name "Preview").
* **Search documents** (chrome/search.rs): the query field is a 36-DIP search field at the top (as 5.7), options as toggles below, results list rows 52 (file name `body_strong`, heading `caption`, snippet `caption` `text_secondary`), progress as an indeterminate 2-DIP `thread` bar under the field (static when motion is off), status line in `caption`.
* **Collections** (library_page.rs): the "Show" combo becomes the first row; list rows 52 (name + folder, or heading + document); Remove at the footer's left.
* **Troubleshooting, Software components, Document details, About, Help-for-this-screen**: the same frame; About gets the symbol (64), the wordmark, the tagline and the version.

Owner: `dialogs.rs` `Template`, `BUTTON_HEIGHT`, `DEFAULT_BUTTON`, new `dialog_look` helpers; each dialog module's `WM_INITDIALOG` and `WM_NOTIFY`/`WM_DRAWITEM` handlers.

### 5.12 Tooltips and popups

Tooltips (`TTF_SUBCLASS` window): `raised` fill (dark: `#1C2739`), `body` text, 8 × 6 padding, `DWMWCP_ROUNDSMALL`. Shortcut text after the label in `text_secondary` ("Reload  F5"). Popup menus stay system menus (Windows 11 already rounds and shadows them). Dark popup menus need the undocumented `SetPreferredAppMode`; not used unless the owner approves (D-7).

## 6. Document styles (WebView2 page)

Delivered as one **appended layer** at the end of `github-markdown.css`, recorded as one `parity-asset-patch` block in a new decision record `compat/decisions/ui-revamp.md`, so `parity_v1` and `math_oracle` keep comparing against the frozen .NET pages plus the patch. The layer overrides the CSS variables per `data-theme` (light, dark, sepia, dusk, system via `prefers-color-scheme`) with the token values of section 3, then restyles elements. The reading preferences style element (`marknexia-reading`) still comes after it and wins for font, size, width and spacing.

| Element | Rule |
| --- | --- |
| page | `background: var(--sheet)`; `.markdown-body` max-width from reading width (Standard ≈ 760 px), padding 40 48 96; body 16 px / 1.65 Segoe UI Variable Text; `font-variant-numeric: tabular-nums` in tables only |
| h1 | 34 / 1.2, Segoe UI Variable Display, 600, letter-spacing −0.01em, margin 0 0 16, **no border** |
| h2 | 24 / 1.3, 600, margin-top 2.2em, no border; a **section node** in the left gutter: 8-px `thread` ring, `position:absolute; left:-28px`, shown when the gutter is ≥ 40 px |
| h3 / h4 | 20 / 1.35 600; 16 / 1.4 600 |
| h5 / h6 | 14 600 `text`; 14 600 `text_secondary` (no capitals) |
| p, li | margin 0 0 1em; lists 1.5em indent; nested lists 0.25em gap |
| a | `primary`; underline 1 px, offset 3 px, colour `primary` at 40%; hover underline 100% |
| inline code | Cascadia Code 0.875em, `sheet_subtle` fill, 1 px `hairline`, radius 4, padding 0.1em 0.35em |
| pre | `sheet_subtle`, 1 px `hairline`, radius 8, padding 16, 13.5 / 1.6; when the copy control exists (code-copy metadata), a 32-px header row with the language in `caption` `text_secondary` and the copy button at right |
| syntax colours | light: keyword `#7C3AED`, string `#1A7F37`, number `#B45309`, type `#0E7490`, comment `#64748B` italic; dark: `#B79CFF`, `#5BD98A`, `#F2A25E`, `#4FD1E8`, `#8391A7` |
| blockquote | 2-px `stroke_strong` left rule, 16 padding, `text_secondary` |
| callouts (NOTE, TIP, IMPORTANT, WARNING, CAUTION) | radius 8, fill tone 8%, 1 px border tone 30%, no left bar; title row: Fluent glyph (`E946`, `E82F`, `E8C9`, `E7BA`, `EA39`) + label, 14 600 in the tone colour |
| table | `border-collapse: separate; border-spacing: 0`; outer 1 px `hairline`, radius 8, overflow clip; header `sheet_subtle` 13.5 600; cells 8 12; row rules `hairline`; no zebra, no vertical rules |
| task list | `appearance:none` 16-px box, radius 4, 1.5 px `stroke_strong`; checked = `primary_fill` + white check `E73E`; checked item text `text_secondary` (no strike-through) |
| hr | 2 px `hairline` line with a centred 8-px `thread` ring (the thread motif) |
| img | radius 6; the "Image unavailable" fallback becomes a dashed `stroke_strong` 1 px box with the image glyph `EB9F` and the alt text in `caption` |
| kbd | Cascadia 0.8em, 1 px `stroke_strong`, 2-px bottom, radius 4 |
| mark / search hits | existing `--marknexia-search-*` variables re-pointed: current hit `thread` fill with `deck` text; other hits `primary` at 25% |
| focus | `:focus-visible` 2 px `primary` outline, 2 px offset |
| mermaid / text diagrams | colours read from the same variables; no change to the renderers |
| forced colours | `@media (forced-colors: active)` removes fills, the gutter node and the hr node; keeps borders |

## 7. Home page

The home tab stays a rendered built-in page (CHROME-27) with the same links (`HomeLink`) and texts. Changes:

1. `template.rs` adds `data-page="home"` on `<html>` for the home page only (a new `PageKind` argument; documents unchanged, so parity is unaffected).
2. `documents.rs` `home_markdown` emits a fixed structure: a top `h1` "Marknexia", a paragraph with the tagline, an `h2` "Start" + a list of four links, an `h2` "Recent documents" + a list, an `h2` "Favorites" + a list or the empty-state paragraph, and a closing paragraph for drag and drop.
3. The CSS layer styles `[data-page="home"]`:
   * Hero: the symbol (inline SVG data URI of `marknexia-symbol.svg` as `h1::before`, 56 px), "Marknexia" 40 / 48 Display 600, tagline 16 `text_secondary`. Left-aligned to the reading column, not centred.
   * Start: the four links as a 2 × 2 grid of action tiles (each 72 high, radius 8, `sheet_subtle`, 1 px `hairline`, Fluent glyph 20 in `primary`, title `body_strong`, the shortcut as `kbd` at the right). Hover: border `primary`. The grid becomes one column below 560 px.
   * Recent documents and Favorites: two columns ≥ 900 px, one column below. Rows: file glyph, name `body_strong`, folder `caption` `text_secondary`, "34% read" at the right when the reading progress is known (text from the existing progress data; `home_markdown` already has the recent list).
   * Empty states keep the current guidance texts ("The documents you open appear here.", "Press Ctrl+D in a document to add it to your favorites.").
   * Drop hint: one line in `caption` with the thread motif above it.

## 8. Accessibility rules (all phases)

1. Control IDs (AutomationIds), UIA names, control types and patterns stay as listed in sections 5.x. New elements get names in the same style. The tests list them.
2. Tab order stays CHROME-12 + A11Y-4: title-band tabs, command bar, sidebar, document header, find bar, diagnostics bar, then the document; F6 cycles surfaces. The integrated frame adds the menu strip after Toggle sidebar.
3. Focus visibility: every focusable custom-painted element draws a 2-DIP `primary` ring (high contrast: `COLOR_WINDOWTEXT`) only while keyboard cues are on (`WM_UPDATEUISTATE` / `UISF_HIDEFOCUS`), as today.
4. Text contrast ≥ 4.5:1, control boundaries and state marks ≥ 3:1 (all values in section 3 are measured). A new pure test computes these ratios from `palette()` for every theme (section 10).
5. Colour never carries meaning alone: severity has glyph and word; the current outline row has weight and fill as well as the node; the selected tab has the raised pill as well as the thread.
6. Target size: chrome buttons keep the 44-DIP hit area. List rows and dialog buttons move to 36 DIPs (D-3). Both exceed WCAG 2.2 SC 2.5.8 (24 × 24).
7. High contrast: classic frame, system colours only, no Mica, no thread colour, no motion change needed. The gate thresholds (COLOR_WINDOW ≥ 96% of chrome, brand colours < 0.01%) stay.
8. DPI: per-monitor v2. Every metric through `Dip::to_pixels` and the zoom factor; Direct2D render targets use the window DPI (`SetDpi`) and draw in DIPs, or draw in physical pixels with the same snap helper as GDI. `WM_DPICHANGED` recreates text formats and DirectComposition surfaces. Caption-button and band hit tests use the window DPI, not the system DPI.
9. Motion: section 3.9. Reduced motion is honoured from Windows and from Reading preferences.

## 9. Implementation plan

Each phase is one pull request, sized for one agent, mergeable on its own, with the native gates green in CI. Phases 1–5 keep the current frame; phase 6 adds the integrated frame behind a check, so the risky part comes last and can be dropped without losing the rest.

### Phase 0 — Tokens and decision record

* `theme.rs`: extend `Palette` with the roles of 3.1 (keep old field names as aliases for one release, or rename in one pass); new values for Light, Dark, Sepia, Dusk; HC mapping 3.5; add `Metrics` (3.7) and `Motion` (3.9) constants.
* `layout.rs`: no change yet.
* `window.rs` `apply_window_theme`: caption colour = `deck` (classic frame).
* New `compat/decisions/ui-revamp.md` (UI-1 …) with status "proposed", recording every visible change of the revamp as it lands; the owner approves it.
* Tests: `tests/theme.rs` replaces `dark_palette_uses_the_approved_metallic_radium_tokens` and `light_palette_preserves_existing_marknexia_tokens` with the new values; new `contrast_floor_holds_for_every_theme` test (4.5:1 text, 3:1 `stroke_strong` and `thread`).
* Risk: the high-contrast gate only reads system colours, so it is unaffected. Visual result: recoloured current UI. Small PR.

### Phase 1 — Direct2D / DirectWrite paint engine

* `Cargo.toml`: add windows features `Win32_Graphics_Direct2D`, `Win32_Graphics_Direct2D_Common`, `Win32_Graphics_DirectWrite`, `Win32_Graphics_Dxgi_Common`.
* New `window/render2d.rs`: per-thread `ID2D1Factory1` and `IDWriteFactory`; a `DcTarget` wrapper over `ID2D1DCRenderTarget` (`BindDC` to the owner-draw / paint HDC, premultiplied, `D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE`); cached `IDWriteTextFormat` by (face, size, weight, dpi); helpers `fill_round`, `stroke_round`, `text`, `glyph`, `line`, `node` (thread node), `focus_ring`; `D2DERR_RECREATE_TARGET` handling; a GDI fallback when factory creation fails (keeps the current `style.rs` functions).
* `style.rs` `fill_round`, `frame_round`, `draw_text` delegate to `render2d` (antialiased corners, grayscale or ClearType text matching GDI ClearType).
* First users: `toolbar.rs` `draw_button`, `draw_theme_item`, and `window.rs` `paint_tabs` (tab pills + thread, classic position).
* Tests: unit tests for geometry helpers (pixel snapping, node positions, pill rects per DPI 96/120/144/192). Native gates unchanged (no size changes).
* Risks: text rendering differences (DirectWrite vs GDI) visible in the same window → use DirectWrite for all owner-drawn text in this phase; device loss on RDP → recreate per paint (DC targets are cheap). AV-safe build note: no new binary assets.

### Phase 2 — Command bar and tab strip look

* `toolbar.rs`: new faces and states (5.3), Theme field 120 DIPs with glyph, dividers, no bar rule; brand symbol + wordmark kept at left in this phase (classic frame), tagline 2042 hidden from the bar and moved to About.
* `window.rs` `paint_tabs`, `track_tab_hover`: pills, close-glyph visibility, thread indicator; strip row stays under the command bar.
* `style.rs`: hover tracking unchanged; add the animation clock (`window/anim.rs`, 3.9) but use it only for tab thread slide and hover fades.
* Tests to update: `native_chrome.rs` `the_compact_layout_collapses_labels_and_closes_the_pane` (Theme width 150 → 120, compact 86 → 44), `the_brand_tooltips_and_open_button_follow_dotnet` (tagline 2042 no longer on screen; brand pixel probe positions). `toolbar.rs` unit tests `a_crowded_wide_bar_drops_the_theme_prefix_then_the_details`.
* Risks: tooltip count (nine tools) unchanged unless new buttons; keep. Compact breakpoint unchanged.

### Phase 3 — Deck, sheet, header, find bar, info bar, status bar, split

* `layout.rs`: `STATUS_HEIGHT` 28, `BREADCRUMB_HEIGHT` 36, new `SHEET_MARGIN` (8 when the sidebar is hidden), `ShellLayout::compute` returns a `sheet` rect; the WebView rect is the sheet minus header/find/diagnostics rows.
* `window.rs`: parent paint draws the deck and the sheet corner; status bar paint (5.9) with progress meter; `chrome.rs` `control_color` for the new fills.
* `window/breadcrumb.rs`, `breadcrumb.rs`: 5.6 (without the optional D-5 buttons unless approved).
* `input.rs` find controls + `find.rs` rendering: 5.7. `window/diagnostics.rs`: 5.8. `split.rs`: 5.10.
* Tests: `tests/layout.rs` (new heights, sheet rect, every DPI), `native_chrome.rs` breadcrumb and diagnostics positions, `native_split.rs` divider width (6 → 8 hit), `native_keyboard.rs` order unchanged (verify).
* Risks: WebView2 bounds off by a pixel at fractional DPI → reuse `bounds_of` and the existing pixel rounding; the high-contrast gate's "COLOR_WINDOW on 96% of the chrome" must still hold (the sheet corner and meter use system colours in HC).

### Phase 4 — Sidebar

* `sidebar.rs`: segmented selector (`paint_selector`), heading row, filter field frame (`create` + parent paint), outline thread (`draw_outline_item` + a per-list "current index" from reading state), recent rows (`draw_recent_item`), tree custom draw (new `draw_tree_item` from `chrome.rs` `on_notify` `NM_CUSTOMDRAW`), splitter (`paint_splitter`).
* Row heights 36 (if D-3 approved; else keep 44 and 32 and only restyle).
* Tests: `native_chrome.rs` outline-item size assertions and `the_view_items_always_fit_the_pane`; `sidebar.rs` unit tests (`tree_chevrons_never_fade_out` adapts to the glyph chevrons); `native_accessibility.rs` names unchanged.
* Risks: custom-drawn tree must keep UIA (it does: the tree view stays the provider); filter with library roots; long names ellipsis; keyboard focus ring in tree (draw it ourselves when `CDIS_FOCUS` and keyboard cues on).

### Phase 5 — Document CSS layer and home page

* `crates/marknexia-rendering/assets/github-markdown.css`: one appended layer (section 6); `compat/decisions/ui-revamp.md`: the matching `parity-asset-patch` block (`find` = the file's current last rule, `replace` = that rule + the layer).
* `template.rs`: `PageKind::{Document, Home, Handbook}` → `data-page` attribute for non-document pages only.
* `documents.rs` `home_markdown`: section 7 structure; `bookmarks.rs` `home_page` passes the reading progress for recent items.
* Tests: `parity_v1`, `math_oracle` (patch applied), `tests/documents.rs` home Markdown tests (texts "Read. Explore. Understand." kept), new snapshot of the home page HTML.
* Risks: the sanitizer must keep the list structure; WebView2 forced colours; the page policy (R-10, checked: `data:` images allowed, no `@font-face`).

### Phase 6a — Menu strip

* New `window/menu_strip.rs` (5.4) with its UIA provider in `accessibility.rs`; `menu_theme.rs` stays for the classic frame. A temporary setting `use_menu_strip` (off by default) so the strip lands and is tested before the frame changes.
* Tests: new native test `menu_strip_opens_every_menu_with_mouse_and_keyboard` (Alt, F10, Alt+F/V/S/H, Left/Right across popups, Esc); `native_chrome.rs` and `native_keyboard.rs` menu tests run in both modes.
* Risks: menu-mode keyboard emulation (`WH_MSGFILTER`) edge cases; Narrator announcing the strip as a menu bar.

### Phase 6b — Integrated frame

* `window.rs`: `WM_NCCALCSIZE`, `WM_NCHITTEST`, `WM_NCMOUSEMOVE` / `WM_NCLBUTTONDOWN` / `WM_NCLBUTTONUP` / `WM_NCMOUSELEAVE` for caption buttons, `DwmExtendFrameIntoClientArea`, backdrop and corner attributes (5.1); frame mode decision function `frame_mode(build, high_contrast, setting) -> FrameMode::{Integrated, Classic}` (pure, unit-tested); live switch on `WM_SETTINGCHANGE` (high contrast on → classic, `SetMenu` restored; off → integrated).
* Tab strip into the band; DirectComposition surface for Mica-transparent tabs (`Win32_Graphics_DirectComposition`, `Win32_Graphics_Dxgi`, `Win32_Graphics_Direct3D11` features) with opaque fallback.
* `accessibility.rs` `update_tab_strip_bounds` for the band position.
* Tests: `native_chrome.rs` (menu bar via strip in integrated mode), `native_accessibility.rs` (tab bounds), `native_keyboard.rs` (order: tabs first), `native_high_contrast.rs` (asserts classic frame under HC), new `frame_mode` unit tests, manual check of snap layouts (hover maximise), Aero Snap drag, double-click maximise, Win+Arrow, mixed-DPI monitor moves.
* Risks: R-5 to R-8 below. This is the biggest PR; if it is too large, split the DirectComposition transparency into 6c and ship 6b with an opaque band.

### Phase 7 — Dialogs

* `dialogs.rs` shared look (5.11 items 1–8); apply in `preferences.rs`, `library_page.rs`, `chrome/search.rs`, `details.rs`, troubleshooting and SBOM dialogs, About.
* Tests: native dialog tests keep IDs and names; button-height assertions 44 → 36 (D-3); keyboard order unchanged.
* Risks: `NM_CUSTOMDRAW` on push buttons needs comctl32 v6 (the manifest must already select it; verify); default-button visuals.

### Phase 8 — Motion and finishing

* Animation clock users: segment slide, outline current-node move, find bar reveal, sidebar show/hide, hover fades everywhere; all gated by 3.9.
* Optional items approved by the owner: D-4 new-tab button, D-5 header buttons, D-6 preferences preview, D-7 dark popup menus.
* Tests: unit tests for the easing and the clock stop; native test that toggles `SPI_SETCLIENTAREAANIMATION` off and checks that a tab switch repaints the final state at once.

Order rationale: 0 → 1 → 2 make the biggest visible change with almost no test churn. 3 and 4 change geometry (layout tests). 5 is independent (rendering crate) and can run in parallel with 3 or 4. 6a/6b carry the most risk and are optional for a good result. 7 and 8 are independent of 6.

## 10. Test strategy

1. **Pure tests first** (run anywhere, no desktop): `theme.rs` values and the new contrast test; `layout.rs` rects for DPI 96/120/144/168/192 and zoom steps; `frame_mode`; tab pill and thread geometry; easing; breadcrumb width rules with the new header buttons.
2. **Native gates in CI** (x64 and ARM64, existing workflow): every phase keeps all 13 gates green; each PR lists the assertions it changes and why, and records them in `compat/decisions/ui-revamp.md`.
3. **Pixel probes**: extend the high-contrast gate's capture helper with a light/dark probe: sample the deck, sheet, selected-tab thread and focus ring colours at known points and compare with `palette()` (tolerance for ClearType and DWM).
4. **Evidence screenshots** per phase (Light, Dark, Sepia, Dusk, high contrast; 100% and 150%; compact width), attached to the PR, taken on CI or a free desktop — not on the owner's loaded PC.
5. **Manual owner checks** (from `docs` owner checklist): Narrator pass of title band, menu strip and dialogs; mixed-DPI drag between monitors; snap layouts.

## 11. Owner decisions needed

| ID | Decision | Recommendation |
| --- | --- | --- |
| D-1 | Replace the approved "metallic radium" dark palette and the cyan light accent with section 3 | Yes |
| D-2 | Integrated title band with tabs (phase 6) and the menu strip replacing the native menu bar outside high contrast | Yes, after phases 1–5 |
| D-3 | List rows and dialog buttons 36 DIPs (chrome buttons stay 44-DIP hit areas) | Yes |
| D-4 | "Open file in new tab" button after the tabs | Optional |
| D-5 | Favorite and Side-by-side toggles in the document header | Yes |
| D-6 | Preview card in Reading preferences | Optional |
| D-7 | Dark popup menus through undocumented `SetPreferredAppMode` | No (keep documented APIs) |
| D-8 | Tagline 2042 leaves the command bar (home page and About keep it) | Yes |

## 12. Risk register

| ID | Risk | Phase | Mitigation |
| --- | --- | --- | --- |
| R-1 | Native gate assertions pin sizes (Theme 150 DIPs, Folder 96, outline rows 44, dialog buttons 44, tagline on screen) | 2, 3, 4, 7 | Update in the same PR; record each in `ui-revamp.md`; never weaken name, role or keyboard assertions |
| R-2 | DirectWrite text next to GDI text in system controls (edit, tree, dialogs) looks different | 1 | Match ClearType mode; use the same face and size; tree text drawn by us after phase 4 |
| R-3 | High-contrast gate thresholds | all | HC path uses system colours and classic frame; run the gate on every PR |
| R-4 | Parity tests on page assets | 5 | One appended patch block; no edits inside the .NET CSS |
| R-5 | Custom frame breaks snap layouts, Aero Snap, maximise geometry, or resize borders | 6b | `HTMAXBUTTON`; keep `WS_CAPTION` styles; maximised inset = `SM_CXPADDEDBORDER` + frame; manual checklist |
| R-6 | Narrator and UIA no longer see caption buttons or the menu bar | 6a, 6b | System non-client UIA kept by styles; menu strip provider; native keyboard gate |
| R-7 | DirectComposition and Mica unavailable (Windows 10, RDP, transparency off, GPU loss) | 6b | Opaque `deck` fallback; feature checks; device-loss recreate |
| R-8 | Mixed-DPI and interface zoom with band hit tests | 6b | All hit tests from window DPI; test at 100/150/200% and zoom steps |
| R-9 | Animation timers cost CPU on a loaded PC | 2, 8 | Timer only while a transition runs; off with reduced motion |
| R-10 | Page policy and icons in the page | 5 | Verified on `origin/main`: `img-src` allows `data:`, so the symbol data URI loads. `font-src 'none'` blocks `@font-face` only; the Fluent glyphs in callouts, task lists and tiles use the installed font through `font-family`, which the policy does not block. Do not add `@font-face`. |
