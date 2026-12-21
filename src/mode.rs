use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeMode {
    Supervised,
    AutoAcceptEdits,
    Auto,
    FullAccess,
}
