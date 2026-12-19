#![deny(unsafe_code)]

pub mod accessibility;
pub mod app;
pub mod breadcrumb;
pub mod chrome_model;
pub mod doc_details;
pub mod documents;
pub mod dragdrop;
pub mod editing;
pub mod find;
pub mod frame;
pub mod help;
pub mod keyboard;
pub mod layout;
pub mod library_search;
pub mod reentry;
pub mod single_instance;
pub mod split;
pub mod tabs;
pub mod theme;
pub mod tree_filter;
#[allow(unsafe_code)] // Raw HWND ownership and message dispatch stay in this adapter.
pub mod window;
pub mod zoom;
