use std::collections::HashSet;

use crate::local_source::LocalDiscoveredItem;
use crate::sync::ResolvedState;

/// The compiler owns target paths and plans; this carries resolved sources and the prior lock.
pub struct ReaderIr {
    pub resolved: ResolvedState,
    pub local_items: Vec<LocalDiscoveredItem>,
    /// `(target_root, "agents/<file>.md")` pairs adopted in place from managed targets.
    pub adopted_target_paths: HashSet<(String, String)>,
}
