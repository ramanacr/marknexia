// Host-injected link adapter (AddScriptToExecuteOnDocumentCreated). The
// rendered page and its bundled bridge.js are not changed for links. The
// .NET bridge posts an untyped {type:'openLink', href} message that the
// strict Rust protocol rejects; this adapter takes link clicks first, in the
// capture phase on the window, stops them before bridge.js sees them, and
// posts the typed message with the document's identity instead.
// It also reports the hovered or focused link, the scroll offset (for back
// and forward) and the mouse back and forward buttons. The host invokes this
// function expression with the document's origin, tab id and epoch, and the
// adapter stays inert in any other origin or frame.
(expectedOrigin, tabId, documentEpoch) => {
  'use strict';
  const webview = window.chrome && window.chrome.webview;
  if (!webview || window.top !== window || typeof expectedOrigin !== 'string'
    || window.location.origin !== expectedOrigin
    || !Number.isSafeInteger(tabId) || tabId < 0
    || !Number.isSafeInteger(documentEpoch) || documentEpoch < 0) return;
  const PROTOCOL = 1;
  const MAX_HREF_BYTES = 8192;
  // An adapter whose removal had not completed when the tab moved to a new
  // document (same origin) also runs on that page. Every adapter records
  // its epoch here as it installs, in registration order, so only the
  // newest one acts; the others return without touching the event.
  window.__mnLinkEpoch = documentEpoch;
  const live = () => window.__mnLinkEpoch === documentEpoch;
  const encoder = new TextEncoder();
  const post = (type, fields) => {
    try {
      webview.postMessage({ type, payload: { protocol: PROTOCOL, tabId, documentEpoch, ...fields } });
    } catch (_) { }
  };
  // The raw href attribute of the link that contains `node`, as bridge.js
  // reads it; null for no link, an empty href or one over the size limit.
  const linkHref = node => {
    const element = node && node.nodeType === 1 ? node : node && node.parentElement;
    const link = element && typeof element.closest === 'function' ? element.closest('a[href]') : null;
    if (!link) return null;
    const href = link.getAttribute('href');
    if (typeof href !== 'string' || href.trim() === '' || encoder.encode(href).length > MAX_HREF_BYTES) return null;
    return href;
  };
  const isBridgeButton = node => {
    const element = node && node.nodeType === 1 ? node : node && node.parentElement;
    return !!(element && typeof element.closest === 'function' && element.closest('button[data-marknexia-action]'));
  };

  // Scroll offset, reported once scrolling settles; flushed before a link
  // is followed so the history entry keeps the offset the reader left.
  let scrollTimer = 0;
  let reportedTop = -1;
  const clampOffset = value => Math.max(0, Math.min(4294967295, Math.round(value || 0)));
  // The largest scroll offset: the document height minus the viewport
  // height (0 when the document fits). The shell derives "% read" from it.
  const scrollRange = () => {
    const root = document.documentElement;
    const body = document.body;
    const height = Math.max(root ? root.scrollHeight : 0, body ? body.scrollHeight : 0);
    const view = root && root.clientHeight ? root.clientHeight : window.innerHeight;
    return clampOffset(height - (view || 0));
  };
  // Reading progress (RS-4): the last heading at or above the window top,
  // and how far the top is from it toward the next heading, in 1/10 000.
  // The shell restores this first, so a reopened document shows the same
  // text at another window or text size. Nothing when no heading is above.
  const HEADINGS = 'h1[id],h2[id],h3[id],h4[id],h5[id],h6[id]';
  const MAX_ANCHOR_BYTES = 256;
  const CONTROL = /[\u0000-\u001f\u007f-\u009f]/;
  const readingAnchor = top => {
    let headings;
    try { headings = document.querySelectorAll(HEADINGS); } catch (_) { return null; }
    let index = -1;
    let start = 0;
    for (let i = 0; i < headings.length; i++) {
      const at = headings[i].getBoundingClientRect().top + window.scrollY;
      if (at > top + 1) break;
      index = i;
      start = at;
    }
    if (index < 0) return null;
    const anchor = headings[index].id;
    if (typeof anchor !== 'string' || anchor === '' || CONTROL.test(anchor)
      || encoder.encode(anchor).length > MAX_ANCHOR_BYTES) return null;
    const root = document.documentElement;
    const body = document.body;
    const end = index + 1 < headings.length
      ? headings[index + 1].getBoundingClientRect().top + window.scrollY
      : Math.max(root ? root.scrollHeight : 0, body ? body.scrollHeight : 0);
    const span = end - start;
    const anchorPart = span > 0 ? Math.max(0, Math.min(10000, Math.round((top - start) * 10000 / span))) : 0;
    return { anchor, anchorPart };
  };
  const reportScroll = () => {
    if (!live()) return;
    if (scrollTimer) { clearTimeout(scrollTimer); scrollTimer = 0; }
    const top = clampOffset(window.scrollY);
    if (top !== reportedTop) {
      reportedTop = top;
      post('scrollChanged', { top, maxTop: scrollRange(), ...(readingAnchor(top) || {}) });
    }
  };
  window.addEventListener('scroll', () => {
    if (!live()) return;
    if (scrollTimer) clearTimeout(scrollTimer);
    scrollTimer = setTimeout(reportScroll, 150);
  }, { passive: true });

  // The scroll range, reported after the page loads, is resized or changes
  // height (a diagram or an image finished). It never touches the history
  // offset above; the shell only reads the reading progress from it.
  let viewportTimer = 0;
  let reportedRange = -1;
  let reportedViewTop = -1;
  const reportViewport = () => {
    viewportTimer = 0;
    if (!live()) return;
    const top = clampOffset(window.scrollY);
    const maxTop = scrollRange();
    if (maxTop !== reportedRange || top !== reportedViewTop) {
      reportedRange = maxTop;
      reportedViewTop = top;
      post('viewportChanged', { top, maxTop });
    }
  };
  const scheduleViewport = () => {
    if (!live() || viewportTimer) return;
    viewportTimer = setTimeout(reportViewport, 150);
  };
  window.addEventListener('load', scheduleViewport);
  window.addEventListener('resize', scheduleViewport, { passive: true });
  // The adapter runs when the document is created; the root element may not
  // exist yet.
  const observeHeight = () => {
    if (typeof ResizeObserver !== 'function' || !document.documentElement) return;
    try { new ResizeObserver(scheduleViewport).observe(document.documentElement); } catch (_) { }
  };
  if (document.documentElement) observeHeight();
  else document.addEventListener('DOMContentLoaded', observeHeight, { once: true });
  scheduleViewport();

  // A primary click on a link, by mouse or by Enter on a focused link (the
  // browser raises a click for both). Ctrl, Shift and Alt clicks follow the
  // link the same way, as in .NET, whose bridge ignores the modifiers.
  window.addEventListener('click', event => {
    if (!live() || event.button !== 0 || isBridgeButton(event.target)) return;
    const href = linkHref(event.target);
    if (href === null) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    reportScroll();
    post('openLink', { href });
  }, true);
  // A middle click never opens anything (.NET opens nothing either).
  window.addEventListener('auxclick', event => {
    if (live() && event.button === 1 && linkHref(event.target) !== null) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  }, true);

  // Mouse back (button 3) and forward (button 4).
  const historyButton = event => event.button === 3 || event.button === 4;
  for (const type of ['mousedown', 'mouseup', 'pointerdown', 'pointerup']) {
    window.addEventListener(type, event => {
      if (!live() || !historyButton(event)) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      if (type === 'mouseup') {
        reportScroll();
        post('historyStep', { back: event.button === 3 });
      }
    }, true);
  }

  // Hovered or focused link, for the shell's status bar.
  let shown = null;
  const show = href => {
    if (!live() || href === shown) return;
    shown = href;
    post('linkHover', { href });
  };
  document.addEventListener('mouseover', event => show(linkHref(event.target)), true);
  document.addEventListener('mouseout', event => {
    if (!event.relatedTarget) show(null);
  }, true);
  document.addEventListener('focusin', event => show(linkHref(event.target)), true);
  document.addEventListener('focusout', event => {
    if (!event.relatedTarget || linkHref(event.relatedTarget) === null) show(null);
  }, true);
}
