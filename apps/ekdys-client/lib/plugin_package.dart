// File pickers, previews and downloads share the Rust host’s package limits.
const maxPluginManifestBytes = 16 * 1024;
const maxPluginSourceBytes = 1024 * 1024;
const maxPluginResourcesBytes = 8 * 1024 * 1024;
const maxPluginArchiveBytes = 10 * 1024 * 1024;
