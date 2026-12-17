//! CacheShift discovery and isolated fixture testing. Live migration is deliberately absent.
mod discovery;
mod fixture_copy;
mod keyvalues;
mod launch;
mod planner;
mod preflight;
mod storage;

pub use discovery::{scan, CachePresence, Game, Gpu, Inventory, Library, LibraryAvailability};
pub use fixture_copy::{run_copy_fixture, CopyFixtureReport, CopySummary};
pub use planner::{app_class, plan, AppClass, Capacity, Plan, PlanStep, Profile};
pub use preflight::{preflight, Check, CheckState, PreflightReport, PreflightStatus, TreeSummary};
pub use storage::Mount;

pub const PROJECT_NAME: &str = "CacheShift";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
