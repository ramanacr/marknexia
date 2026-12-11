# Reading preferences: color themes, body font, text size, reading width, line spacing and reduced motion (Rust edition only)

Status: **proposed — requires Task 8 approval**

Scope: `crates/marknexia-core/src/reading.rs` (new), the reading and theme properties in `crates/marknexia-core/src/settings.rs`, the `Sepia` and `Dusk` members of `marknexia_core::contracts::AppTheme`, `crates/marknexia-rendering/src/reading.rs` (new) with `RenderContext::reading` and the reading style element in `crates/marknexia-rendering/src/template.rs`, the bundled `crates/marknexia-rendering/assets/github-markdown.css` and `bridge.js` (the `parity-asset-patch` edits below), `WebViewHost::set_reading_style` in `crates/marknexia-webview/src/host.rs`, and in `crates/marknexia-win32` the two new palettes in `src/theme.rs`, the theme field, the Settings menu item, the new `src/window/preferences.rs` dialog and `RenderJob::reading`. Owner request: reader comfort settings of our own design. The .NET edition has none of them. No .NET source and no frozen fixture is changed.

Evidence class: unit-tested (settings round trip and lenient reading, CSS generation, template output, palette contrast, dialog list mapping) and covered by the existing parity, keyboard and high-contrast gates. **Not run locally:** the native gates with a real desktop, a screen reader, other DPI scales.

## Observable differences

| ID | Condition | .NET oracle | Rust edition |
| --- | --- | --- | --- |
| RP-1 | Color themes | System, Light, Dark. | Also **Sepia** (brown ink on warm paper) and **Dusk** (soft grey-blue text on slate, lower contrast than Dark). Both color the chrome (`theme.rs` palettes; Dusk uses the dark title bar, control styles and menu bar) and the document (`data-theme="sepia"` and `"dusk"` blocks in the stylesheet). Every text color keeps at least 4.5:1 on its backgrounds (`tests/theme.rs`). System still follows Windows. Windows high contrast still replaces every theme: the shell uses the system colors, and in the document the browser's forced colors mode replaces the colors of every theme, as it does for Dark. A Sepia or Dusk document keeps its `data-theme`, so it shows its theme again when high contrast turns off, with no re-render. Mermaid uses its dark variables in Dusk. |
| RP-2 | Body font | Segoe UI Variable, Segoe UI. | Choice of **Sans serif** (the template font, default), **Serif** (Georgia, Cambria, Times New Roman) or **Spaced sans serif** (Verdana, then Segoe UI and Tahoma, with 0.04em letter spacing and 0.16em word spacing, for readers who lose their place in dense text). Only fonts that Windows installs: nothing is downloaded or bundled, `font-src 'none'` stays, and no license or SBOM entry changes. Code blocks keep the monospace font. |
| RP-3 | Text size | 16 px body. | 90% to 200% of 16 px (the dialog offers 90, 100, 110, 125, 140, 160, 180, 200). Stored values are clamped to 75 to 200. Headings and code scale with the body (they use `em` and `%`). |
| RP-4 | Reading width | `max-width: 980px` for the column. | **Narrow** (`60ch`), **Medium** (`75ch`), **Standard** (980 px, default) or **Full window width**. `ch` follows the chosen font and size, so the line length stays near 60 or 75 characters. |
| RP-5 | Line spacing | `line-height: 1.5`. | 1.3, 1.5 (default), 1.75, 2.0 or 2.25. Stored values are clamped to 1.2 to 2.5. |
| RP-6 | Reduced motion | Smooth scroll to anchors; 0.2 s transitions on the copy buttons and heading anchors. | A **Reduce motion** setting, also forced on while Windows "Animation effects" is off (`SPI_GETCLIENTAREAANIMATION`, re-read on `WM_SETTINGCHANGE`). It stops transitions and animations and smooth scrolling in the document, and the bridge scrolls to an anchor without animation when the setting or `prefers-reduced-motion: reduce` is on. |
| RP-7 | Preferences UI | None. | Settings > **Reading preferences...** opens a system dialog box: Color theme, Body font, Text size, Reading width and Line spacing lists, the Reduce motion check box, Restore defaults, OK and Cancel. Every control is a tab stop with an access key, takes its UI Automation name from its label or text, uses system colors (high contrast included) and shows the system focus rectangle from the start (`WM_CHANGEUISTATE`). OK saves; Esc or Cancel changes nothing. The main window gains no tab stop, so the keyboard gate's control set is unchanged. The toolbar theme field lists the two new themes too. |
| RP-8 | Applying a change | A theme change reloads the active document. | A theme change still reloads the active document. The other reading choices apply at once to every loaded document without a reload: the host runs a script (`WebViewHost::set_reading_style`) that fills the page's `<style id="marknexia-reading">` element. The script holds only CSS built from closed choices and clamped integers; the page CSP (`style-src 'unsafe-inline'`) already allows inline styles, and no script source, sanitizer rule or CSP changes. A document that is still loading keeps the choices of its render start. |

