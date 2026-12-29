//! zed-async-tar 0.5.0-zed only calls the path-based set function.
//! Use the maintained implementation, including its OS-specific error mapping.
#[cfg(unix)]
pub use xattr_current::set;
