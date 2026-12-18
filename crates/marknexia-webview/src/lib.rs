#![deny(unsafe_code)]

//! Native WebView2 boundary.

#[cfg(windows)]
pub mod bootstrap;
#[cfg(windows)]
#[allow(unsafe_code)] // WinHTTP, WinVerifyTrust and CreateProcessW adapters.
pub mod bootstrap_native;
pub mod broker;
#[cfg(windows)]
#[allow(unsafe_code)] // WebView2 event registration and response streams stay private.
mod callbacks;
#[cfg(windows)]
#[allow(unsafe_code)] // Only the native COM adapter may cross the FFI boundary.
pub mod environment;
#[cfg(windows)]
#[allow(unsafe_code)] // Controller ownership and calls stay in the native adapter.
pub mod host;
#[cfg(windows)]
#[allow(unsafe_code)] // Handle queries and the message-loop wake for image reads.
pub mod local_images;
#[cfg(windows)]
pub mod panic_flag;
pub mod policy;
pub mod probe;
pub mod protocol;
pub mod recovery;
pub mod runtime;
#[cfg(windows)]
pub mod session;
#[cfg(windows)]
#[allow(unsafe_code)] // A read-only COM stream over a shared document buffer.
mod stream;
