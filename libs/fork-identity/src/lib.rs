//! Identity of the engines built by the Prisma Lossless fork.
//!
//! Every fork engine reports a [`ForkIdentity`] so that the TypeScript side
//! can tell a fork engine from a stock one and refuse to use a fork-only
//! feature (a capability) with an engine that does not support it.

use serde::Serialize;

/// Name reported by every engine built from the Prisma Lossless fork.
pub const FORK_NAME: &str = "prisma-lossless";

/// What a fork engine reports about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkIdentity {
    /// Always [`FORK_NAME`].
    pub fork: &'static str,
    /// The engine reporting, e.g. `schema-engine` or `query-compiler`.
    pub engine: &'static str,
    /// The prisma-engines commit the engine was built from.
    pub commit: &'static str,
    /// Fork-only features this engine supports.
    pub capabilities: &'static [&'static str],
}

impl ForkIdentity {
    /// Identity of `engine`, built from `commit` (pass `env!("GIT_HASH")`).
    pub const fn new(engine: &'static str, commit: &'static str, capabilities: &'static [&'static str]) -> Self {
        Self {
            fork: FORK_NAME,
            engine,
            commit,
            capabilities,
        }
    }

    /// The identity as a JSON object string.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("ForkIdentity serializes to JSON")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_with_camel_case_fields_and_the_fork_name() {
        let identity = ForkIdentity::new("schema-engine", "abc123", &["feature.one", "feature.two"]);

        assert_eq!(
            identity.to_json(),
            r#"{"fork":"prisma-lossless","engine":"schema-engine","commit":"abc123","capabilities":["feature.one","feature.two"]}"#
        );
    }

    #[test]
    fn serializes_an_empty_capability_list() {
        let identity = ForkIdentity::new("query-compiler", "abc123", &[]);

        assert_eq!(
            identity.to_json(),
            r#"{"fork":"prisma-lossless","engine":"query-compiler","commit":"abc123","capabilities":[]}"#
        );
    }
}
