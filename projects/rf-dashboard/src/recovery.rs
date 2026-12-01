//! Retry durable archive publication for one explicitly named, stopped session.

mod receipts;
#[cfg(test)]
mod tests;

use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::archive::Archive;
use crate::engine::ActiveVisit;
use crate::evidence::read_json;
use crate::scan::{ScanPlan, first_report};

#[derive(Deserialize)]
struct Session {
    schema_version: u32,
    session_id: u128,
    plan: ScanPlan,
}

/// Re-archive completed evidence and retire its scratch after publication.
/// An unfinished continuous run keeps its source directories even when its
/// completed segment releases were rescued successfully.
pub(crate) fn recover(workspace: &Path, name: &str, archive: &Archive) -> Result<()> {
    ensure!(
        name.strip_prefix("session-")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric())),
        "expected a dashboard session directory name"
    );
    let root = workspace
        .canonicalize()?
        .join("artifacts/rf-dashboard")
        .join(name);
    let metadata = fs::symlink_metadata(&root).context("locate saved dashboard session")?;
    ensure!(
        metadata.is_dir()
            && metadata.permissions().mode() & 0o077 == 0
            && root.canonicalize()? == root,
        "recovery requires a private direct session directory"
    );
    let lock = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(root.join("session.lock"))
        .context("open saved session lock")?;
    ensure!(lock.metadata()?.is_file(), "invalid session lock");
    lock.try_lock()
        .context("session is active or already being recovered")?;
    let pending = fs::symlink_metadata(root.join("archive-pending"))
        .context("session has no pending archive recovery")?;
    ensure!(
        pending.is_file() && pending.len() == 0,
        "invalid pending archive marker"
    );
    let session: Session =
        read_json(&root.join("session.json"), 16 * 1024)?.context("missing session metadata")?;
    ensure!(
        session.schema_version == 1 && session.session_id != 0,
        "unknown session metadata"
    );
    session.plan.validate()?;
    let monitor = root.join("monitor");
    ensure!(
        fs::symlink_metadata(&monitor)
            .context("missing monitor output; inspect saved session")?
            .is_dir(),
        "invalid monitor directory"
    );
    let mut files = Vec::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        if entry.path() == monitor {
            continue;
        }
        ensure!(
            entry.file_type()?.is_file()
                && matches!(
                    entry.file_name().to_str(),
                    Some("session.json" | "session.lock" | "profile.json" | "archive-pending")
                ),
            "unknown session entry preserved at {}",
            entry.path().display()
        );
        files.push(entry.path());
    }
    if session.plan.sweep() {
        recover_visits(&monitor, &session, archive)?;
    } else {
        recover_continuous(&monitor, &session, archive)
            .with_context(|| format!("preserved continuous output at {}", monitor.display()))?;
    }
    for path in files {
        fs::remove_file(path)?;
    }
    fs::remove_dir(&root)?;
    File::open(root.parent().context("missing dashboard parent")?)?.sync_all()?;
    Ok(())
}

fn recover_visits(root: &Path, session: &Session, archive: &Archive) -> Result<()> {
    let mut failed = None;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let result: Result<()> = (|| {
            let name = entry.file_name();
            let n: u64 = name
                .to_str()
                .and_then(|s| s.strip_prefix("visit-"))
                .context("unknown visit name")?
                .parse()?;
            ensure!(
                name.to_str() == Some(&format!("visit-{n:08}"))
                    && n > 0
                    && entry.file_type()?.is_dir(),
                "unknown visit directory"
            );
            let visit = ActiveVisit {
                directory: entry.path(),
                ordinal: n,
                sweep: !session.plan.rolling() || n.is_multiple_of(2),
            };
            if visit.sweep {
                receipts::sweep(
                    &visit.directory,
                    &root.with_file_name("profile.json"),
                    &session.plan,
                )?;
            } else {
                receipts::rolling(&visit.directory, session.plan, false)?;
            }
            archive.store(
                session.session_id,
                &visit,
                &session.plan,
                first_report(session.plan, n)?,
            )?;
            fs::remove_dir_all(&visit.directory)?;
            File::open(root)?.sync_all()?;
            Ok(())
        })();
        if let Err(error) = result {
            failed.get_or_insert_with(|| {
                error.context(format!("preserved visit at {}", entry.path().display()))
            });
        }
    }
    if let Some(error) = failed {
        return Err(error);
    }
    fs::remove_dir(root)?;
    Ok(())
}

fn recover_continuous(output: &Path, session: &Session, archive: &Archive) -> Result<()> {
    let segments = receipts::ordinals(&output.join("segments"))?;
    let mut failed = None;
    for &n in &segments {
        let result = archive.store_rolling_segment(session.session_id, output, n, &session.plan);
        if let Err(error) = result {
            failed.get_or_insert_with(|| error.context(format!("recover segment {n}")));
        }
    }
    if let Some(error) = failed {
        return Err(error);
    }
    receipts::rolling(output, session.plan, true)?;
    fs::remove_dir_all(output)?;
    Ok(())
}
