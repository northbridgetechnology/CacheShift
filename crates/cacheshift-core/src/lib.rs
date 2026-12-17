//! Read-only CacheShift discovery. Migration and config editing are deliberately absent.
mod discovery;
mod keyvalues;
mod launch;
mod planner;
mod preflight;
mod storage;

pub use discovery::{scan, CachePresence, Game, Gpu, Inventory, Library, LibraryAvailability};
pub use planner::{app_class, plan, AppClass, Capacity, Plan, PlanStep, Profile};
pub use preflight::{preflight, Check, CheckState, PreflightReport, PreflightStatus, TreeSummary};
pub use storage::Mount;

pub const PROJECT_NAME: &str = "CacheShift";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
