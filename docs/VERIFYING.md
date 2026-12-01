# Verify a Linux checkout

From the repository root, initialize the pinned submodules and install the
[native build prerequisites](RUST-TOOLCHAIN.md). The host gate uses Git,
rustup, the root stable and worker nightly toolchains, their rustfmt and
Clippy components, a C linker, libpcap, SoapySDR and Cairo development
files with PNG support. The [workflow](../.github/workflows/host.yml) lists packages for Ubuntu.

Install the lockfile scanner and the [pinned handbook environment](BUILDING.md).
Activate that Python environment so `sphinx-build` is on your PATH.

```sh
cargo install --locked cargo-audit --version 0.22.2
cargo verify
```

The gate runs formatting, strict Clippy, tests, warnings-denied Rustdoc and
Cargo Audit for the root, IEEE and LoRa workspaces. It compiles each root
package independently with its default features to catch missing dependencies
that workspace feature unification can conceal. It lints and tests each
individual lab-tool feature, the lab tool with defaults disabled and the
Wi-Fi build without `decode`. It also checks the catalog, generated-reference
drift and the strict HTML handbook.
Ordinary tests skip explicitly marked hardware and native-fixture cases.
Cargo Audit rejects known vulnerabilities and advisory warnings, including
unmaintained, unsound and yanked releases.
Registry downloads and the advisory refresh may need network access.

The matrix defaults child Cargo builds to `CARGO_INCREMENTAL=0` to avoid
retaining an incremental cache per feature and toolchain combination. An
explicit `CARGO_INCREMENTAL` value takes precedence. Ordinary package
builds continue to use their configured Cargo profile.

To test the same root sources against another installed compiler, run
`cargo verify --check-toolchain stable`. CI refreshes stable and runs that
additional all-target compile on top of the pinned matrix.

The gate prepares each required set of upstream patches from the recorded
submodule revision. Fully prepared sets are reused. Incompatible edits to
affected lines stop the run before that set is applied. On ordinary success
or failure the gate reverses only the changes it applied. A forced process
termination may leave the current set applied. Inspect `git status` in the
submodule and use its [patch guide](../patches/README.md) to restore the
set when needed. Concurrent verification commands share an exclusive lock.
