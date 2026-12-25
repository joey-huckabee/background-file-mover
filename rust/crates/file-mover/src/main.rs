#[cfg(feature = "nfs-qualification")]
mod qualification_signals;
use std::sync::{Arc, atomic::AtomicBool};
/// User-facing commands print readable errors. Internal worker invocations keep
/// their previous stderr bytes, since some workers' stderr is an IPC channel.
fn main() -> std::process::ExitCode {
    let internal = std::env::args()
        .nth(1)
        .is_some_and(|a| a.starts_with("--internal-"));
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) if internal => {
            eprintln!("Error: {e:?}");
            std::process::ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("file-mover: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        return Err("usage: file-mover CONFIG.json | --check-platform".into());
    };
    if path == "--check-config" {
        let config_path = args
            .next()
            .ok_or("usage: file-mover --check-config CONFIG.json")?;
        if args.next().is_some() {
            return Err("usage: file-mover --check-config CONFIG.json".into());
        }
        check_config(&config_path)?;
        println!("Configuration valid (syntax and options only).");
        return Ok(());
    }
    if path == "--internal-admin-account-worker" {
        let action = args
            .next()
            .and_then(|a| file_mover::account_cli::Action::from_flag(&a))
            .ok_or("account action required")?;
        let config_path = args.next().ok_or("configuration path required")?;
        let config = read_config(&config_path)?;
        return file_mover::account_cli::worker(config, action, args.collect());
    }
    if let Some(action) = file_mover::account_cli::Action::from_flag(&path) {
        let config_path = args.next().ok_or("configuration path required")?;
        let config = read_config(&config_path)?;
        return file_mover::account_cli::run(config_path, config, action, args.collect());
    }
    if path == "--inspect-allocations" {
        let config = args.next().ok_or("configuration path required")?;
        let mut after = 0_i64;
        let mut limit = 32_u32;
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--after" => after = args.next().ok_or("allocation cursor required")?.parse()?,
                "--limit" => limit = args.next().ok_or("page limit required")?.parse()?,
                _ => return Err("unexpected allocation inspection argument".into()),
            }
        }
        return file_mover::allocation_recovery::inspect_pending(
            read_config(&config)?,
            after,
            limit,
        );
    }
    if path == "--internal-allocation-worker" {
        if args.next().is_some() {
            return Err("internal worker takes no arguments".into());
        }
        return file_mover::allocation_recovery::worker();
    }
    if path == "--internal-source-space-worker" {
        if args.next().is_some() {
            return Err("internal worker takes no arguments".into());
        }
        return file_mover::source_space::worker();
    }
    if path == "--internal-bootstrap-worker" {
        if args.next().is_some() {
            return Err("internal worker takes no arguments".into());
        }
        return file_mover::bootstrap::worker();
    }
    if path == "--internal-destination-worker" {
        if args.next().is_some() {
            return Err("internal worker takes no arguments".into());
        }
        return file_mover::bootstrap::destination_worker();
    }
    if path == "--internal-enrollment-worker" {
        if args.next().is_some() {
            return Err("internal worker takes no arguments".into());
        }
        return file_mover::enrollment::worker();
    }
    if path == "--internal-payload-worker" {
        if args.next().is_some() {
            return Err("internal worker takes no arguments".into());
        }
        return file_mover::payload::worker();
    }
    if path == "--internal-claim-worker" {
        if args.next().is_some() {
            return Err("internal worker takes no arguments".into());
        }
        return file_mover::claim_worker::worker();
    }
    if path == "--internal-delivery-worker" {
        if args.next().is_some() {
            return Err("internal worker takes no arguments".into());
        }
        return file_mover::delivery_worker::worker();
    }
    if path == "--check-platform" && args.next().is_none() {
        file_mover::tls::check_platform()?;
        let mode = if mover_fs::nfs_qualification_enabled() {
            "nfs-qualification"
        } else {
            "production"
        };
        println!("file-mover 0.1.0 local-claim prototype build={mode}");
        return Ok(());
    }
    if mover_fs::nfs_qualification_enabled() {
        eprintln!("NFS QUALIFICATION BUILD: isolated testing only; not approved for deployment");
    }
    if path == "--reload-tls" || path == "--tls-status" {
        let config_path = args.next().ok_or("configuration path required")?;
        if args.next().is_some() {
            return Err("usage: file-mover --reload-tls|--tls-status CONFIG.json".into());
        }
        let config = read_config(&config_path)?;
        let (reply, ok) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(file_mover::tls_reload_ipc::command(
                config,
                path == "--reload-tls",
            ))?;
        println!("{}", serde_json::to_string(&reply)?);
        if !ok {
            std::process::exit(2);
        }
        return Ok(());
    }
    if path == "--stop" || path == "--status" {
        let config_path = args.next().ok_or("configuration path required")?;
        if args.next().is_some() {
            return Err("usage: file-mover --stop|--status CONFIG.json".into());
        }
        let config = read_config(&config_path)?;
        let (snapshot, success) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(file_mover::control::command(
                &config.state_database,
                path == "--stop",
            ))?;
        println!("{}", serde_json::to_string(&snapshot)?);
        if !success {
            std::process::exit(2);
        }
        return Ok(());
    }
    if path == "--migrate-state" {
        let config_path = args.next().ok_or("configuration path required")?;
        if args.next().as_deref() != Some("--backup-dir") {
            return Err("usage: file-mover --migrate-state CONFIG.json --backup-dir NEW_ABSOLUTE_DIRECTORY [--confirm]".into());
        }
        let output = args
            .next()
            .ok_or("new absolute backup directory required")?;
        let confirm = match args.next().as_deref() {
            None => false,
            Some("--confirm") => true,
            _ => return Err("unexpected migration argument".into()),
        };
        if args.next().is_some() {
            return Err("unexpected migration argument".into());
        }
        let config = read_config(&config_path)?;
        let instance = mover_fs::InstanceGuard::for_database(&config.state_database)?;
        instance.validate_database(&config.state_database)?;
        instance.prepare_workers()?;
        let state = mover_store::StateInspection::open(&config.state_database)?;
        let pairing = mover_fs::validate_inspected_state(&state)?;
        let version = state.summary().schema_version;
        let mut excluded = state.payload_roots()?;
        excluded.extend([
            config.source_root,
            config.destination_root,
            instance.state_directory().into(),
        ]);
        // Preview validates lexical/local placement, without creating output.
        mover_fs::BackupOutput::check_location(&output, &excluded)?;
        if !confirm || version == mover_store::SCHEMA_VERSION {
            println!(
                "{}",
                serde_json::json!({
                    "schema_version": version,
                    "target_schema": mover_store::SCHEMA_VERSION,
                    "conversion_required": version < mover_store::SCHEMA_VERSION,
                    "converted": false,
                    "preview": !confirm,
                    "backup_directory": output,
                    "pairing_state": pairing,
                    "payload_filesystem_inspected": false
                })
            );
            return Ok(());
        }
        let backup = mover_fs::BackupOutput::create(&output, &excluded)?;
        backup.copy(&state)?;
        instance.validate_database(&config.state_database)?;
        let snapshot = backup.database_path();
        let receipt = backup.finish(&state, pairing)?;
        instance.validate_database(&config.state_database)?;
        // Ownership is revalidated at every checkpoint of both steps.
        let checkpoint = |stage: &'static str| -> std::io::Result<()> {
            instance
                .validate_database(&config.state_database)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            mover_fs::qualification_pause(stage)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            #[cfg(feature = "nfs-qualification")]
            if std::env::var("FILE_MOVER_QUALIFICATION_MIGRATION_FAULT")
                .ok()
                .as_deref()
                == Some(stage)
            {
                return Err(std::io::Error::from_raw_os_error(5));
            }
            Ok(())
        };
        let failed = |e: mover_store::StoreError| {
            format!(
                "migration failed ({e}); preserve original state and backup, run guarded --check-state; commit may have completed; never automatically restore"
            )
        };
        let state = if version == 11 {
            state
                .migrate_legacy(&config.state_database, &snapshot, checkpoint)
                .map_err(failed)?;
            mover_store::StateInspection::open(&config.state_database)?
        } else {
            state
        };
        // 12 -> 13 adds the empty admin retry receipt tables and 13 -> 14 the
        // empty problem table; distinct stage names keep every step's
        // fault-injection checkpoints unambiguous.
        let state = if state.summary().schema_version == 12 {
            state
                .upgrade_retry_receipts(&config.state_database, |stage| {
                    checkpoint(match stage {
                        "before_create" => "receipts_before_create",
                        "after_create" => "receipts_after_create",
                        "before_commit" => "receipts_before_commit",
                        _ => "receipts_after_commit",
                    })
                })
                .map_err(failed)?;
            mover_store::StateInspection::open(&config.state_database)?
        } else {
            state
        };
        let state = if state.summary().schema_version == 13 {
            state
                .upgrade_job_problems(&config.state_database, |stage| {
                    checkpoint(match stage {
                        "before_create" => "problems_before_create",
                        "after_create" => "problems_after_create",
                        "before_commit" => "problems_before_commit",
                        _ => "problems_after_commit",
                    })
                })
                .map_err(failed)?;
            mover_store::StateInspection::open(&config.state_database)?
        } else {
            state
        };
        // 14 -> 15 adds the empty admin cancellation table.
        let state = if state.summary().schema_version == 14 {
            state
                .upgrade_cancellations(&config.state_database, |stage| {
                    checkpoint(match stage {
                        "before_create" => "cancellations_before_create",
                        "after_create" => "cancellations_after_create",
                        "before_commit" => "cancellations_before_commit",
                        _ => "cancellations_after_commit",
                    })
                })
                .map_err(failed)?;
            mover_store::StateInspection::open(&config.state_database)?
        } else {
            state
        };
        // 15 -> 16 adds the empty retained-data deletion tables.
        let state = if state.summary().schema_version == 15 {
            state
                .upgrade_deletions(&config.state_database, |stage| {
                    checkpoint(match stage {
                        "before_create" => "deletions_before_create",
                        "after_create" => "deletions_after_create",
                        "before_commit" => "deletions_before_commit",
                        _ => "deletions_after_commit",
                    })
                })
                .map_err(failed)?;
            mover_store::StateInspection::open(&config.state_database)?
        } else {
            state
        };
        // 16 -> 17 adds the empty unfinished destination deletion target table.
        let state = if state.summary().schema_version == 16 {
            state
                .upgrade_destination_deletions(&config.state_database, |stage| {
                    checkpoint(match stage {
                        "before_create" => "destination_deletions_before_create",
                        "after_create" => "destination_deletions_after_create",
                        "before_commit" => "destination_deletions_before_commit",
                        _ => "destination_deletions_after_commit",
                    })
                })
                .map_err(failed)?;
            mover_store::StateInspection::open(&config.state_database)?
        } else {
            state
        };
        // Preserve each guarded additive step and give its faults distinct names.
        let state = if state.summary().schema_version == 17 {
            state
                .upgrade_source_cleanups(&config.state_database, |stage| {
                    checkpoint(match stage {
                        "before_create" => "source_cleanups_before_create",
                        "after_create" => "source_cleanups_after_create",
                        "before_commit" => "source_cleanups_before_commit",
                        _ => "source_cleanups_after_commit",
                    })
                })
                .map_err(failed)?;
            mover_store::StateInspection::open(&config.state_database)?
        } else {
            state
        };
        let state = if state.summary().schema_version == 18 {
            state
                .upgrade_allocations(&config.state_database, |stage| {
                    checkpoint(match stage {
                        "before_create" => "allocations_before_create",
                        "after_create" => "allocations_after_create",
                        "before_commit" => "allocations_before_commit",
                        _ => "allocations_after_commit",
                    })
                })
                .map_err(failed)?;
            mover_store::StateInspection::open(&config.state_database)?
        } else {
            state
        };
        let summary = state
            .upgrade_custody(&config.state_database, |stage| {
                checkpoint(match stage {
                    "before_create" => "custody_before_create",
                    "after_create" => "custody_after_create",
                    "before_commit" => "custody_before_commit",
                    _ => "custody_after_commit",
                })
            })
            .map_err(failed)?;
        let target = mover_store::StateInspection::open(&config.state_database)?;
        if mover_fs::validate_inspected_state(&target)? != pairing {
            return Err("postmigration pairing mismatch; preserve state and inspect".into());
        }
        instance.validate_database(&config.state_database)?;
        println!(
            "{}",
            serde_json::json!({"converted":true,"schema_version":summary.schema_version,"instance_id":summary.instance_id,"retained_jobs":summary.retained_jobs,"backup_directory":output,"backup_receipt":receipt,"payload_filesystem_inspected":false})
        );
        return Ok(());
    }
    if path == "--check-state" || path == "--backup-state" {
        let config_path = args.next().ok_or("configuration path required")?;
        let output = if path == "--backup-state" {
            Some(
                args.next()
                    .ok_or("new absolute backup directory required")?,
            )
        } else {
            None
        };
        if args.next().is_some() {
            return Err("usage: file-mover --check-state CONFIG.json | --backup-state CONFIG.json NEW_DIRECTORY".into());
        }
        let config = read_config(&config_path)?;
        // No bootstrap, source/destination access or workers. Lifetime admission
        // precedes SQLite, and guard destruction follows connection closure.
        let instance = mover_fs::InstanceGuard::for_database(&config.state_database)?;
        instance.validate_database(&config.state_database)?;
        instance.prepare_workers()?;
        let state = mover_store::StateInspection::open(&config.state_database)?;
        let pairing = mover_fs::validate_inspected_state(&state)?;
        instance.validate_database(&config.state_database)?;
        if let Some(output) = output {
            let mut excluded = state.payload_roots()?;
            excluded.extend([
                config.source_root,
                config.destination_root,
                instance.state_directory().into(),
            ]);
            let backup = mover_fs::BackupOutput::create(&output, &excluded)?;
            backup.copy(&state)?;
            instance.validate_database(&config.state_database)?;
            let receipt = backup.finish(&state, pairing)?;
            instance.validate_database(&config.state_database)?;
            println!(
                "{}",
                serde_json::json!({"verified":true,"directory":output,"receipt":receipt})
            );
        } else {
            println!(
                "{}",
                serde_json::json!({"schema_version":state.summary().schema_version,"instance_id":state.summary().instance_id,"retained_jobs":state.summary().retained_jobs,"pairing_state":pairing,"migration_apply_enabled":false,"payload_filesystem_inspected":false})
            );
        }
        return Ok(());
    }
    if path == "--clear-history" {
        let config_path = args.next().ok_or("configuration path required")?;
        let mut confirm = false;
        let mut job_ids = Vec::new();
        for value in args {
            if value == "--confirm" && !confirm {
                confirm = true;
                continue;
            }
            let id: i64 = value
                .parse()
                .map_err(|_| "canonical positive job ID required")?;
            if id <= 0 || id.to_string() != value || job_ids.len() == 256 {
                return Err("1-256 canonical positive job IDs required".into());
            }
            job_ids.push(id);
        }
        if job_ids.is_empty() {
            return Err(
                "usage: file-mover --clear-history CONFIG.json JOB_ID... [--confirm]".into(),
            );
        }
        let config = read_config(&config_path)?;
        // No filesystem worker subprocesses or payload-root access. Admission
        // excludes the daemon and surviving groups before SQLite. Register this
        // process too: its SQLite owner must outlive any early flock closure.
        let instance = mover_fs::InstanceGuard::for_database(&config.state_database)?;
        file_mover::check_state_compatibility(&config, &instance, false)?;
        if confirm {
            let store = mover_store::Store::open_for_history_clear(&config.state_database)?;
            instance.validate_database(&config.state_database)?;
            eprintln!(
                "Clear selected jobs {job_ids:?}: forget history, replay and all file tracking; files stay in place and leave mover management."
            );
            let cleared = store.clear_completed_history(&job_ids)?;
            println!("{}", serde_json::json!({"cleared_count":cleared}));
        } else {
            // Read-only schema/state validation; no fresh database or migration.
            let _store = mover_store::Store::open_read_only(&config.state_database)?;
            println!(
                "{}",
                serde_json::json!({"selected_job_ids":job_ids,"confirmation_required":true,"effect":"Forget history, replay and all file tracking. Files stay in place and leave mover management. Only delivered jobs and jobs whose cancellation completed can be cleared. Rerun with --confirm."})
            );
        }
        return Ok(());
    }
    if path == "--initialize-source" {
        let config_path = args.next().ok_or("configuration path required")?;
        if args.next().is_some() {
            return Err("usage: file-mover --initialize-source CONFIG.json".into());
        }
        let config = read_config(&config_path)?;
        let instance = Arc::new(mover_fs::InstanceGuard::for_database(
            &config.state_database,
        )?);
        file_mover::check_state_compatibility(&config, &instance, true)?;
        let stop = AtomicBool::new(false);
        let mut guard = file_mover::bootstrap::acquire(
            &config.source_root,
            &config.source_binding,
            &stop,
            &instance,
        )?;
        instance.prepare_database(&config.state_database)?;
        let store = mover_store::Store::open(&config.state_database)?;
        file_mover::enrollment::authorize(&config, &store, &mut guard, true, &stop)?;
        println!("Source enrollment active; original database required for restart");
        return Ok(());
    }
    if path == "--transfer-one" {
        let config_path = args.next().ok_or("configuration path required")?;
        let job: i64 = args.next().ok_or("job ID required")?.parse()?;
        if args.next().is_some() {
            return Err("usage: file-mover --transfer-one CONFIG.json JOB_ID".into());
        }
        let config = read_config(&config_path)?;
        let instance = Arc::new(mover_fs::InstanceGuard::for_database(
            &config.state_database,
        )?);
        file_mover::check_state_compatibility(&config, &instance, false)?;
        let mut guard = file_mover::bootstrap::acquire(
            &config.source_root,
            &config.source_binding,
            &AtomicBool::new(false),
            &instance,
        )?;
        instance.prepare_database(&config.state_database)?;
        let store = mover_store::Store::open(&config.state_database)?;
        file_mover::enrollment::authorize(
            &config,
            &store,
            &mut guard,
            false,
            &AtomicBool::new(false),
        )?;
        store.require_destination_bindings()?;
        let result = mover_fs::transfer_one_with_guard(&store, job, &guard)?;
        let committed = store
            .get(job)?
            .ok_or("unknown job")?
            .recording
            .is_committed();
        println!(
            "{}",
            serde_json::json!({"job_id":job.to_string(),"state":"Published","sha256":result.sha256,"size_bytes":result.stage.size,"source_retained":true,"committed":committed})
        );
        return Ok(());
    }
    if args.next().is_some() {
        return Err("one configuration path required".into());
    }
    let config = read_config(&path)?;
    let lifecycle = file_mover::control::Lifecycle::new(
        Arc::new(AtomicBool::new(false)),
        config.shutdown_wait_seconds,
    );
    let notifications = lifecycle.notifications_from_environment();
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        #[cfg(feature = "nfs-qualification")]
        let qualification_receiver = qualification_signals::Receiver::start(lifecycle.clone())?;
        #[cfg(feature = "nfs-qualification")]
        let supervise_terminate = qualification_receiver.is_none();
        #[cfg(not(feature = "nfs-qualification"))]
        let supervise_terminate = true;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                if supervise_terminate {
                    let mut terminate =
                        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
                    let terminate_stop = lifecycle.clone();
                    tokio::spawn(async move {
                        while terminate.recv().await.is_some() {
                            terminate_stop
                                .signal_stop_received(file_mover::control::StopSignal::Terminate);
                        }
                    });
                }
                let signal_stop = lifecycle.clone();
                tokio::spawn(async move {
                    while tokio::signal::ctrl_c().await.is_ok() {
                        signal_stop
                            .signal_stop_received(file_mover::control::StopSignal::Interrupt);
                    }
                });
                file_mover::ingress::serve_configured(config, lifecycle.clone()).await
            })
    })();
    lifecycle.service_finished(result.is_err());
    drop(notifications);
    lifecycle.shutdown_exit();
    result
}

