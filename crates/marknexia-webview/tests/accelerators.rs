#![cfg(windows)]

use marknexia_webview::host::{ShellAccelerator, scroll_script};

const VK_TAB: u16 = 0x09;
const VK_W: u16 = 0x57;
const VK_F6: u16 = 0x75;
const VK_C: u16 = 0x43;
const VK_F: u16 = 0x46;
const VK_F3: u16 = 0x72;
const VK_ESCAPE: u16 = 0x1B;

#[test]
fn only_shell_owned_chords_leave_the_document() {
    assert!(ShellAccelerator::from_key(VK_TAB, true, false, false).is_some());
    assert!(ShellAccelerator::from_key(VK_TAB, true, true, false).is_some());
    assert!(ShellAccelerator::from_key(VK_W, true, false, false).is_some());
    assert!(ShellAccelerator::from_key(VK_F6, false, false, false).is_some());
    assert!(ShellAccelerator::from_key(VK_F6, false, true, false).is_some());

    // The shell's find chords leave the page, so WebView2's own find bar
    // never opens.
    assert!(ShellAccelerator::from_key(VK_F, true, false, false).is_some());
    assert!(ShellAccelerator::from_key(VK_F3, false, false, false).is_some());
    assert!(ShellAccelerator::from_key(VK_F3, false, true, false).is_some());

    // Plain Tab moves focus inside the page; copy and Escape stay in WebView2.
    assert!(ShellAccelerator::from_key(VK_TAB, false, false, false).is_none());
    assert!(ShellAccelerator::from_key(VK_C, true, false, false).is_none());
    // Ctrl+Shift+F is the shell's Search documents (Rust edition only).
    assert!(ShellAccelerator::from_key(VK_F, true, true, false).is_some());
    assert!(ShellAccelerator::from_key(VK_F, true, true, true).is_none());
    assert!(ShellAccelerator::from_key(VK_F3, true, false, false).is_none());
    assert!(ShellAccelerator::from_key(VK_ESCAPE, false, false, false).is_none());
    assert!(ShellAccelerator::from_key(VK_W, true, true, false).is_none());
    assert!(ShellAccelerator::from_key(VK_F6, true, false, false).is_none());
    assert!(ShellAccelerator::from_key(VK_TAB, true, false, true).is_none());

    // F10 (the menu key) leaves the page; Shift+F10 is the page's context
    // menu key and stays.
    const VK_F10: u16 = 0x79;
    assert!(ShellAccelerator::from_key(VK_F10, false, false, false).is_some());
    assert!(ShellAccelerator::from_key(VK_F10, false, true, false).is_none());
    assert!(ShellAccelerator::from_key(VK_F10, true, false, false).is_none());
}

#[test]
fn dotnet_command_accelerators_leave_the_document() {
    const VK_LEFT: u16 = 0x25;
    const VK_RIGHT: u16 = 0x27;
    const VK_I: u16 = 0x49;
    const VK_O: u16 = 0x4F;
    const VK_R: u16 = 0x52;
    const VK_T: u16 = 0x54;
    const VK_F1: u16 = 0x70;
    const VK_F5: u16 = 0x74;
    for (key, ctrl, shift, alt) in [
        (VK_F1, false, false, false),
        (VK_O, true, false, false),
        (VK_O, true, true, false),
        (VK_T, true, false, false),
        (VK_I, true, false, false),
        (VK_R, true, false, false),
        (VK_F5, false, false, false),
        (VK_LEFT, false, false, true),
        (VK_RIGHT, false, false, true),
    ] {
        let chord = ShellAccelerator::from_key(key, ctrl, shift, alt).expect("command chord");
        assert_eq!((chord.ctrl, chord.shift, chord.alt), (ctrl, shift, alt));
    }
    // Plain arrows scroll the page; Ctrl+Shift+R and Shift+F5 stay in WebView2.
    assert!(ShellAccelerator::from_key(VK_LEFT, false, false, false).is_none());
    assert!(ShellAccelerator::from_key(VK_R, true, true, false).is_none());
    assert!(ShellAccelerator::from_key(VK_F5, false, true, false).is_none());
    assert!(ShellAccelerator::from_key(VK_F1, true, false, false).is_none());
    assert!(ShellAccelerator::from_key(VK_F1, false, true, false).is_none());
    assert!(ShellAccelerator::from_key(VK_I, true, true, false).is_none());
    assert!(ShellAccelerator::from_key(VK_I, false, false, false).is_none());
    assert!(ShellAccelerator::from_key(VK_LEFT, true, false, true).is_none());
}

