use cacheshift_core::{
    app_class, capture_move_baseline, inspect_commit_fixture, inspect_fixture_journal,
    inspect_launch_preparation, launch_apply_check, launch_preflight, launch_preview, launch_stage,
    launch_stage_review, plan, preflight, reconcile_fixture_journal, reconcile_recovery_fixture,
    request_steam_shutdown, review_library_move, run_commit_fixture, run_copy_fixture,
    run_launch_fixture, run_launch_preparation_fixture, run_rollback_fixture, run_switch_fixture,
    run_transaction_fixture, runtime_check, scan, shader_compare, shader_plan, shader_report,
    shader_runtime, shader_snapshot, track_add, track_list, track_rebind_with_offline_ack,
    track_review, CommitFixtureReport, CommitFixtureStatus, CommitFixtureStop, CopyFixtureReport,
    FixtureStop, Game, GraphicsBackend, Inventory, JournalReport, JournalStage,
    LaunchFixtureScenario, LaunchFixtureStatus, LaunchGateReport, LaunchGateStatus,
    LaunchPreflightStatus, LaunchPreparationReport, LaunchPreparationStatus, LaunchPreparationStop,
    LaunchPreviewStatus, LaunchStageReport, LaunchStageStatus, Library, MoveReview, MoveStatus,
    Plan, PreflightReport, PreflightStatus, Profile, ReconciliationReport, ReconciliationStatus,
    RecoveryStatus, RollbackFixtureReport, RollbackStage, RollbackStop, RuntimeStatus,
    ShaderComparison, ShaderPlan, ShaderPlanOptions, ShaderReport, ShaderRuntimeReport,
    SteamShutdownStatus, SwitchFixtureReport, SwitchStage, SwitchStop, TrackingSummary,
};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use std::{path::PathBuf, process::ExitCode};

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
}

#[derive(Clone, Copy, ValueEnum)]
enum CommitStopArg {
    Intent,
    ReplacementUnrecorded,
    ReplacementVerified,
    ExchangeUnrecorded,
    Completed,
}
impl From<CommitStopArg> for CommitFixtureStop {
    fn from(value: CommitStopArg) -> Self {
        match value {
            CommitStopArg::Intent => Self::Intent,
            CommitStopArg::ReplacementUnrecorded => Self::ReplacementUnrecorded,
            CommitStopArg::ReplacementVerified => Self::ReplacementVerified,
            CommitStopArg::ExchangeUnrecorded => Self::ExchangeUnrecorded,
            CommitStopArg::Completed => Self::Completed,
        }
    }
}

