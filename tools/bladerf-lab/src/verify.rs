//! Reproduce the Linux host gate across stable and standalone nightly workspaces.

mod patches;

use std::env;
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

const WIFI: &[&str] = &[
    "libcrafter-ofdm-observability-recovery.patch",
    "libcrafter-ofdm-data-failure-accounting.patch",
    "libcrafter-dsss-barker-equalization.patch",
    "libcrafter-he20-su-signal.patch",
];
const IEEE: &[&str] = &[
    "futuresdr-zigbee-file-worker.patch",
    "futuresdr-zigbee-source-index.patch",
];

fn cargo(directory: &str, args: &[&str]) -> Result<()> {
    eprintln!("({directory}) cargo {}", args.join(" "));
    // Cargo can inherit the parent rustup proxy's toolchain. The worker
    // directories declare a different nightly and must select it themselves.
    let mut command = Command::new("cargo");
    command
        .current_dir(directory)
        .env_remove("RUSTUP_TOOLCHAIN")
        .env(
            "CARGO_INCREMENTAL",
            env::var_os("CARGO_INCREMENTAL").unwrap_or_else(|| "0".into()),
        )
        .args(args);
    if args.first() == Some(&"doc") {
        command.env("RUSTDOCFLAGS", "-D warnings");
    }
    let status = command.status().context("start cargo")?;
    ensure!(
        status.success(),
        "cargo {} returned {status}",
        args.join(" ")
    );
    Ok(())
}

fn workspace(directory: &str) -> Result<()> {
    cargo(directory, &["fmt", "--all", "--", "--check"])?;
    cargo(
        directory,
        &[
            "clippy",
            "--workspace",
            "--locked",
            "--all-features",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    cargo(
        directory,
        &["test", "--workspace", "--locked", "--all-features"],
    )?;
    cargo(
        directory,
        &[
            "doc",
            "--workspace",
            "--locked",
            "--all-features",
            "--no-deps",
        ],
    )?;
    cargo(directory, &["audit", "--deny", "warnings"])
}

fn check_packages() -> Result<()> {
    #[derive(Deserialize)]
    struct Metadata {
        packages: Vec<Package>,
    }

    #[derive(Deserialize)]
    struct Package {
        name: String,
    }

    // Without dependencies, metadata lists only the current workspace members.
    // Separate invocations keep sibling and test-only features out of each build.
    let output = Command::new("cargo")
        .env_remove("RUSTUP_TOOLCHAIN")
        .args(["metadata", "--locked", "--no-deps", "--format-version", "1"])
        .output()
        .context("list Cargo workspace members")?;
    ensure!(
        output.status.success(),
        "cargo metadata returned {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let metadata: Metadata = serde_json::from_slice(&output.stdout)?;
    for package in metadata.packages {
        cargo(".", &["check", "--locked", "-p", &package.name])?;
    }
    Ok(())
}

fn root_workspace(toolchain: Option<&str>) -> Result<()> {
    check_packages()?;
    workspace(".")?;
    if let Some(toolchain) = toolchain {
        cargo(
            ".",
            &[
                &format!("+{toolchain}"),
                "check",
                "--locked",
                "--workspace",
                "--all-features",
                "--all-targets",
            ],
        )?;
    }
    for (package, features) in [
        ("bladerf-lab", None),
        ("bladerf-lab", Some("analysis")),
        ("bladerf-lab", Some("radio")),
        ("wifi-monitor", None),
    ] {
        for command in ["clippy", "test"] {
            let mut args = vec![
                command,
                "--locked",
                "-p",
                package,
                "--all-targets",
                "--no-default-features",
            ];
            if let Some(feature) = features {
                args.extend(["--features", feature]);
            }
            if command == "clippy" {
                args.extend(["--", "-D", "warnings"]);
            }
            cargo(".", &args)?;
        }
    }
    cargo(
        ".",
        &["run", "--locked", "-p", "bladerf-docs", "--", "check"],
    )?;
    cargo(
        ".",
        &[
            "run",
            "--locked",
            "-p",
            "bladerf-docs",
            "--",
            "render",
            "--check",
        ],
    )
}

fn handbook() -> Result<()> {
    let status = Command::new("sphinx-build")
        .args([
            "-C",
            "-b",
            "html",
            "-n",
            "-W",
            "--keep-going",
            "-D",
            "extensions=myst_parser",
            "-D",
            "html_theme=furo",
            "-D",
            "project=bladeRF micro xA9 handbook",
            "-D",
            "html_title=bladeRF micro xA9",
            "-D",
            "html_show_copyright=0",
            "-D",
            "author=",
            "-D",
            "copyright=",
            "-D",
            "language=en",
            "docs/handbook",
            "build/documentation-preview/html",
        ])
        .status()
        .context("start sphinx-build from the handbook environment")?;
    ensure!(status.success(), "handbook verification returned {status}");
    Ok(())
}

pub(crate) fn run(toolchain: Option<&str>) -> Result<()> {
    fs::create_dir_all("build")?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open("build/verify.lock")?;
    lock.try_lock()
        .context("another verification run owns build/verify.lock")?;
    patches::with_series(Path::new("."), "repos/libcrafter", WIFI, || {
        root_workspace(toolchain)
    })?;
    patches::with_series(Path::new("."), "repos/FutureSDR", IEEE, || {
        workspace("projects/ieee802154-monitor/futuresdr-worker")
    })?;
    patches::with_series(
        Path::new("."),
        "repos/FutureSDR",
        &["futuresdr-lora-file-replay.patch"],
        || workspace("tools/bladerf-lora-worker"),
    )?;
    handbook()
}
