// The CLI and the packager must agree on the tested runtime and edition.
#[cfg(feature = "pi-runtime")]
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+pi.community");
#[cfg(not(feature = "pi-runtime"))]
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
