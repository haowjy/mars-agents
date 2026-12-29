//! `mars.lock` version 3 holds the records of the machine that wrote it beside the versions. This
//! is how they are read together with `machine.lock`; what a sync does with them is in `sync::v3`.

use super::InstalledRecords;
use crate::layer::is_machine_local;
use crate::layout::Layout;

mod pulled;

/// What is installed here, from the records in `mars.lock` and those in `machine.lock`, which are
/// this machine's whole record when it is `complete`.
pub(super) fn installed(
    layout: &Layout,
    shared: &InstalledRecords,
    mut machine: InstalledRecords,
    complete: bool,
) -> InstalledRecords {
    if complete {
        pulled::claim(layout, &mut machine, shared);
        machine
    } else {
        join(shared.clone(), machine)
    }
}

/// What is installed here, from `mars.lock`'s records and a `machine.lock` that may hold only the
/// machine-local ones. A record both hold takes the machine's value. An item of a machine-local
/// source (a host's or the user's own) that took a project package's name replaces that package's:
/// it is the one installed.
fn join(mut shared: InstalledRecords, machine: InstalledRecords) -> InstalledRecords {
    shared.items.retain(|key, mine| {
        machine
            .items
            .get(key)
            .is_none_or(|item| item.source == mine.source || !is_machine_local(&item.source))
    });
    shared.join(machine);
    shared
}
