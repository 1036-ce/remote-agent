use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! define_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Creates a new identifier from any string-like value.
            #[must_use]
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            /// Returns the identifier as a string slice.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

define_id! {
    /// Identifier of a managed SSH host.
    HostId
}

define_id! {
    /// Identifier of an asynchronous task.
    TaskId
}

define_id! {
    /// Identifier of a logical SSH session.
    SessionId
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_serializes_as_a_plain_string() {
        let id = HostId::new("vps-01");
        let json = serde_json::to_string(&id).expect("serialize host id");
        assert_eq!(json, "\"vps-01\"");

        let decoded: HostId = serde_json::from_str(&json).expect("deserialize host id");
        assert_eq!(decoded, id);
    }

    #[test]
    fn id_exposes_its_value() {
        let id = TaskId::from("task-42");
        assert_eq!(id.as_str(), "task-42");
        assert_eq!(id.to_string(), "task-42");
    }
}