#[test]
fn editing_chords_leave_the_document() {
    const VK_E: u16 = 0x45;
    const VK_N: u16 = 0x4E;
    const VK_S: u16 = 0x53;
    const VK_F2: u16 = 0x71;
    for (key, ctrl) in [(VK_E, true), (VK_S, true), (VK_N, true), (VK_F2, false)] {
        let chord = ShellAccelerator::from_key(key, ctrl, false, false).expect("editing chord");
        assert_eq!((chord.ctrl, chord.shift, chord.alt), (ctrl, false, false));
        // With Shift or Alt the keys stay with the document.
        assert!(ShellAccelerator::from_key(key, ctrl, true, false).is_none());
        assert!(ShellAccelerator::from_key(key, ctrl, false, true).is_none());
    }
    // Without Ctrl the letters are typing in a page form field.
    for key in [VK_E, VK_S, VK_N] {
        assert!(ShellAccelerator::from_key(key, false, false, false).is_none());
    }
    assert!(ShellAccelerator::from_key(VK_F2, true, false, false).is_none());
}

#[test]
fn interface_zoom_chords_leave_the_document() {
    const VK_0: u16 = 0x30;
    const VK_NUMPAD0: u16 = 0x60;
    const VK_ADD: u16 = 0x6B;
    const VK_SUBTRACT: u16 = 0x6D;
    const VK_OEM_PLUS: u16 = 0xBB;
    const VK_OEM_MINUS: u16 = 0xBD;
    for key in [
        VK_OEM_PLUS,
        VK_OEM_MINUS,
        VK_ADD,
        VK_SUBTRACT,
        VK_0,
        VK_NUMPAD0,
    ] {
        let chord = ShellAccelerator::from_key(key, true, true, false).expect("zoom chord");
        assert_eq!((chord.ctrl, chord.shift, chord.alt), (true, true, false));
        // Ctrl alone is the document's own browser zoom; Alt and a bare
        // Shift are not ours either.
        assert!(ShellAccelerator::from_key(key, true, false, false).is_none());
        assert!(ShellAccelerator::from_key(key, false, true, false).is_none());
        assert!(ShellAccelerator::from_key(key, true, true, true).is_none());
        assert!(ShellAccelerator::from_key(key, false, false, false).is_none());
    }
}

#[test]
fn scroll_script_json_encodes_the_anchor() {
    assert_eq!(scroll_script(None), "window.marknexiaBridge?.scrollToTop()");
    assert_eq!(
        scroll_script(Some("")),
        "window.marknexiaBridge?.scrollToTop()"
    );
    assert_eq!(
        scroll_script(Some("intro")),
        r#"window.marknexiaBridge?.scrollToAnchor("intro")"#
    );
    assert_eq!(
        scroll_script(Some("a\");alert(1);//")),
        r#"window.marknexiaBridge?.scrollToAnchor("a\");alert(1);//")"#
    );
}

#[test]
fn reading_position_script_json_encodes_the_anchor_and_clamps_numbers() {
    use marknexia_webview::host::reading_position_script;
    let script = reading_position_script(Some("setup"), 2_500, 4_000);
    assert!(script.starts_with("((anchor, part, ratio) => {"));
    assert!(script.ends_with(r#"})("setup", 2500, 4000)"#));
    assert!(reading_position_script(None, 0, 0).ends_with("})(null, 0, 0)"));
    assert!(
        reading_position_script(Some("a\");alert(1);//"), 99_999, 99_999)
            .ends_with(r#"})("a\");alert(1);//", 10000, 10000)"#)
    );
    // Only the documented headings are anchors; the reader's own input
    // stops the late re-application.
    assert!(script.contains("'h1[id],h2[id],h3[id],h4[id],h5[id],h6[id]'"));
    assert!(script.contains("['wheel', 'keydown', 'pointerdown', 'touchstart']"));
}

#[test]
fn the_find_adapter_is_bound_to_the_document_origin() {
    use marknexia_webview::host::{document_origin, find_adapter_script};
    assert_eq!(
        document_origin("https://tab-7.marknexia.invalid/document"),
        Some("https://tab-7.marknexia.invalid")
    );
    assert_eq!(
        document_origin("https://document-ab.marknexia.viewer/a/b.md"),
        Some("https://document-ab.marknexia.viewer")
    );
    assert_eq!(document_origin("https://host"), Some("https://host"));
    assert_eq!(document_origin("no-scheme/document"), None);
    assert_eq!(document_origin("https:///document"), None);
    let script = find_adapter_script("https://tab-7.marknexia.invalid").unwrap();
    assert!(script.starts_with("(// Host-injected find adapter"));
    assert!(script.ends_with(")(\"https://tab-7.marknexia.invalid\");"));
    // The origin is JSON data, never script text.
    let hostile = find_adapter_script("x\");alert(1);//").unwrap();
    assert!(hostile.ends_with(")(\"x\\\");alert(1);//\");"));
}
