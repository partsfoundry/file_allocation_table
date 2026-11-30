//! What every comparison against a host tool shares: what happens when the tool is missing.

/// Set to `1`, this variable turns every comparison a missing host tool would skip into a test
/// failure. The `tools` CI job sets it; without it a missing tool is reported and skipped, so the
/// suite passes on a host that has none of them.
pub const REQUIRE_TOOLS: &str = "FILE_ALLOCATION_TABLE_REQUIRE_TOOLS";

/// A host tool is missing: report `message` and let the caller skip, or fail when the run requires
/// every tool.
pub fn tool_missing(message: &str) {
    if std::env::var_os(REQUIRE_TOOLS).is_some_and(|value| value == "1") {
        panic!("{message}, and {REQUIRE_TOOLS}=1 requires it");
    }
    eprintln!("{message}");
}
