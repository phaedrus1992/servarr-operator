//! Persistence types: PVC volumes, NFS mounts, and the persistence spec.
//!
//! Split out of `types.rs` to keep that module inside the size budget. One public type
//! per module, so the module budget stays satisfied.

mod nfs;
mod pvc;
mod spec;

pub use nfs::NfsMount;
pub use pvc::PvcVolume;
pub use spec::PersistenceSpec;
