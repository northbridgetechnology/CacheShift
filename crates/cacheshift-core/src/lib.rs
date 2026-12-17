//! Read-only CacheShift discovery. Migration and config editing are deliberately absent.
mod discovery;
mod keyvalues;
mod storage;

pub use discovery::{scan, CachePresence, Game, Gpu, Inventory, Library, LibraryAvailability};
pub use storage::Mount;

pub const PROJECT_NAME: &str = "CacheShift";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
