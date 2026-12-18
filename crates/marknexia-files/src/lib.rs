#![forbid(unsafe_code)]

//! Portable file-system compatibility surface.
pub mod atomic_write;
pub mod bounded_read;
pub mod editing;
pub mod full_text_walk;
pub mod library_store;
pub mod local_asset;
pub mod path;
pub mod reading_state_store;
pub mod repository;
pub mod settings_store;
pub mod shell_store;
pub mod startup_probe;
pub mod virtual_fs;