## Settings file

Six Rust-only properties are written after `RenderTextDiagrams`: `ColorTheme` (the theme name), `ReadingFont` (`System`, `Serif`, `Spaced`), `TextSize` (percent), `ReadingWidth` (`Narrow`, `Medium`, `Standard`, `Full`), `LineSpacing` (hundredths) and `ReduceMotion` (Boolean). The schema version stays 2. Like `RenderTextDiagrams`, they are lenient: a wrong type or an unknown name keeps the default instead of rejecting the document, and a file without them (any older Rust or .NET file) loads with the defaults. Sepia writes `"Theme": 1` and Dusk `"Theme": 2`, so the .NET edition reads Light or Dark after a rollback; `ColorTheme` applies only while `Theme` still holds that fallback, so an edit of `Theme` wins.

## Page template and parity

With the default preferences the template adds nothing, so a default page differs from the .NET page only by the recorded asset edits. With other choices the template closes the bundled `<style>` element and opens `<style id="marknexia-reading">` with the custom properties, before the unchanged head end that `HostDocument::from_rendered` checks. The stylesheet reads every value through a `var()` with the .NET value as its fallback. `parity_v1` and `math_oracle` replace the embedded .NET assets with the patched text, as for `vector-diagram-zoom.md`; no allowance is added.

## Rollback

Choose Restore defaults and the System, Light or Dark theme: pages are then the default pages. Removing the feature means reverting its commits; the six properties left in `settings.json` are then ignored by both editions.

## Recorded asset edits

The blocks below are generated from the assets before and after this change, in file order.

