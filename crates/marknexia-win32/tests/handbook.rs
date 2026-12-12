//! The handbook (HELP-1, HELP-4 in `compat/decisions/help-and-handbook.md`)
//! through the document pipeline, as the shell renders it.

use marknexia_core::contracts::AppTheme;
use marknexia_rendering::PageIdentity;
use marknexia_win32::{
    documents::{HomeLink, build_shell_page, home_markdown},
    help::{HANDBOOK_TITLE, HelpPage, parse_link},
};

fn fixed_identity() -> Result<PageIdentity, String> {
    PageIdentity::new([7; 16], [8; 16]).map_err(|error| error.to_string())
}

/// The targets of every `href="..."` in `html`.
fn hrefs(html: &str) -> Vec<String> {
    html.split("href=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_handbook_page_renders_with_page_links_that_survive_the_sanitizer() {
    for theme in [AppTheme::Light, AppTheme::Dark] {
        for page in HelpPage::ALL {
            let rendered =
                build_shell_page(1, HANDBOOK_TITLE, &page.markdown(), theme, fixed_identity)
                    .expect("the handbook page renders");
            let html = String::from_utf8_lossy(rendered.html()).into_owned();
            assert!(html.contains("<style"), "{page:?}: the template stylesheet");
            assert!(html.contains("<h1"), "{page:?}");
            assert!(html.contains(page.title()), "{page:?}");
            // The template's own `<base>` is the only href that is not a
            // page link; any other link would be a way out of the handbook.
            let (anchors, others): (Vec<_>, Vec<_>) = hrefs(&html)
                .into_iter()
                .partition(|href| href.starts_with('#'));
            assert!(!anchors.is_empty(), "{page:?} has links");
            for href in anchors {
                assert!(
                    parse_link(&href).is_some(),
                    "{page:?}: {href} is not a page link"
                );
            }
            for href in others {
                assert!(href.starts_with("https://document-"), "{page:?}: {href}");
            }
        }
    }
}

#[test]
fn the_shortcut_table_renders_as_a_table() {
    let rendered = build_shell_page(
        1,
        HANDBOOK_TITLE,
        &HelpPage::Navigation.markdown(),
        AppTheme::Dark,
        fixed_identity,
    )
    .expect("the navigation page renders");
    let html = String::from_utf8_lossy(rendered.html()).into_owned();
    assert!(html.contains("<table"));
    assert!(html.contains("Ctrl+Shift+O"));
}

#[test]
fn the_home_page_links_to_the_handbook() {
    let page = home_markdown(&[], &[]);
    let fragment = HomeLink::Handbook.fragment();
    assert!(page.contains(&format!("(#{fragment})")));
    assert_eq!(
        HomeLink::parse(&format!("#{fragment}")),
        Some(HomeLink::Handbook)
    );
}