/// Shared bounded read/decode/option validation. Formatting is caller-specific:
/// startup retains its existing errors; preflight never prints input-bearing text.
enum ConfigLoadError {
    Open(std::io::Error),
    Read(std::io::Error),
    TooLarge,
    Decode(serde_json::Error),
    Options(&'static str),
}
impl ConfigLoadError {
    fn into_startup_error(self) -> Box<dyn std::error::Error> {
        match self {
            Self::Open(error) | Self::Read(error) => error.into(),
            Self::TooLarge => "configuration too large".into(),
            Self::Decode(error) => error.into(),
            Self::Options(message) => message.into(),
        }
    }
    fn diagnostic(&self) -> (usize, &str) {
        match self {
            Self::Open(_) => (1, "configuration file could not be opened"),
            Self::Read(_) => (1, "configuration file could not be read"),
            Self::TooLarge => (1, "configuration exceeds 16384 bytes"),
            Self::Options(message) => (1, *message),
            Self::Decode(error) => {
                let message = match error.classify() {
                    serde_json::error::Category::Syntax | serde_json::error::Category::Eof => {
                        "invalid configuration JSON"
                    }
                    serde_json::error::Category::Data => "invalid configuration schema",
                    serde_json::error::Category::Io => "configuration decode failed",
                };
                (error.line().max(1), message)
            }
        }
    }
}
fn load_config(path: &str) -> Result<file_mover::Config, ConfigLoadError> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(ConfigLoadError::Open)?
        .take(16385)
        .read_to_end(&mut bytes)
        .map_err(ConfigLoadError::Read)?;
    if bytes.len() > 16384 {
        return Err(ConfigLoadError::TooLarge);
    }
    let config: file_mover::Config =
        serde_json::from_slice(&bytes).map_err(ConfigLoadError::Decode)?;
    config.validate().map_err(ConfigLoadError::Options)?;
    Ok(config)
}
fn read_config(path: &str) -> Result<file_mover::Config, Box<dyn std::error::Error>> {
    load_config(path).map_err(ConfigLoadError::into_startup_error)
}

/// Config-only: do not construct a runtime, lifecycle, Store, guard or sink here.
/// Serde messages can contain input values; expose location/category, never text.
fn check_config(path: &str) -> Result<(), Box<dyn std::error::Error>> {
    if path.chars().any(char::is_control) {
        return Err("configuration filename contains control characters".into());
    }
    load_config(path).map(|_| ()).map_err(|error| {
        let (line, message) = error.diagnostic();
        format!("{path}:{line}: {message}").into()
    })
}
