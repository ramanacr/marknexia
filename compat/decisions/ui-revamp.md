# UI revamp "Thread" (Rust + Win32 edition)

Status: **proposed — requires Task 8 approval**

Design: `docs/superpowers/specs/2026-12-12-ui-revamp-thread.md` (the owner approved the design on 2026-12-12). Mockup: `docs/superpowers/specs/assets/2026-12-12-ui-revamp-thread-mockup.html`.

Scope: `crates/marknexia-win32` chrome colours and design tokens. This record collects every visible change of the revamp as its phases land. Each phase adds its own UI-n rows. No v1 expected result changes: the document page and its CSS stay as they are until phase P5, which adds one `parity-asset-patch` block here.

## Owner decisions (2026-12-12)

| ID | Decision | Owner answer |
| --- | --- | --- |
| D-1 | Replace the approved "metallic radium" dark palette and the cyan light accent with the spec's palette (section 3) | Yes |
| D-2 | Integrated title band with tabs and a menu strip outside high contrast (phase P6) | Yes, after phases P1 to P5 (spec recommendation) |
| D-3 | List rows and dialog buttons 36 DIPs; toolbar (chrome) buttons keep the 44-DIP hit area | Yes (applies from phases P4 and P7) |
| D-4 | "Open file in new tab" button after the tabs | Optional, not planned (spec recommendation) |
| D-5 | Favorite and Side by side toggles in the document header | Yes (spec recommendation) |
| D-6 | Preview card in Reading preferences | Optional, not planned (spec recommendation) |
| D-7 | Dark popup menus through the undocumented `SetPreferredAppMode` | No: documented APIs only; popup menus stay system menus |
| D-8 | Tagline 2042 leaves the command bar (home page and About keep it) | Yes (spec recommendation) |

## Phase plan

Each phase is one pull request with all native gates green.

1. **P0 Tokens** (this change): colour roles, theme values, type scale, spacing, radii, metrics and motion constants; existing chrome repainted with the new roles; contrast test.
2. **P1 Paint engine**: Direct2D / DirectWrite helpers with a GDI fallback.
3. **P2 Command bar and tab strip look**: button faces, Theme field with glyph (120 DIPs), tab pills with the thread.
4. **P3 Deck and sheet**: sheet corner, document header 36, status bar 28 with the reading meter, find bar, info bar, side-by-side gutter.
5. **P4 Sidebar**: segmented selector, outline reading thread, custom-drawn tree, 36-DIP rows (D-3).
6. **P5 Document CSS layer and home page**: one appended CSS layer, recorded as a `parity-asset-patch` block in this file.
7. **P6a Menu strip, P6b Integrated frame** (D-2): behind a frame-mode check; high contrast keeps the classic frame.
8. **P7 Dialogs**: shared dialog look, 36-DIP buttons (D-3).
9. **P8 Motion and finishing**: transitions gated by Windows animation settings and Reduce motion.

## Observable differences