#[derive(Parser)]
#[command(
    name = "cacheshift",
    version,
    about = "Linux Steam storage diagnostics and disposable fixture transactions"
)]
struct Cli {
    #[arg(long, global = true)]
    steam_root: Option<PathBuf>,
    #[arg(long, value_enum, default_value = "text", global = true)]
    format: Format,
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum ProfileArg {
    Conservative,
    Balanced,
    Advanced,
}

impl From<ProfileArg> for Profile {
    fn from(value: ProfileArg) -> Self {
        match value {
            ProfileArg::Conservative => Self::Conservative,
            ProfileArg::Balanced => Self::Balanced,
            ProfileArg::Advanced => Self::Advanced,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum BackendArg {
    Unknown,
    Vkd3d,
    DxvkShader,
    DxvkLegacy,
    Native,
}
impl From<BackendArg> for GraphicsBackend {
    fn from(value: BackendArg) -> Self {
        match value {
            BackendArg::Unknown => Self::Unknown,
            BackendArg::Vkd3d => Self::Vkd3d,
            BackendArg::DxvkShader => Self::DxvkShader,
            BackendArg::DxvkLegacy => Self::DxvkLegacy,
            BackendArg::Native => Self::Native,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum LaunchScenarioArg {
    RoundTrip,
    AfterBackup,
    AfterApply,
    Conflict,
}

impl From<LaunchScenarioArg> for LaunchFixtureScenario {
    fn from(value: LaunchScenarioArg) -> Self {
        match value {
            LaunchScenarioArg::RoundTrip => Self::RoundTrip,
            LaunchScenarioArg::AfterBackup => Self::AfterBackup,
            LaunchScenarioArg::AfterApply => Self::AfterApply,
            LaunchScenarioArg::Conflict => Self::Conflict,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum LaunchPreparationArg {
    Prepared,
    AfterIntent,
    AfterBackupBeforeRecord,
    AfterBackup,
    AfterStageBeforeRecord,
    AfterStage,
}

impl From<LaunchPreparationArg> for LaunchPreparationStop {
    fn from(value: LaunchPreparationArg) -> Self {
        match value {
            LaunchPreparationArg::Prepared => Self::Prepared,
            LaunchPreparationArg::AfterIntent => Self::AfterIntent,
            LaunchPreparationArg::AfterBackupBeforeRecord => Self::AfterBackupBeforeRecord,
            LaunchPreparationArg::AfterBackup => Self::AfterBackup,
            LaunchPreparationArg::AfterStageBeforeRecord => Self::AfterStageBeforeRecord,
            LaunchPreparationArg::AfterStage => Self::AfterStage,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum StopArg {
    None,
    AfterIntent,
    AfterCopy,
}

impl From<StopArg> for FixtureStop {
    fn from(value: StopArg) -> Self {
        match value {
            StopArg::None => Self::None,
            StopArg::AfterIntent => Self::AfterIntent,
            StopArg::AfterCopy => Self::AfterCopy,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum SwitchStopArg {
    None,
    AfterIntent,
    AfterRename,
    AfterLink,
}

impl From<SwitchStopArg> for SwitchStop {
    fn from(value: SwitchStopArg) -> Self {
        match value {
            SwitchStopArg::None => Self::None,
            SwitchStopArg::AfterIntent => Self::AfterIntent,
            SwitchStopArg::AfterRename => Self::AfterRename,
            SwitchStopArg::AfterLink => Self::AfterLink,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum RollbackStopArg {
    None,
    AfterIntent,
    AfterReturnCopy,
    AfterLinkRetired,
    AfterRestore,
}

impl From<RollbackStopArg> for RollbackStop {
    fn from(value: RollbackStopArg) -> Self {
        match value {
            RollbackStopArg::None => Self::None,
            RollbackStopArg::AfterIntent => Self::AfterIntent,
            RollbackStopArg::AfterReturnCopy => Self::AfterReturnCopy,
            RollbackStopArg::AfterLinkRetired => Self::AfterLinkRetired,
            RollbackStopArg::AfterRestore => Self::AfterRestore,
        }
    }
}

#[derive(Subcommand)]
enum Command {
    Scan,
    Libraries {
        #[command(subcommand)]
        command: ListCommand,
    },
    Games {
        #[command(subcommand)]
        command: ListCommand,
    },
    Analyze {
        app_id: u32,
        #[arg(long)]
        library: Option<PathBuf>,
    },
    /// Export a read-only JSON snapshot for reviewing later Steam library moves.
    MoveSnapshot {
        app_id: u32,
    },
    /// Compare a prior app snapshot against fresh discovery; no rebind or writes.
    MoveReview {
        #[arg(long)]
        snapshot: PathBuf,
    },
    /// Persist a new observational game identity in a dedicated private state directory.
    TrackAdd {
        app_id: u32,
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// List observed tracking identities and their original/latest recorded library.
    TrackList {
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Compare recorded tracking evidence against fresh discovery, without writes.
    TrackReview {
        tracking_id: String,
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Explicitly append a verified observation binding; no Steam or game changes.
    TrackRebind {
        tracking_id: String,
        #[arg(long)]
        state_dir: PathBuf,
        #[arg(long)]
        expect_revision: u32,
        #[arg(long)]
        expect_library: PathBuf,
        /// Acknowledge an unrelated registered library observed offline in both snapshots; repeat for each.
        #[arg(long = "ack-offline-library")]
        acknowledged_offline: Vec<PathBuf>,
        #[arg(long)]
        confirm: bool,
    },
    /// Observe shader-cache configuration and bounded on-disk metadata.
    ShaderReport {
        app_id: u32,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        account: Option<u64>,
    },
    /// Compare a selected same-user game PID's initial environment with shader settings.
    ShaderRuntime {
        app_id: u32,
        #[arg(long)]
        pid: u32,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        account: Option<u64>,
    },
    /// Export bounded cache metadata to stdout as JSON; no cache contents.
    ShaderSnapshot {
        app_id: u32,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        account: Option<u64>,
    },
    /// Compare a selected app against an exported shader snapshot; no writes.
    ShaderCompare {
        app_id: u32,
        #[arg(long)]
        snapshot: PathBuf,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        account: Option<u64>,
    },
    /// Preview private shader-cache location choices; no writes or launch-option editing.
    ShaderPlan {
        app_id: u32,
        #[arg(long, value_enum, default_value = "balanced")]
        profile: ProfileArg,
        #[arg(long, value_enum, default_value = "unknown")]
        backend: BackendArg,
        /// Explicitly request a candidate NVIDIA driver path if a proprietary NVIDIA driver is observed.
        #[arg(long)]
        nvidia: bool,
        #[arg(long)]
        destination: Option<PathBuf>,
        #[arg(long)]
        reserve_gib: Option<u64>,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        account: Option<u64>,
    },
    /// Verify a scoped proposed launch configuration patch in memory; strictly read-only.
    LaunchPreview {
        app_id: u32,
        #[arg(long, value_enum, default_value = "balanced")]
        profile: ProfileArg,
        #[arg(long, value_enum, default_value = "unknown")]
        backend: BackendArg,
        /// Explicitly request a candidate NVIDIA driver path if a proprietary NVIDIA driver is observed.
        #[arg(long)]
        nvidia: bool,
        #[arg(long)]
        destination: Option<PathBuf>,
        #[arg(long)]
        reserve_gib: Option<u64>,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        account: Option<u64>,
    },
    /// Repeat launch patch, runtime, library and configuration-storage observations; no write authorization.
    LaunchPreflight {
        app_id: u32,
        #[arg(long, value_enum, default_value = "balanced")]
        profile: ProfileArg,
        #[arg(long, value_enum, default_value = "unknown")]
        backend: BackendArg,
        /// Explicitly request a candidate NVIDIA driver path if a proprietary NVIDIA driver is observed.
        #[arg(long)]
        nvidia: bool,
        #[arg(long)]
        destination: Option<PathBuf>,
        #[arg(long)]
        reserve_gib: Option<u64>,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        account: Option<u64>,
    },
    /// Stage private full-account backup and verified scoped proposal; never edit Steam.
    LaunchStage {
        app_id: u32,
        #[arg(long)]
        state_parent: PathBuf,
        /// Acknowledge retention of full account configuration copies, which can contain private data.
        #[arg(long)]
        approve_private_backup: bool,

        #[arg(long, value_enum, default_value = "balanced")]
        profile: ProfileArg,
        #[arg(long, value_enum, default_value = "unknown")]
        backend: BackendArg,
        /// Explicitly request a candidate NVIDIA driver path if a proprietary NVIDIA driver is observed.
        #[arg(long)]
        nvidia: bool,
        #[arg(long)]
        destination: Option<PathBuf>,
        #[arg(long)]
        reserve_gib: Option<u64>,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        account: Option<u64>,
    },
    /// Review private stage against current discovery and source; no writes.
    LaunchStageReview {
        app_id: u32,
        #[arg(long)]
        workspace: PathBuf,

        #[arg(long, value_enum, default_value = "balanced")]
        profile: ProfileArg,
        #[arg(long, value_enum, default_value = "unknown")]
        backend: BackendArg,
        /// Explicitly request a candidate NVIDIA driver path if a proprietary NVIDIA driver is observed.
        #[arg(long)]
        nvidia: bool,
        #[arg(long)]
        destination: Option<PathBuf>,
        #[arg(long)]
        reserve_gib: Option<u64>,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        account: Option<u64>,
    },
    /// Final read-only check of a prepared stage, runtime and exact offline acknowledgement.
    LaunchApplyCheck {
        app_id: u32,
        #[arg(long)]
        workspace: PathBuf,
        /// Repeat for each intentionally disconnected, currently known-offline library.
        #[arg(long)]
        ack_offline_library: Vec<PathBuf>,

        #[arg(long, value_enum, default_value = "balanced")]
        profile: ProfileArg,
        #[arg(long, value_enum, default_value = "unknown")]
        backend: BackendArg,
        /// Explicitly request a candidate NVIDIA driver path if a proprietary NVIDIA driver is observed.
        #[arg(long)]
        nvidia: bool,
        #[arg(long)]
        destination: Option<PathBuf>,
        #[arg(long)]
        reserve_gib: Option<u64>,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        account: Option<u64>,
    },
    /// Request normal native Steam exit after explicit consent; never force terminate.
    SteamShutdown {
        #[arg(long)]
        approve_steam_shutdown: bool,
    },
    /// Observe visible same-user Steam/Wine/Proton runtime; no signals or exclusion guarantee.
    RuntimeCheck,
    /// Generate a read-only optimization preview.
    Plan {
        app_id: u32,
        #[arg(long, value_enum, default_value = "balanced")]
        profile: ProfileArg,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        destination: Option<PathBuf>,
        #[arg(long)]
        reserve_gib: Option<u64>,
        #[arg(long)]
        account: Option<u64>,
    },
    /// Inspect a potential prefix relocation without creating or changing files.
    Preflight {
        app_id: u32,
        #[arg(long, value_enum, default_value = "balanced")]
        profile: ProfileArg,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        destination: Option<PathBuf>,
        #[arg(long)]
        reserve_gib: Option<u64>,
        #[arg(long)]
        account: Option<u64>,
    },
    /// Apply a freshly staged generated configuration only; no real Steam root is accepted.
    LaunchCommitFixture {
        #[arg(long)]
        source_parent: PathBuf,
        #[arg(long)]
        fast_parent: PathBuf,
        #[arg(long)]
        approve_fixture_apply: bool,
        #[arg(long, value_enum, default_value = "completed")]
        stop: CommitStopArg,
    },
    /// Read-only reconciliation of a retained generated application fixture.
    LaunchCommitInspect {
        #[arg(long)]
        source_root: PathBuf,
        #[arg(long)]
        stage: PathBuf,
        #[arg(long)]
        journal: PathBuf,
    },
    /// Generate and durably prepare a synthetic launch transaction; never switch files.
    LaunchPrepareFixture {
        #[arg(long)]
        parent: PathBuf,
        #[arg(long, value_enum, default_value = "prepared")]
        stop: LaunchPreparationArg,
    },
    /// Reobserve a retained generated launch-preparation fixture without mutations.
    LaunchPrepareInspect {
        #[arg(long)]
        workspace: PathBuf,
    },
    /// Exercise a generated scoped configuration edit, backup and rollback; fixture only.
    LaunchFixture {
        #[arg(long)]
        parent: PathBuf,
        #[arg(long, value_enum, default_value = "round-trip")]
        scenario: LaunchScenarioArg,
    },
    /// Generate, copy and verify synthetic fixtures only; never a real game.
    CopyFixture {
        #[arg(long)]
        source_parent: PathBuf,
        #[arg(long)]
        destination_parent: PathBuf,
    },
    /// Test durable journal boundaries using newly generated disposable fixtures.
    TransactionFixture {
        #[arg(long)]
        source_parent: PathBuf,
        #[arg(long)]
        destination_parent: PathBuf,
        #[arg(long, value_enum, default_value = "none")]
        stop_after: StopArg,
    },
    /// Read recorded fixture journal state; never recover or modify data.
    JournalInspect {
        #[arg(long)]
        journal: PathBuf,
    },
    /// Compare a generated fixture journal with observed source and copy state; read-only.
    JournalReconcile {
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        source_parent: PathBuf,
        #[arg(long)]
        destination_parent: PathBuf,
    },
    /// Read-only reconciliation of retained synthetic switch or rollback journals.
    RecoveryReconcile {
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        source_parent: PathBuf,
        #[arg(long)]
        destination_parent: PathBuf,
    },
    /// Copy, back up and link only freshly generated synthetic fixture directories.
    SwitchFixture {
        #[arg(long)]
        source_parent: PathBuf,
        #[arg(long)]
        destination_parent: PathBuf,
        #[arg(long, value_enum, default_value = "none")]
        stop_after: SwitchStopArg,
    },
    /// Generate, switch, simulate newer saves and return current synthetic data to the source filesystem.
    RollbackFixture {
        #[arg(long)]
        source_parent: PathBuf,
        #[arg(long)]
        destination_parent: PathBuf,
        #[arg(long, value_enum, default_value = "none")]
        stop_after: RollbackStopArg,
    },
    Doctor,
}

#[derive(Subcommand)]
enum ListCommand {
    List,
}

fn json<T: Serialize + ?Sized>(value: &T) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(value).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn mount_text(mount: Option<&cacheshift_core::Mount>) -> String {
    match mount {
        Some(m) => format!(
            "{} · {} · {}",
            m.source,
            m.filesystem,
            match m.rotational {
                Some(true) => "HDD",
                Some(false) => "non-rotational",
                None => "media unknown",
            }
        ),
        None => "mount unknown".into(),
    }
}

fn library_text(library: &Library) {
    println!(
        "{:?}  {}  [{}]",
        library.availability,
        library.path.display(),
        mount_text(library.mount.as_ref())
    );
    if let Some(reason) = &library.reason {
        println!("  {reason}");
    }
}

fn game_text(game: &Game, detailed: bool) {
    let size = game
        .manifest_size_bytes
        .map_or("unknown size".to_owned(), |n| {
            format!("{:.2} GiB (manifest)", n as f64 / 1073741824.0)
        });
    println!(
        "{}  {}  ·  {}  ·  {}  [{:?}]",
        game.app_id,
        game.name,
        size,
        game.library.display(),
        app_class(game.app_id)
    );
    if detailed {
        println!(
            "  Install: {} (present={})",
            game.install_dir.display(),
            game.install_present
        );
        for (label, cache) in [
            ("Proton prefix", &game.prefix),
            ("Steam shader cache", &game.steam_shader_cache),
        ] {
            println!("  {label}: {} · {}", cache.state, cache.path.display());
            if let Some(target) = &cache.resolved_path {
                println!(
                    "    Resolved: {} [{}]",
                    target.display(),
                    mount_text(cache.mount.as_ref())
                );
            }
        }
        println!("  Private driver/pipeline caches: use shader-report. Renderer not verified.");
    }
}

fn scan_text(inventory: &Inventory, doctor: bool) {
    println!("Steam root: {}", inventory.steam_root.display());
    println!(
        "Libraries: {} | Manifest entries: {}",
        inventory.libraries.len(),
        inventory.games.len()
    );
    for library in &inventory.libraries {
        library_text(library);
    }
    println!("GPUs (PCI detection):");
    for gpu in &inventory.gpus {
        println!(
            "  {} {} {} · driver {}",
            gpu.pci_address,
            gpu.vendor,
            gpu.device_id,
            gpu.driver.as_deref().unwrap_or("unknown")
        );
    }
    if doctor {
        println!("\nObserved game locations:");
        for game in &inventory.games {
            game_text(game, true);
        }
        println!("\nNo migration, performance measurement, or cache-hit validation performed.");
    }
}

fn shader_text(report: &ShaderReport) {
    println!(
        "Shader cache report: {} ({}) | Read-only",
        report.name, report.app_id
    );
    println!("Library: {}", report.library.display());
    println!("Launch settings: {}", report.launch_inspection);
    if let Some(account) = report.account {
        println!("Steam userdata account: {account}");
    }
    for (key, value) in &report.literal_controls {
        println!("  Configured {key}={value}");
    }
    for item in &report.observations {
        println!("\n{}: {} ({})", item.component, item.state, item.provenance);
        if let Some(path) = &item.path {
            println!("  Path: {}", path.display());
        }
        if let Some(path) = &item.resolved_path {
            println!(
                "  Resolved: {} [{}]",
                path.display(),
                mount_text(item.mount.as_ref())
            );
        }
        if let Some(sample) = &item.sample {
            println!(
                "  {}: {} files, {:.2} MiB logical bytes, {} entries examined, {} omitted",
                if sample.complete {
                    "Observed"
                } else {
                    "Partial"
                },
                sample.regular_files,
                sample.logical_bytes as f64 / 1048576.0,
                sample.entries_examined,
                sample.omitted_entries
            );
            if let Some(t) = sample.newest_file_mtime_unix {
                println!("  Newest observed file mtime (Unix seconds): {t}");
            }
        }
    }
    for note in &report.notes {
        println!("- {note}");
    }
    println!("No runtime verification, cache changes or Steam writes.");
}

fn shader_runtime_text(report: &ShaderRuntimeReport) {
    println!(
        "Shader runtime observation: {} ({}) | Read-only",
        report.name, report.app_id
    );
    println!("PID: {} | Start ticks: {}", report.pid, report.start_ticks);
    println!("Library: {}", report.library.display());
    println!("Evidence: {}", report.observation);
    println!("Mount namespace: {}", report.mount_namespace);
    println!("Launch settings: {}", report.launch_inspection);
    for item in &report.settings {
        println!("\n{}: {}", item.variable, item.observation);
        println!(
            "  Reference ({}): {}",
            item.reference_kind,
            item.reference.as_deref().unwrap_or("not observed")
        );
        println!(
            "  Initial environment: {}",
            item.process_initial_value
                .as_deref()
                .unwrap_or("not observed or invalid")
        );
    }
    for note in &report.notes {
        println!("- {note}");
    }
}
fn shader_compare_text(report: &ShaderComparison) {
    println!(
        "Shader-cache comparison: {} ({}) | Read-only",
        report.name, report.app_id
    );
    println!("Library: {}", report.library.display());
    println!(
        "Observation times (Unix seconds): {} -> {}",
        report.before_unix_seconds, report.after_unix_seconds
    );
    println!(
        "Literal cache controls changed: {}",
        report.literal_controls_changed
    );
    for item in &report.observations {
        println!(
            "\n{}: {} ({} -> {})",
            item.component, item.status, item.before_state, item.after_state
        );
        if let Some(path) = &item.path {
            println!("  Current path: {}", path.display());
        }
        let bytes = |value: Option<u64>| {
            value.map_or("unverified".to_owned(), |n| {
                format!("{:.2} MiB", n as f64 / 1048576.0)
            })
        };
        println!(
            "  Complete sample bytes: {} -> {}",
            bytes(item.before_logical_bytes),
            bytes(item.after_logical_bytes)
        );
        if let Some(delta) = item.logical_byte_delta {
            println!(
                "  Logical byte delta: {delta:+} bytes ({:+.2} MiB)",
                delta as f64 / 1048576.0
            );
            println!("  Unique inode observations: {} unchanged metadata, {} changed metadata, {} newly observed, {} no longer observed", item.retained_unchanged_metadata.unwrap_or_default(), item.retained_changed_metadata.unwrap_or_default(), item.newly_observed_inodes.unwrap_or_default(), item.no_longer_observed_inodes.unwrap_or_default());
        }
    }
    for note in &report.notes {
        println!("- {note}");
    }
}
fn shader_plan_text(report: &ShaderPlan) {
    println!(
        "Shader optimization preview: {} ({}) | Read-only",
        report.name, report.app_id
    );
    println!(
        "Profile: {:?} | User-declared backend: {:?}",
        report.profile, report.user_declared_backend
    );
    println!(
        "NVIDIA driver observed: {} | Requested: {}",
        report.nvidia_driver_observed, report.nvidia_requested
    );
    println!("Launch settings: {}", report.launch_inspection);
    println!(
        "Destination: {} ({})",
        report.destination.root.display(),
        report.destination.status
    );
    println!(
        "Destination mount: {}",
        mount_text(report.destination.mount.as_ref())
    );
    if let Some(bytes) = report.destination.available_bytes {
        println!(
            "Available: {:.2} GiB | Reserve: {:.2} GiB",
            bytes as f64 / 1073741824.0,
            report.destination.reserve_bytes as f64 / 1073741824.0
        );
    }
    for step in &report.steps {
        println!("\n{}: {}\n  {}", step.component, step.status, step.reason);
        if let Some(path) = &step.configured_path {
            println!(
                "  Observed: {} [{}]",
                path.display(),
                mount_text(step.observed_mount.as_ref())
            );
        }
        if let (Some(var), Some(path)) = (&step.variable, &step.proposed_path) {
            println!("  Candidate variable: {var}");
            println!("  Candidate value: {}", path.display());
        }
    }
    for note in &report.notes {
        println!("- {note}");
    }
}
fn plan_text(p: &Plan) {
    println!("Optimization plan: {} ({})", p.name, p.app_id);
    println!(
        "Profile: {:?} | Decision: {} | Preview only",
        p.profile, p.decision
    );
    println!("Launch settings: {}", p.launch_inspection);
    if let Some(account) = p.account {
        println!("Steam userdata account: {account}");
    }
    println!(
        "Destination: {} ({})",
        p.capacity.destination_root.display(),
        p.capacity.status
    );
    if let Some(free) = p.capacity.available_bytes {
        println!(
            "Available: {:.2} GiB | Reserve: {:.2} GiB",
            free as f64 / 1073741824.0,
            p.capacity.reserve_bytes as f64 / 1073741824.0
        );
    }
    if let Some(needed) = p.capacity.estimated_copy_bytes {
        println!(
            "Estimated copy requirement: {:.2} GiB",
            needed as f64 / 1073741824.0
        );
    }
    for s in &p.steps {
        println!("\n{}: {}\n  {}", s.component, s.status, s.reason);
        if let Some(path) = &s.source {
            println!("  Observed: {}", path.display());
        }
        if let Some(target) = &s.proposed_target {
            println!("  Proposed: {}", target.display());
        }
        if let Some(mount) = &s.observed_mount {
            println!("  Storage: {}", mount_text(Some(mount)));
        }
    }
    for warning in &p.warnings {
        eprintln!("Warning: {warning}");
    }
    println!("\nNo files modified. This is not an executable migration plan.");
}

fn preflight_text(report: &PreflightReport) {
    println!("Prefix preflight: {} ({})", report.name, report.app_id);
    println!(
        "Status: {:?} | Plan: {} | Read-only",
        report.status, report.plan_decision
    );
    if let Some(path) = &report.source {
        println!(
            "Source: {} [{}]",
            path.display(),
            mount_text(report.source_mount.as_ref())
        );
    }
    if let Some(path) = &report.target {
        println!(
            "Proposed target: {} [{}]",
            path.display(),
            mount_text(report.target_mount.as_ref())
        );
    }
    if let Some(tree) = &report.tree {
        println!(
            "Source tree: {} directories, {} regular files, {} symlinks",
            tree.directories, tree.regular_files, tree.symlinks
        );
    }
    if let Some(available) = report.available_bytes {
        println!(
            "Observed capacity: {:.2} GiB | Reserve: {:.2} GiB",
            available as f64 / 1073741824.0,
            report.reserve_bytes as f64 / 1073741824.0
        );
    }
    if let Some(estimate) = report.estimated_copy_bytes {
        println!("Estimated copy: {:.2} GiB", estimate as f64 / 1073741824.0);
    }
    for check in &report.checks {
        println!("  [{:?}] {}: {}", check.state, check.code, check.detail);
    }
    println!("No files modified or processes stopped. No write authorization.");
}

fn copy_fixture_text(report: &CopyFixtureReport) {
    println!("Disposable fixture copy: Verified");
    println!(
        "Source: {} [{}]",
        report.source_prefix.display(),
        mount_text(Some(&report.source_mount))
    );
    println!(
        "Copy: {} [{}]",
        report.copied_prefix.display(),
        mount_text(Some(&report.destination_mount))
    );
    println!(
        "Verified: {} directories, {} regular files, {} symlinks, {} hard-link groups, {} logical regular-file bytes",
        report.summary.directories,
        report.summary.regular_files,
        report.summary.symlinks,
        report.summary.hard_link_groups,
        report.summary.logical_regular_bytes
    );
    for attribute in &report.verified_attributes {
        println!("  [Passed] {attribute}");
    }
    for limitation in &report.deferred {
        println!("  [Deferred] {limitation}");
    }
    println!("Original fixture unchanged on observed fields. Both workspaces retained.");
    println!("Fixture only. No live Steam paths, configuration, or game links modified.");
}

fn journal_text(report: &JournalReport) {
    println!(
        "Disposable fixture journal: {:?}",
        report.last_recorded_stage
    );
    println!("Transaction: {}", report.intent.transaction_id);
    println!("Journal: {}", report.journal_directory.display());
    println!(
        "Recorded source: {}",
        report.intent.source_workspace.path.join("prefix").display()
    );
    println!(
        "Recorded copy: {}",
        report
            .intent
            .destination_workspace
            .path
            .join("prefix")
            .display()
    );
    if let Some(summary) = &report.recorded_summary {
        println!("Recorded verified copy: {} files, {} directories, {} symlinks, {} hard-link groups, {} logical bytes",
            summary.regular_files, summary.directories, summary.symlinks, summary.hard_link_groups, summary.logical_regular_bytes);
    } else {
        println!(
            "No durable verification outcome recorded. Do not assume the copy succeeded or failed."
        );
    }
    println!("Recorded state only; no filesystem reconciliation, recovery authorization or live migration.");
    println!("Both generated workspaces retained.");
}

fn reconciliation_text(report: &ReconciliationReport) {
    println!("Disposable fixture reconciliation: {:?}", report.status);
    println!("Transaction: {}", report.journal.intent.transaction_id);
    println!("Recorded stage: {:?}", report.journal.last_recorded_stage);
    println!("Observation: {}", report.detail);
    if let Some(summary) = &report.observed_summary {
        println!("Observed matching copy: {} files, {} directories, {} symlinks, {} hard-link groups, {} logical bytes",
            summary.regular_files, summary.directories, summary.symlinks, summary.hard_link_groups, summary.logical_regular_bytes);
    }
    println!("Historical source content not proven. No recovery authorization or live migration.");
    println!("Read-only observation; no files intentionally written, moved, or removed.");
}

fn switch_text(report: &SwitchFixtureReport) {
    println!(
        "Disposable fixture switch: {:?}",
        report.last_recorded_stage
    );
    println!("Transaction: {}", report.transaction_id);
    println!("Observed state: {:?}", report.observed_state);
    println!("Original path: {}", report.source_prefix.display());
    println!("Backup path: {}", report.backup_prefix.display());
    println!("Target path: {}", report.target_prefix.display());
    println!("Copy journal: {}", report.copy_journal_directory.display());
    println!(
        "Switch journal: {}",
        report.switch_journal_directory.display()
    );
    println!("Backup verified: {}", report.backup_verified);
    println!("Link verified: {}", report.link_verified);
    println!("Verified copy: {} files, {} directories, {} symlinks, {} hard-link groups, {} logical bytes",
        report.summary.regular_files, report.summary.directories, report.summary.symlinks, report.summary.hard_link_groups, report.summary.logical_regular_bytes);
    println!("Fixture only. Both workspaces retained; recovery and live migration disabled.");
}

fn rollback_text(report: &RollbackFixtureReport) {
    println!(
        "Disposable fixture rollback: {:?}",
        report.last_recorded_stage
    );
    println!("Transaction: {}", report.transaction_id);
    println!("Observed state: {:?}", report.observed_state);
    println!("Original prefix path: {}", report.source_prefix.display());
    println!("Historical backup: {}", report.backup_prefix.display());
    println!("Current NVMe copy: {}", report.target_prefix.display());
    println!("Return staging path: {}", report.staging_prefix.display());
    println!("Retired link path: {}", report.retired_link.display());
    println!(
        "Rollback journal: {}",
        report.rollback_journal_directory.display()
    );
    println!(
        "Historical backup preserved: {}",
        report.historical_backup_preserved
    );
    println!("NVMe copy preserved: {}", report.nvme_copy_preserved);
    println!(
        "Current data verified in return copy: {}",
        report.current_data_verified_in_return_copy
    );
    println!(
        "Restored ordinary prefix verified: {}",
        report.restored_prefix_verified
    );
    println!("Historical save SHA-256: {}", report.original_save_sha256);
    println!("Newer save SHA-256: {}", report.newer_save_sha256);
    println!("New file SHA-256: {}", report.new_file_sha256);
    if let Some(hash) = &report.restored_save_sha256 {
        println!("Restored save SHA-256: {hash}");
    }
    println!("Fixture only. Both workspaces retained; recovery and live migration disabled.");
}

fn select_game<'a>(
    inventory: &'a Inventory,
    app_id: u32,
    library: Option<&PathBuf>,
) -> Result<&'a Game, String> {
    let matches: Vec<_> = inventory
        .games
        .iter()
        .filter(|g| g.app_id == app_id && (library.is_none() || library == Some(&g.library)))
        .collect();
    match matches.as_slice() {
        [] => Err("AppID not found in scanned online libraries".into()),
        [game] => Ok(*game),
        _ => Err("AppID is ambiguous; specify exact --library PATH from inventory".into()),
    }
}

fn move_review_text(review: &MoveReview) {
    println!("Steam library move review: {:?}", review.status);
    println!("AppID: {}", review.app_id);
    println!("Previous library: {}", review.previous_library.display());
    println!(
        "Current library: {}",
        review
            .current_library
            .as_deref()
            .map_or_else(|| "unverified".into(), |p| p.display().to_string())
    );
    println!("Prefix continuity: {:?}", review.prefix_continuity);
    for (label, path) in [
        ("Prior resolved prefix", &review.previous_resolved_prefix),
        ("Current resolved prefix", &review.current_resolved_prefix),
        (
            "Prior Steam shader-cache path",
            &review.previous_shader_cache,
        ),
        (
            "Current Steam shader-cache path",
            &review.current_shader_cache,
        ),
    ] {
        println!(
            "{label}: {}",
            path.as_deref()
                .map_or_else(|| "unverified".into(), |p| p.display().to_string())
        );
    }
    println!(
        "Current prefix on non-rotational storage: {:?}",
        review.current_prefix_fast
    );
    println!(
        "Original library prefix state: {}",
        review
            .previous_library_prefix_state
            .as_deref()
            .unwrap_or("unverified")
    );
    for path in &review.unresolved_libraries {
        println!("Unresolved library: {}", path.display());
    }
    for path in &review.acknowledgeable_offline_libraries {
        println!("Observed offline in both snapshots: {}", path.display());
    }
    for item in &review.detail {
        println!(" - {item}");
    }
    println!("No rebind authorization, live migration or Steam writes.");
}

fn tracking_text(report: &TrackingSummary) {
    println!("Tracking ID: {}", report.tracking_id);
    println!("AppID: {}", report.app_id);
    println!("Steam root: {}", report.steam_root.display());
    println!("Original library: {}", report.original_library.display());
    println!("Recorded library: {}", report.current_library.display());
    println!("Tracking revision: {}", report.revision);
    for path in &report.acknowledged_offline_libraries {
        println!("Acknowledged offline library: {}", path.display());
    }
    println!("Observation tracking only; no adoption, live migration or Steam writes.");
}

fn launch_preparation_text(report: &LaunchPreparationReport) {
    println!("Disposable launch preparation: {:?}", report.status);
    println!("Workspace: {}", report.workspace.display());
    println!("Recorded checkpoints: {}", report.recorded_checkpoints);
    println!("Original verified: {}", report.original_verified);
    println!("Backup bytes observed matching: {}", report.backup_verified);
    println!("Staged bytes observed matching: {}", report.staged_verified);
    println!("{}", report.detail);
    for note in &report.notes {
        println!("- {note}");
    }
    println!("No live apply or recovery authorization.");
}

fn launch_stage_text(report: &LaunchStageReport) {
    println!(
        "Private launch stage: {} | {:?}",
        report.app_id, report.status
    );
    if let Some(workspace) = &report.workspace {
        println!("Workspace: {}", workspace.display());
    }
    if let Some(preview) = &report.preview {
        println!("Patch preview: {:?} | {}", preview.status, preview.reason);
        for assignment in &preview.assignments {
            println!(
                "Candidate only: {} = {}",
                assignment.variable,
                assignment.path.display()
            );
        }
    }
    println!("Retained copy verified: {}", report.retained_copy_verified);
    println!(
        "Current source verified: {}",
        report.current_source_verified
    );
    for library in &report.unavailable_libraries {
        println!("Unavailable library: {}", library.display());
    }
    println!("{}", report.detail);
    for note in &report.notes {
        println!("- {note}");
    }
    println!("No live apply or recovery authorization.");
}

fn launch_gate_text(report: &LaunchGateReport) {
    println!(
        "Launch application gate: {} | {:?}",
        report.app_id, report.status
    );
    println!("Workspace: {}", report.workspace.display());
    println!("Retained copy verified: {}", report.retained_verified);
    println!(
        "Current source verified: {}",
        report.current_source_verified
    );
    for library in &report.offline_libraries {
        println!("Known offline library: {}", library.display());
    }
    println!(
        "Exact offline acknowledgement: {}",
        report.offline_ack_valid
    );
    println!("Inventory verified: {}", report.inventory_verified);
    println!(
        "Runtime before: {:?} | {}",
        report.runtime_before.status, report.runtime_before.detail
    );
    if let Some(after) = &report.runtime_after {
        println!("Runtime after: {:?} | {}", after.status, after.detail);
    }
    if let Some(preflight) = &report.preflight {
        println!("Preflight: {:?}", preflight.status);
        for check in &preflight.checks {
            println!(" [{:?}] {}: {}", check.state, check.code, check.detail);
        }
    }
    println!("{}", report.detail);
    println!("Read-only gate; no live apply authorization.");
}

fn commit_fixture_text(report: &CommitFixtureReport) {
    println!("Generated launch commit: {:?}", report.status);
    println!("Source root: {}", report.source_root.display());
    println!("Stage: {}", report.stage.display());
    println!("Journal: {}", report.journal.display());
    println!(
        "Retained original verified: {}",
        report.retained_original_verified
    );
    println!(
        "Current original verified: {}",
        report.current_original_verified
    );
    println!(
        "Current proposal active and verified: {}",
        report.current_proposal_verified
    );
    println!("{}", report.detail);
    println!("Fixture only; no live Steam changes or recovery authorization.");
}

fn run(cli: Cli) -> Result<ExitCode, String> {
    if let Command::SteamShutdown {
        approve_steam_shutdown,
    } = &cli.command
    {
        if cli.steam_root.is_some() {
            return Err(
                "steam-shutdown detects the native Steam client; --steam-root is not accepted"
                    .into(),
            );
        }
        let report = request_steam_shutdown(*approve_steam_shutdown)?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            println!("Native Steam shutdown: {:?}", report.status);
            println!(
                "Before: {:?} | {}",
                report.before.status, report.before.detail
            );
            println!("After: {:?} | {}", report.after.status, report.after.detail);
            println!("{}", report.detail);
            println!("No force termination or live apply authorization.");
        }
        return Ok(
            if matches!(
                report.status,
                SteamShutdownStatus::NotRunningObserved | SteamShutdownStatus::RequestSent
            ) && report.after.status == RuntimeStatus::NoMatchingProcessObserved
            {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            },
        );
    }

    let commit_report = match &cli.command {
        Command::LaunchCommitFixture {
            source_parent,
            fast_parent,
            approve_fixture_apply,
            stop,
        } => {
            if cli.steam_root.is_some() {
                return Err("launch-commit-fixture accepts only new generated source; --steam-root not accepted".into());
            }
            Some(run_commit_fixture(
                source_parent,
                fast_parent,
                (*stop).into(),
                *approve_fixture_apply,
            )?)
        }
        Command::LaunchCommitInspect {
            source_root,
            stage,
            journal,
        } => {
            if cli.steam_root.is_some() {
                return Err("launch-commit-inspect does not accept --steam-root".into());
            }
            Some(inspect_commit_fixture(source_root, stage, journal)?)
        }
        _ => None,
    };
    if let Some(report) = commit_report {
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            commit_fixture_text(&report);
        }
        return Ok(if report.status == CommitFixtureStatus::Completed {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        });
    }

    let preparation_report = match &cli.command {
        Command::LaunchPrepareFixture { parent, stop } => {
            if cli.steam_root.is_some() {
                return Err(
                    "launch-prepare-fixture does not accept --steam-root or existing config".into(),
                );
            }
            Some(run_launch_preparation_fixture(parent, (*stop).into())?)
        }
        Command::LaunchPrepareInspect { workspace } => {
            if cli.steam_root.is_some() {
                return Err(
                    "launch-prepare-inspect does not accept --steam-root or existing config".into(),
                );
            }
            Some(inspect_launch_preparation(workspace)?)
        }
        _ => None,
    };
    if let Some(report) = preparation_report {
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            launch_preparation_text(&report);
        }
        return Ok(if report.status == LaunchPreparationStatus::Prepared {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        });
    }

    if matches!(&cli.command, Command::RuntimeCheck) {
        if cli.steam_root.is_some() {
            return Err("runtime-check observes the invoking user's visible processes; --steam-root is not accepted".into());
        }
        let report = runtime_check()?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            println!("Runtime observation: {:?}", report.status);
            println!("{}", report.detail);
            println!("No processes stopped; no runtime exclusion or write authorization.");
        }
        return Ok(
            if report.status == RuntimeStatus::NoMatchingProcessObserved {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            },
        );
    }

    if let Command::LaunchFixture { parent, scenario } = &cli.command {
        if cli.steam_root.is_some() {
            return Err(
                "launch-fixture does not accept --steam-root or existing configuration".into(),
            );
        }
        let report = run_launch_fixture(parent, (*scenario).into())?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            println!(
                "Disposable launch configuration fixture: {:?}",
                report.status
            );
            println!("Workspace: {}", report.workspace.display());
            println!("Synthetic AppID: {}", report.fixture_app_id);
            println!("Original backup verified: {}", report.backup_verified);
            println!("Scoped edit verified: {}", report.scoped_edit_verified);
            println!(
                "Applied configuration verified: {}",
                report.applied_verified
            );
            println!(
                "Exact original bytes restored: {}",
                report.restored_exact_bytes
            );
            println!(
                "Conflicting edit preserved: {}",
                report.conflicting_edit_preserved
            );
            for note in &report.notes {
                println!("- {note}");
            }
        }
        return Ok(if report.status == LaunchFixtureStatus::Restored {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        });
    }

    if let Command::CopyFixture {
        source_parent,
        destination_parent,
    } = &cli.command
    {
        if cli.steam_root.is_some() {
            return Err("copy-fixture does not accept --steam-root or use Steam discovery".into());
        }
        let report = run_copy_fixture(source_parent, destination_parent)?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            copy_fixture_text(&report);
        }
        return Ok(ExitCode::SUCCESS);
    }

    if let Command::TransactionFixture {
        source_parent,
        destination_parent,
        stop_after,
    } = &cli.command
    {
        if cli.steam_root.is_some() {
            return Err(
                "transaction-fixture does not accept --steam-root or use Steam discovery".into(),
            );
        }
        let report =
            run_transaction_fixture(source_parent, destination_parent, (*stop_after).into())?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            journal_text(&report);
        }
        return Ok(
            if report.last_recorded_stage == JournalStage::CopyVerified {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            },
        );
    }
    if let Command::JournalInspect { journal } = &cli.command {
        if cli.steam_root.is_some() {
            return Err(
                "journal-inspect does not accept --steam-root or use Steam discovery".into(),
            );
        }
        let report = inspect_fixture_journal(journal)?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            journal_text(&report);
        }
        return Ok(
            if report.last_recorded_stage == JournalStage::CopyVerified {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            },
        );
    }

    if let Command::JournalReconcile {
        journal,
        source_parent,
        destination_parent,
    } = &cli.command
    {
        if cli.steam_root.is_some() {
            return Err(
                "journal-reconcile does not accept --steam-root or use Steam discovery".into(),
            );
        }
        let report = reconcile_fixture_journal(journal, source_parent, destination_parent)?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            reconciliation_text(&report);
        }
        return Ok(
            if report.status == ReconciliationStatus::MatchingCopyRecorded {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            },
        );
    }

    if let Command::RecoveryReconcile {
        journal,
        source_parent,
        destination_parent,
    } = &cli.command
    {
        if cli.steam_root.is_some() {
            return Err(
                "recovery-reconcile does not accept --steam-root or use Steam discovery".into(),
            );
        }
        let report = reconcile_recovery_fixture(journal, source_parent, destination_parent)?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            println!("Disposable recovery reconciliation: {:?}", report.status);
            println!("Transaction: {}", report.transaction_id);
            println!("Recorded stage: {}", report.recorded_stage);
            println!("Observed state: {}", report.observed_state);
            println!("Observation: {}", report.detail);
            println!("Read-only fixture observation; no recovery authorization or live migration.");
        }
        return Ok(if report.status == RecoveryStatus::Completed {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        });
    }

    if let Command::SwitchFixture {
        source_parent,
        destination_parent,
        stop_after,
    } = &cli.command
    {
        if cli.steam_root.is_some() {
            return Err(
                "switch-fixture does not accept --steam-root or use Steam discovery".into(),
            );
        }
        let report = run_switch_fixture(source_parent, destination_parent, (*stop_after).into())?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            switch_text(&report);
        }
        return Ok(
            if report.last_recorded_stage == SwitchStage::SwitchVerified {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            },
        );
    }

    if let Command::RollbackFixture {
        source_parent,
        destination_parent,
        stop_after,
    } = &cli.command
    {
        if cli.steam_root.is_some() {
            return Err(
                "rollback-fixture does not accept --steam-root or use Steam discovery".into(),
            );
        }
        let report = run_rollback_fixture(source_parent, destination_parent, (*stop_after).into())?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            rollback_text(&report);
        }
        return Ok(
            if report.last_recorded_stage == RollbackStage::RollbackVerified {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            },
        );
    }

    if let Command::MoveSnapshot { app_id } = &cli.command {
        let baseline = capture_move_baseline(cli.steam_root.as_deref(), *app_id)?;
        // A snapshot is always JSON so that stdout can be redirected to a user-selected file.
        json(&baseline)?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Command::MoveReview { snapshot } = &cli.command {
        let review = review_library_move(cli.steam_root.as_deref(), snapshot)?;
        if matches!(cli.format, Format::Json) {
            json(&review)?;
        } else {
            move_review_text(&review);
        }
        return Ok(if review.status == MoveStatus::Unchanged {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        });
    }

    if let Command::TrackAdd { app_id, state_dir } = &cli.command {
        let report = track_add(state_dir, cli.steam_root.as_deref(), *app_id)?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            tracking_text(&report);
        }
        return Ok(ExitCode::SUCCESS);
    }
    if let Command::TrackList { state_dir } = &cli.command {
        if cli.steam_root.is_some() {
            return Err(
                "track-list does not accept --steam-root; it lists the selected state directory"
                    .into(),
            );
        }
        let reports = track_list(state_dir)?;
        if matches!(cli.format, Format::Json) {
            json(&reports)?;
        } else {
            for report in &reports {
                tracking_text(report);
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    if let Command::TrackReview {
        tracking_id,
        state_dir,
    } = &cli.command
    {
        let report = track_review(state_dir, tracking_id, cli.steam_root.as_deref())?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            tracking_text(&report.tracking);
            move_review_text(&report.review);
        }
        return Ok(if report.review.status == MoveStatus::Unchanged {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        });
    }
    if let Command::TrackRebind {
        tracking_id,
        state_dir,
        expect_revision,
        expect_library,
        acknowledged_offline,
        confirm,
    } = &cli.command
    {
        if !confirm {
            return Err(
                "track-rebind requires --confirm; only the observation record will be advanced"
                    .into(),
            );
        }
        let report = track_rebind_with_offline_ack(
            state_dir,
            tracking_id,
            *expect_revision,
            expect_library,
            cli.steam_root.as_deref(),
            acknowledged_offline,
        )?;
        if matches!(cli.format, Format::Json) {
            json(&report)?;
        } else {
            tracking_text(&report);
        }
        return Ok(ExitCode::SUCCESS);
    }

    let inventory = scan(cli.steam_root.as_deref())?;
    let doctor = matches!(&cli.command, Command::Doctor);
    if matches!(cli.format, Format::Text)
        || !matches!(&cli.command, Command::Scan | Command::Doctor)
    {
        for warning in &inventory.warnings {
            eprintln!("Warning: {warning}");
        }
    }
    match cli.command {
        Command::RuntimeCheck
        | Command::SteamShutdown { .. }
        | Command::TrackAdd { .. }
        | Command::TrackList { .. }
        | Command::TrackReview { .. }
        | Command::TrackRebind { .. }
        | Command::MoveSnapshot { .. }
        | Command::MoveReview { .. }
        | Command::LaunchFixture { .. }
        | Command::LaunchCommitFixture { .. }
        | Command::LaunchCommitInspect { .. }
        | Command::LaunchPrepareFixture { .. }
        | Command::LaunchPrepareInspect { .. }
        | Command::CopyFixture { .. }
        | Command::TransactionFixture { .. }
        | Command::JournalInspect { .. }
        | Command::JournalReconcile { .. }
        | Command::RecoveryReconcile { .. }
        | Command::SwitchFixture { .. }
        | Command::RollbackFixture { .. } => {
            unreachable!("fixture commands handled before Steam discovery")
        }
        Command::Scan | Command::Doctor => {
            if matches!(cli.format, Format::Json) {
                json(&inventory)?;
            } else {
                scan_text(&inventory, doctor);
            }
        }
        Command::Libraries {
            command: ListCommand::List,
        } => {
            if matches!(cli.format, Format::Json) {
                json(&inventory.libraries)?;
            } else {
                for lib in &inventory.libraries {
                    library_text(lib);
                }
            }
        }
        Command::Games {
            command: ListCommand::List,
        } => {
            if matches!(cli.format, Format::Json) {
                json(&inventory.games)?;
            } else {
                for game in &inventory.games {
                    game_text(game, false);
                }
            }
        }
        Command::Analyze { app_id, library } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            if matches!(cli.format, Format::Json) {
                json(game)?;
            } else {
                game_text(game, true);
            }
        }
        Command::ShaderReport {
            app_id,
            library,
            account,
        } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            let report = shader_report(&inventory, game, account)?;
            if matches!(cli.format, Format::Json) {
                json(&report)?;
            } else {
                shader_text(&report);
            }
        }
        Command::ShaderRuntime {
            app_id,
            pid,
            library,
            account,
        } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            let report = shader_runtime(game, pid, account)?;
            if matches!(cli.format, Format::Json) {
                json(&report)?;
            } else {
                shader_runtime_text(&report);
            }
        }
        Command::ShaderSnapshot {
            app_id,
            library,
            account,
        } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            json(&shader_snapshot(&inventory, game, account)?)?;
        }
        Command::ShaderCompare {
            app_id,
            snapshot,
            library,
            account,
        } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            let report = shader_compare(&inventory, game, account, &snapshot)?;
            if matches!(cli.format, Format::Json) {
                json(&report)?;
            } else {
                shader_compare_text(&report);
            }
        }
        Command::ShaderPlan {
            app_id,
            profile,
            backend,
            nvidia,
            destination,
            reserve_gib,
            library,
            account,
        } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            let plan = shader_plan(
                &inventory,
                game,
                ShaderPlanOptions {
                    profile: profile.into(),
                    backend: backend.into(),
                    nvidia,
                    destination,
                    reserve_gib,
                    account,
                },
            )?;
            if matches!(cli.format, Format::Json) {
                json(&plan)?;
            } else {
                shader_plan_text(&plan);
            }
        }
        Command::LaunchPreview {
            app_id,
            profile,
            backend,
            nvidia,
            destination,
            reserve_gib,
            library,
            account,
        } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            let report = launch_preview(
                &inventory,
                game,
                ShaderPlanOptions {
                    profile: profile.into(),
                    backend: backend.into(),
                    nvidia,
                    destination,
                    reserve_gib,
                    account,
                },
            )?;
            if matches!(cli.format, Format::Json) {
                json(&report)?;
            } else {
                println!(
                    "Launch configuration preview: {} ({}) | {:?}",
                    report.name, report.app_id, report.status
                );
                println!("{}", report.reason);
                println!("Account: {:?}", report.account);
                println!(
                    "Existing quoted launch field: {:?}",
                    report.existing_launch_field
                );
                println!(
                    "Outside-scope bytes unchanged: {}",
                    report.outside_scope_unchanged
                );
                println!(
                    "Source reobserved unchanged: {}",
                    report.source_reobserved_unchanged
                );
                println!(
                    "Observed/proposed config bytes: {:?} / {:?}",
                    report.config_bytes_before, report.config_bytes_after
                );
                for decision in &report.decisions {
                    println!("{}: {}", decision.component, decision.status);
                }
                for assignment in &report.assignments {
                    println!(
                        "Candidate only: {} = {}",
                        assignment.variable,
                        assignment.path.display()
                    );
                }
                for note in &report.notes {
                    println!("- {note}");
                }
                println!("Read-only; no write authorization.");
            }
            if matches!(
                report.status,
                LaunchPreviewStatus::ReviewRequired | LaunchPreviewStatus::ObservationChanged
            ) {
                return Ok(ExitCode::from(2));
            }
        }
        Command::LaunchPreflight {
            app_id,
            profile,
            backend,
            nvidia,
            destination,
            reserve_gib,
            library,
            account,
        } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            let report = launch_preflight(
                game,
                ShaderPlanOptions {
                    profile: profile.into(),
                    backend: backend.into(),
                    nvidia,
                    destination,
                    reserve_gib,
                    account,
                },
            )?;
            if matches!(cli.format, Format::Json) {
                json(&report)?;
            } else {
                println!(
                    "Launch preflight: {} ({}) | {:?}",
                    report.name, report.app_id, report.status
                );
                if let Some(preview) = &report.preview {
                    println!("Patch preview: {:?} | {}", preview.status, preview.reason);
                    for assignment in &preview.assignments {
                        println!(
                            "Candidate only: {} = {}",
                            assignment.variable,
                            assignment.path.display()
                        );
                    }
                }
                println!(
                    "Runtime before: {:?} | {}",
                    report.runtime_before.status, report.runtime_before.detail
                );
                if let Some(after) = &report.runtime_after {
                    println!("Runtime after: {:?} | {}", after.status, after.detail);
                }
                for library in &report.unavailable_libraries {
                    println!("Unavailable library: {}", library.display());
                }
                if let Some(mount) = &report.config_mount {
                    println!(
                        "Configuration storage: {} | {}",
                        mount.source, mount.filesystem
                    );
                }
                println!(
                    "Configuration capacity: {:?} available / {:?} minimum bytes",
                    report.config_available_bytes, report.config_minimum_bytes
                );
                for check in &report.checks {
                    println!(" [{:?}] {}: {}", check.state, check.code, check.detail);
                }
                for note in &report.notes {
                    println!("- {note}");
                }
                println!("Read-only; no write authorization.");
            }
            if !matches!(
                report.status,
                LaunchPreflightStatus::NotApplicable | LaunchPreflightStatus::ObservedChecksPassed
            ) {
                return Ok(ExitCode::from(2));
            }
        }
        Command::LaunchStage {
            app_id,
            state_parent,
            approve_private_backup,
            profile,
            backend,
            nvidia,
            destination,
            reserve_gib,
            library,
            account,
        } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            let options = ShaderPlanOptions {
                profile: profile.into(),
                backend: backend.into(),
                nvidia,
                destination,
                reserve_gib,
                account,
            };
            let report = launch_stage(game, options, &state_parent, approve_private_backup)?;
            if matches!(cli.format, Format::Json) {
                json(&report)?;
            } else {
                launch_stage_text(&report);
            }
            if !matches!(
                report.status,
                LaunchStageStatus::Prepared | LaunchStageStatus::NotApplicable
            ) {
                return Ok(ExitCode::from(2));
            }
        }
        Command::LaunchStageReview {
            app_id,
            workspace,
            profile,
            backend,
            nvidia,
            destination,
            reserve_gib,
            library,
            account,
        } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            let options = ShaderPlanOptions {
                profile: profile.into(),
                backend: backend.into(),
                nvidia,
                destination,
                reserve_gib,
                account,
            };
            let report = launch_stage_review(game, options, &workspace)?;
            if matches!(cli.format, Format::Json) {
                json(&report)?;
            } else {
                launch_stage_text(&report);
            }
            if !matches!(report.status, LaunchStageStatus::PreparedMatchesCurrent) {
                return Ok(ExitCode::from(2));
            }
        }
        Command::LaunchApplyCheck {
            app_id,
            workspace,
            ack_offline_library,
            profile,
            backend,
            nvidia,
            destination,
            reserve_gib,
            library,
            account,
        } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            let report = launch_apply_check(
                game,
                ShaderPlanOptions {
                    profile: profile.into(),
                    backend: backend.into(),
                    nvidia,
                    destination,
                    reserve_gib,
                    account,
                },
                &workspace,
                &ack_offline_library,
            )?;
            if matches!(cli.format, Format::Json) {
                json(&report)?;
            } else {
                launch_gate_text(&report);
            }
            if report.status != LaunchGateStatus::ObservedReady {
                return Ok(ExitCode::from(2));
            }
        }
        Command::Plan {
            app_id,
            profile,
            library,
            destination,
            reserve_gib,
            account,
        } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            let preview = plan(
                &inventory,
                game,
                profile.into(),
                destination,
                reserve_gib,
                account,
            )?;
            if matches!(cli.format, Format::Json) {
                json(&preview)?;
            } else {
                plan_text(&preview);
            }
        }
        Command::Preflight {
            app_id,
            profile,
            library,
            destination,
            reserve_gib,
            account,
        } => {
            let game = select_game(&inventory, app_id, library.as_ref())?;
            let report = preflight(
                &inventory,
                game,
                profile.into(),
                destination,
                reserve_gib,
                account,
            )?;
            if matches!(cli.format, Format::Json) {
                json(&report)?;
            } else {
                preflight_text(&report);
            }
            if matches!(
                report.status,
                PreflightStatus::Blocked | PreflightStatus::RuntimeUnverified
            ) {
                return Ok(ExitCode::from(2));
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::from(1)
        }
    }
}