<!-- parity-asset-patch
asset: github-markdown.css
find: "  --marknexia-search-current-foreground: #172000;\n}\n\nbody {\n  font-family: var(--font-body);\n  font-size: 16px;\n  line-height: 1.5;\n"
replace: "  --marknexia-search-current-foreground: #172000;\n}\n\n/* Reading themes (Rust edition only, RP-1): warm paper and a low-contrast\n   dark. Windows high contrast still wins through forced colors. */\n[data-theme=\"sepia\"] {\n  --color-canvas-default: #f8f1e3;\n  --color-canvas-subtle: #efe5d1;\n  --color-border-default: #d3c3a5;\n  --color-border-muted: #e4d8c0;\n  --color-fg-default: #3b2f22;\n  --color-fg-muted: #6b5c48;\n  --color-fg-subtle: #8f7f68;\n  --color-accent-fg: #8a4b14;\n  --color-accent-emphasis: #6b3a0f;\n  --color-danger-fg: #a8261e;\n  --color-success-fg: #3d6b21;\n  --color-attention-fg: #855600;\n  --color-severe-fg: #924400;\n  --color-scale-gray-1: #e9dfca;\n  --marknexia-control-hover: #e6d9c0;\n  --marknexia-focus: #a35a12;\n  --marknexia-on-primary: #ffffff;\n  --marknexia-important: #6a4c93;\n  --marknexia-search-current-background: #e3a857;\n  --marknexia-search-current-foreground: #2a2016;\n}\n\n[data-theme=\"dusk\"] {\n  --color-canvas-default: #1f232b;\n  --color-canvas-subtle: #2a2f38;\n  --color-border-default: #4a515e;\n  --color-border-muted: #363b46;\n  --color-fg-default: #c9cdd4;\n  --color-fg-muted: #979ca6;\n  --color-fg-subtle: #737884;\n  --color-accent-fg: #8fb8de;\n  --color-accent-emphasis: #6f9cc6;\n  --color-danger-fg: #e08a8a;\n  --color-success-fg: #8fc79a;\n  --color-attention-fg: #d9b46a;\n  --color-severe-fg: #d9a06a;\n  --color-scale-gray-1: #343a45;\n  --marknexia-control-hover: #383e4a;\n  --marknexia-focus: #8fb8de;\n  --marknexia-on-primary: #1c2027;\n  --marknexia-important: #b9a3e0;\n  --marknexia-search-current-background: #d9b46a;\n  --marknexia-search-current-foreground: #1c2027;\n}\n\n/* Reading preferences (Rust edition only, RP-2 to RP-5): the page's\n   reading style sets these; without it the .NET values apply. */\nbody {\n  font-family: var(--marknexia-reading-font, var(--font-body));\n  font-size: var(--marknexia-reading-size, 16px);\n  line-height: var(--marknexia-reading-line-height, 1.5);\n  letter-spacing: var(--marknexia-reading-letter-spacing, normal);\n  word-spacing: var(--marknexia-reading-word-spacing, normal);\n"
-->

<!-- parity-asset-patch
asset: github-markdown.css
find: "  min-width: 200px;\n  max-width: 980px;\n"
replace: "  min-width: 200px;\n  max-width: var(--marknexia-reading-width, 980px);\n"
-->

<!-- parity-asset-patch
asset: github-markdown.css
find: "[data-theme=\"dark\"] pre .rem, [data-theme=\"dark\"] pre .comment { color: var(--color-fg-muted); }\n"
replace: "[data-theme=\"dark\"] pre .rem, [data-theme=\"dark\"] pre .comment { color: var(--color-fg-muted); }\n[data-theme=\"dusk\"] pre .kwrd, [data-theme=\"dusk\"] pre .keyword, [data-theme=\"dusk\"] pre .preproc { color: var(--color-accent-fg); }\n[data-theme=\"dusk\"] pre .str, [data-theme=\"dusk\"] pre .string, [data-theme=\"dusk\"] pre .char { color: var(--color-success-fg); }\n[data-theme=\"dusk\"] pre .num, [data-theme=\"dusk\"] pre .number, [data-theme=\"dusk\"] pre .lit { color: var(--marknexia-important); }\n[data-theme=\"dusk\"] pre .type, [data-theme=\"dusk\"] pre .attr { color: var(--color-attention-fg); }\n[data-theme=\"dusk\"] pre .rem, [data-theme=\"dusk\"] pre .comment { color: var(--color-fg-muted); }\n"
-->

<!-- parity-asset-patch
asset: bridge.js
find: "      target.scrollIntoView({ behavior: 'smooth', block: 'start' });\n"
replace: "      // Reduced motion (Rust edition only, RP-6): the system setting or\n      // the page's reading style.\n      const reduceMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches\n        || getComputedStyle(document.documentElement).getPropertyValue('--marknexia-reduce-motion').trim() === '1';\n      target.scrollIntoView({ behavior: reduceMotion ? 'instant' : 'smooth', block: 'start' });\n"
-->

<!-- parity-asset-patch
asset: bridge.js
find: "        const isDark = requestedTheme === 'dark'\n"
replace: "        const isDark = requestedTheme === 'dark' || requestedTheme === 'dusk'\n"
-->