| ID | Area | Before | After |
| --- | --- | --- | --- |
| UI-1 | Colour roles and themes (P0) | `Palette` had 17 fields (`background`, `surface`, `elevated`, `hover`, `border`, `subtle_border`, `accent`, ...). Dark was "metallic radium" (`#171A1C` with lime `#B7FF3C`); Light used cyan `#06B6D4` as the accent. | `Palette` has the 23 roles of spec section 3.1 (`deck`, `deck_hover`, `deck_pressed`, `sheet`, `sheet_subtle`, `raised`, `hairline`, `stroke_strong`, `text`, `text_secondary`, `text_tertiary`, `primary`, `primary_fill`, `primary_hover`, `primary_pressed`, `on_primary`, `selection`, `thread`, `success`, `warning`, `danger`, `info`, `important`), renamed in one pass. Light "Daylight" and Dark "Ink" use the spec values; Sepia and Dusk are re-mapped (RP-1 stays). Brand blue is the only action colour; cyan is the `thread` only. |
| UI-2 | Measured adjustments to the spec values (P0) | Spec section 3: Light `success` `#1A7F37`, `warning` `#9A6700`, `stroke_strong` `#8592A3`; Sepia `primary` `#9A5B1E`; Dusk `selection` `#2D3A4D`. | The contrast test measures every text colour on every fill (deck, deck hover, sheet, sheet subtle, raised, selection). These values failed it on the deck or on `sheet_subtle`, so P0 uses Light `success` `#187A35` (4.8:1 on deck), `warning` `#8F6000` (4.8:1), `stroke_strong` `#7A8799` (3.2:1 on deck, 3.4:1 on sheet_subtle), Sepia `primary` `#925418` (4.8:1 on deck), and Dusk `selection` `#283447` (secondary text 4.6:1). Roles that the spec does not give for Sepia and Dusk (pressed fills, `important`, `primary_fill`) are chosen to pass the same test. |
| UI-3 | High-contrast mapping (P0) | `surface` and `elevated` were `COLOR_BTNFACE`, borders `COLOR_BTNTEXT`. | Spec section 3.5: deck, sheet and sheet_subtle `COLOR_WINDOW`; `raised` `COLOR_BTNFACE`; hairline, strokes and text `COLOR_WINDOWTEXT`; `primary`, `thread` and `selection` `COLOR_HIGHLIGHT`; severities `COLOR_WINDOWTEXT`. Hover fills stay `COLOR_HIGHLIGHT` until phase P2 draws the hover frame. The tab strip keeps `COLOR_BTNFACE` for the strip and every tab, so the `uia-native-high-contrast` and `uia-native-accessibility` tab-fill assertions do not change. |
| UI-4 | Chrome repainted with the roles (P0, no layout change) | Command bar, find bar and document header on `surface` with a `border` line; sidebar on `elevated`; status bar on `surface`; tab strip on `surface`, active tab `elevated`, selected-tab line the accent (Light: info blue); caption `surface`, window border `border`. | Command bar, status bar, tab strip and sidebar on `deck`; find bar and document header on `sheet`; band lines, the strip line, dividers and the window border `hairline`; active tab `raised`; selected-tab and view-selector line `thread`; sidebar selection `selection`; caption colour `deck` (classic frame, spec phase 0); labelled buttons `sheet` with a `hairline` stroke, hover `sheet_subtle`; icon buttons hover `deck_hover`; pressed `deck_pressed` with `text` (the former pressed accent fill with on-accent text is gone); WebView2 default background `sheet`. Sizes, positions, control IDs, UIA names, roles, Tab order, accelerators and menu IDs are unchanged. |
| UI-5 | Design tokens beyond colour (P0) | Sizes were literals in each module. | `theme::type_scale` (caption, body, body strong, section, wordmark, dialog title, icon, icon small), `theme::spacing` (2 to 48), `theme::radius` (4, 6, 8, pill), `theme::metrics` (D-3: list rows and dialog buttons 36, chrome target 44) and `theme::motion` (83, 167, 250 ms; exit 0.6 times enter; 15 ms clock). P0 only defines them; later phases adopt them. |
| UI-6 | Tests (P0) | `tests/theme.rs` pinned the radium and cyan values. | `tests/theme.rs` pins the new values, checks the high-contrast mapping, and adds `contrast_floor_holds_for_every_theme` (text 4.5:1 on every fill, `stroke_strong`, `thread` and `primary` 3:1 on deck, sheet, sheet_subtle and raised; on-primary 4.5:1). The native tab-fill helpers in `native_accessibility.rs` and `native_high_contrast.rs` read `deck`/`deck_hover` (inactive) and `raised` (active); the brand-colour list adds `thread` and `deck`. |
| UI-7 | Paint engine (P1) | The command-bar buttons (and the other owner-drawn buttons that share `toolbar::draw_button`: sidebar row actions, diagnostics close, find-bar previous, next and close), the Theme field and its drop-down items, and the tab strip painted with GDI: aliased `RoundRect` corners (buttons 4 px), GDI ClearType text, a two-pixel `text` focus ring on buttons, a dotted `DrawFocusRect` on the focused tab and theme item, and a GDI-line close cross. | New `window/render2d.rs`: one Direct2D factory, DirectWrite factory, `ID2D1DCRenderTarget` (bound to the paint or owner-draw DC, opaque, ClearType text, drawing in physical pixels with sizes from the window DPI) and a text-format cache per UI thread; released at `WM_DESTROY`; the target is made again after `D2DERR_RECREATE_TARGET`. These items now paint through it: antialiased faces with `radius::BUTTON` (6 DIPs), DirectWrite text from `type_scale::BODY` and `type_scale::ICON` (Segoe UI Variable / Segoe Fluent Icons with the existing fallbacks), a 2-DIP `primary` focus ring (`metrics::FOCUS_RING`; tab ring `radius::BUTTON`, theme item `radius::CONTROL`), the tab close glyph `ChromeClose` (U+E8BB, `ICON_SMALL`) and a thread line with round ends. Hover, pressed, selected and disabled fills are the P0 roles, unchanged. When the factories, the target or a text format cannot be made, or a paint fails, the item paints with the unchanged GDI path. High contrast always uses the GDI path (system colours only, no blended edges). Sizes, positions, hit tests, control IDs, UIA names, tooltips, accelerators and the 44-DIP toolbar height are unchanged. |

## Known limits of P1

* Only the command-bar buttons, the Theme field and the tab strip (and the buttons that share their paint function) use Direct2D in P1. The sidebar lists, breadcrumb, find bar, status bar and dialogs keep GDI text until their phases, so DirectWrite and GDI text can show side by side (spec risk R-2).
* The fallback paths are the P0 GDI look (4-px aliased corners, `text` focus ring on buttons, dotted focus rectangles).

## Known limits of P0

* The document page (WebView2) keeps its current CSS colours until P5, so the page and the sheet colour can differ slightly in Dark (`#171A1C` page, `#111A29` sheet).
* Standard Windows controls in the Light theme still use system colours (`paints_controls` is unchanged).
* `scripts/Test-UiContracts.ps1` checks the .NET edition's radium palette; it is not part of this edition and is unchanged.
