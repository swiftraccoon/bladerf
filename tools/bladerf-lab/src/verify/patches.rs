//! Apply the published patch series as a single reversible change.
//!
//! An alternate index composes overlapping patches without editing the user's
//! index. Already-prepared sources and unrelated local edits are preserved.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use anyhow::{Context, Result, bail, ensure};
use tempfile::tempdir;

fn checked(command: &mut Command) -> Result<Output> {
    let output = command
        .output()
        .with_context(|| format!("start {command:?}"))?;
    ensure!(
        output.status.success(),
        "{command:?} returned {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output)
}

pub(super) fn with_series(
    root: &Path,
    source: &str,
    names: &[&str],
    verify: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let directory = root.join(source);
    let git = || {
        let mut command = Command::new("git");
        command.current_dir(&directory);
        command
    };
    let recorded = checked(
        Command::new("git")
            .current_dir(root)
            .args(["rev-parse", &format!(":{source}")]),
    )?;
    let actual = checked(git().args(["rev-parse", "HEAD"]))?;
    ensure!(
        recorded.stdout == actual.stdout,
        "{source} differs from its recorded submodule revision"
    );

    let scratch = tempdir().context("create alternate patch index directory")?;
    let index = scratch.path().join("index");
    let indexed = || {
        let mut command = git();
        command.env("GIT_INDEX_FILE", &index);
        command
    };
    checked(indexed().args(["read-tree", "HEAD"]))?;
    for name in names {
        let path = root.join("patches").join(name).canonicalize()?;
        checked(indexed().args(["apply", "--cached"]).arg(path))?;
    }
    let patch = scratch.path().join("series.patch");
    fs::write(
        &patch,
        checked(indexed().args(["diff", "--cached", "--binary", "--no-ext-diff", "HEAD"]))?.stdout,
    )?;
    let is_prepared = git()
        .args(["apply", "--reverse", "--check"])
        .arg(&patch)
        .output()?
        .status
        .success();
    if is_prepared {
        return verify();
    }

    // Git checks the whole patch before installing it. A partial or otherwise
    // incompatible edit fails without applying any hunk.
    checked(git().arg("apply").arg(&patch)).with_context(|| format!("prepare {source}"))?;
    let result = verify();
    if let Err(error) = checked(git().args(["apply", "--reverse"]).arg(&patch)) {
        // Keep the exact patch if a concurrent edit prevented restoration.
        let recovery = scratch.keep();
        bail!(
            "restore {source} from {}: {error:#}; verification result: {result:?}",
            recovery.display()
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_gate_restores_its_patch_and_preserves_external_edits() -> Result<()> {
        let fixture = tempdir()?;
        let root = fixture.path();
        let source = root.join("dep");
        let patches = root.join("patches");
        fs::create_dir(&source)?;
        fs::create_dir(&patches)?;
        let git =
            |dir: &Path, args: &[&str]| checked(Command::new("git").current_dir(dir).args(args));
        git(root, &["init", "-q"])?;
        git(&source, &["init", "-q"])?;
        let file = source.join("input");
        fs::write(&file, "base\n")?;
        git(&source, &["add", "input"])?;
        git(
            &source,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "fixture",
            ],
        )?;
        let id = String::from_utf8(git(&source, &["rev-parse", "HEAD"])?.stdout)?;
        git(
            root,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{},dep", id.trim()),
            ],
        )?;
        fs::write(
            patches.join("series.patch"),
            "diff --git a/input b/input\n--- a/input\n+++ b/input\n@@ -1 +1 @@\n-base\n+patched\n",
        )?;
        let names = &["series.patch"];
        let unrelated = source.join("personal");
        fs::write(&unrelated, "preserve")?;
        let result = with_series(root, "dep", names, || {
            assert_eq!(fs::read_to_string(&file)?, "patched\n");
            bail!("fixture gate failure")
        });
        assert_eq!(result.unwrap_err().to_string(), "fixture gate failure");
        assert_eq!(fs::read_to_string(&file)?, "base\n");
        fs::write(&file, "patched\n")?;
        with_series(root, "dep", names, || Ok(()))?;
        assert_eq!(fs::read_to_string(&file)?, "patched\n");
        fs::write(&file, "personal change\n")?;
        assert!(with_series(root, "dep", names, || panic!("incompatible source ran")).is_err());
        assert_eq!(fs::read_to_string(file)?, "personal change\n");
        assert_eq!(fs::read_to_string(unrelated)?, "preserve");
        Ok(())
    }
}
