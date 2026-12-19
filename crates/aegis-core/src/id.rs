use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(u64);

        impl $name {
            #[must_use]
            pub const fn new(value: u64) -> Self {
                Self(value)
            }

            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

id_type!(
    /// Identifies a single network/resource request.
    RequestId
);
id_type!(
    /// Identifies a renderer process instance.
    RendererId
);
id_type!(
    /// Identifies a site-bound renderer context.
    SiteInstanceId
);
id_type!(
    /// Identifies a frame inside a browsing context tree.
    FrameId
);
id_type!(
    /// Identifies a navigation attempt.
    NavigationId
);
id_type!(
    /// Opaque handle for a browser-authorized storage operation.
    StorageHandle
);
id_type!(
    /// Identifies a compositor frame.
    CompositorFrameId
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_distinct_types_with_stable_display() {
        let request = RequestId::new(7);
        let renderer = RendererId::new(7);

        assert_eq!(request.get(), renderer.get());
        assert_eq!(request.to_string(), "7");
    }
}
