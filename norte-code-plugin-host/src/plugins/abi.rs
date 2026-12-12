//! Version handshake before loading a trusted native plugin.
/// The version of the plugin interface a plugin was built against.
///
/// The host refuses a known interface mismatch before calling the factory.
/// Equality does **not** establish ABI compatibility: a Rust trait object has
/// no stable cross-build ABI. Only install trusted plugins built with the same
/// compiler, target, crate versions, features, and compatible allocator.
pub const PLUGIN_ABI_VERSION: u32 = 13;

/// The symbol a plugin exports to say which version it was built against.
///
/// The name is part of the interface: the host looks it up by this exact
/// spelling, and a plugin that does not export it is refused rather than
/// loaded on a guess.
pub const PLUGIN_ABI_SYMBOL: &[u8] = b"norte_plugin_abi_version\0";
