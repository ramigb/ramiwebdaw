//! RamiWebDAW core: Loro document schema, typed project model,
//! Command/Query dispatch, undo, branches, history.

pub mod command;
pub mod core;
pub mod doc;
pub mod model;

pub use crate::core::{Core, CoreError, DispatchOk};
pub use command::{Command, Query};
pub use doc::{DocError, HistoryEntry, Materialized, Origin, OriginParseError, ProjectDoc};
pub use model::{
    Project, DEFAULT_NAME, DEFAULT_TEMPO, NAME_MAX_CHARS, PPQ, SCHEMA_VERSION, TEMPO_MAX, TEMPO_MIN,
};

/// Returns this crate's package name.
pub fn crate_name() -> &'static str {
    "rdaw-core"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_stub_works() {
        assert_eq!(crate_name(), "rdaw-core");
    }
}
