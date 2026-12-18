//! CacheShift discovery and isolated fixture testing. Live migration is deliberately absent.
mod discovery;
mod fixture_copy;
mod fixture_journal;
mod keyvalues;
mod launch;
mod launch_fixture;
mod launch_preflight;
mod launch_preview;
mod launch_stage;
mod library_move;
mod planner;
mod preflight;
mod private_workspace;
mod shader;
mod shader_plan;
mod shader_runtime;
mod shader_snapshot;
mod storage;
mod tracking;

pub use discovery::{scan, CachePresence, Game, Gpu, Inventory, Library, LibraryAvailability};
pub use fixture_copy::{
    reconcile_fixture_journal, reconcile_recovery_fixture, run_copy_fixture, run_rollback_fixture,
    run_switch_fixture, run_transaction_fixture, CopyFixtureReport, CopySummary,
    ReconciliationReport, ReconciliationStatus, RecoveryReport, RecoveryStatus,
    RollbackFixtureReport, RollbackObservation, RollbackStage, RollbackStop, SwitchFixtureReport,
    SwitchObservation, SwitchStage, SwitchStop,
};
pub use fixture_journal::{
    inspect_fixture_journal, FixtureIntent, FixtureStop, JournalReport, JournalStage,
    WorkspaceEvidence,
};
pub use launch_fixture::{
    inspect_launch_preparation, run_launch_fixture, run_launch_preparation_fixture,
    LaunchFixtureReport, LaunchFixtureScenario, LaunchFixtureStatus, LaunchPreparationReport,
    LaunchPreparationStatus, LaunchPreparationStop,
};
pub use launch_preflight::{launch_preflight, LaunchPreflightReport, LaunchPreflightStatus};
pub use launch_preview::{
    launch_preview, LaunchAssignment, LaunchDecision, LaunchPreviewReport, LaunchPreviewStatus,
};
pub use launch_stage::{
    inspect_commit_fixture, run_commit_fixture, CommitFixtureReport, CommitFixtureStatus,
    CommitFixtureStop,
};
pub use launch_stage::{
    launch_apply_check, launch_stage, launch_stage_review, LaunchGateReport, LaunchGateStatus,
    LaunchStageReport, LaunchStageStatus,
};
pub use library_move::{
    capture_move_baseline, review_library_move, MoveBaseline, MoveReview, MoveStatus,
    PrefixContinuity,
};
pub use planner::{app_class, plan, AppClass, Capacity, Plan, PlanStep, Profile};
pub use preflight::{
    preflight, request_steam_shutdown, runtime_check, Check, CheckState, PreflightReport,
    PreflightStatus, RuntimeCheckReport, RuntimeStatus, SteamShutdownReport, SteamShutdownStatus,
    TreeSummary,
};
pub use shader::{shader_report, CacheSample, ShaderObservation, ShaderReport};
pub use shader_plan::{
    shader_plan, GraphicsBackend, ShaderPlan, ShaderPlanOptions, ShaderPlanStep, ShaderTarget,
};
pub use shader_runtime::{shader_runtime, RuntimeSetting, ShaderRuntimeReport};
pub use shader_snapshot::{
    shader_compare, shader_snapshot, CacheDelta, ShaderComparison, ShaderSnapshot,
};
pub use storage::Mount;
pub use tracking::{
    track_add, track_list, track_rebind, track_rebind_with_offline_ack, track_review,
    TrackingReview, TrackingSummary,
};

pub const PROJECT_NAME: &str = "CacheShift";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
