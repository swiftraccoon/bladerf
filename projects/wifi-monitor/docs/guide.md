# Wi-Fi monitor

Capture Wi-Fi with a bladeRF, preserve the source IQ, and inspect recovered
802.11 frames with an independent Rust FCS check. The default workflow records
a short interval before decoding it, supporting legacy OFDM, DSSS/CCK and
single-stream HT20 without assuming that software keeps up with continuous
20 MSps input. An optional FutureSDR engine receives legacy OFDM live.

Both paths use the normal hosted FPGA and receive only. Select a receive
connector explicitly and use an RF path suitable for the requested band.

## Workflows

- [Wi-Fi capture and monitoring](monitoring.md)
- [Wi-Fi reports and decoder coverage](evidence.md)
- [Wi-Fi IQ replay](replay.md)

## Build and check

Run commands from the workspace root. Initialize the pinned source dependencies:

```sh
git submodule update --init --recursive
git -C repos/libcrafter apply ../../patches/libcrafter-ofdm-observability-recovery.patch
git -C repos/libcrafter apply ../../patches/libcrafter-ofdm-data-failure-accounting.patch
git -C repos/libcrafter apply ../../patches/libcrafter-dsss-barker-equalization.patch
git -C repos/libcrafter apply ../../patches/libcrafter-he20-su-signal.patch
```

The endpoint patch applies to the fetchable `f9ef000b` (`v0.3.5`) submodule
base and reproduces the qualified endpoint `f4266c51`. The accounting check
verifies the decoder API after the HE signal patch updates the OFDM receiver.
The other reverse checks cover the full Barker and HE patches.

```sh
git -C repos/libcrafter apply --reverse --check --include=crafter/src/radio/wifi/decoder.rs \
  ../../patches/libcrafter-ofdm-data-failure-accounting.patch
git -C repos/libcrafter apply --reverse --check \
  ../../patches/libcrafter-dsss-barker-equalization.patch
git -C repos/libcrafter apply --reverse --check \
  ../../patches/libcrafter-he20-su-signal.patch
```

The combined endpoint patch preserves the original linear checkpoints
`261c4b44`, `5f2167e4`, `17fe56c9` and `f4266c51`; it deliberately excludes the
later experimental MCS7 shadow branches.
The narrow [DATA-failure accounting patch][crafter-data-failure-patch] applies
after that endpoint and adds the closed legacy, HT-BCC and HT-LDPC terminal
failure partition.

The current host target is Linux; orchestration uses Unix process signals.
The default project uses the workspace's stable
[Rust toolchain](../../../rust-toolchain.toml). Native capture requires libbladeRF,
SoapySDR and the SoapyBladeRF plugin; the upstream `crafter` dependency also
requires the platform's libpcap development/link library. Follow the
[native setup guide](../../../docs/SETUP.md) for the receive stack. On Fedora,
install the additional Wi-Fi decoder link dependency with:

```sh
sudo dnf install libpcap-devel
```

Then build:

```sh
cargo build --locked --release -p wifi-monitor -p bladerf-lab
target/release/wifi-monitor doctor
target/release/wifi-monitor capture --help
```

The default `decode` Cargo feature selects `crafter` from the patched
[source submodule][crafter] through a repository-relative path, with resolution
recorded in the root lockfile. The tracked [endpoint patch][crafter-patch]
exposes closed OFDM rejection and acquisition accounting and retains bounded
lower-priority reference-relaxed hypotheses. A build with
`--no-default-features` omits IQ decoding and its libpcap dependency while
retaining PCAP inspection, inventory and live-engine orchestration. Capture,
survey and watch need the `decode` feature when using the default `crafter`
engine.

`doctor` checks receiver availability and any required source patch. It does not
open the radio, attest how an arbitrary binary was built, or establish reception,
sample continuity or decoding performance.
The optional live engine has an additional build step below.

## Build the optional live engine

FutureSDR's pinned WLAN example requires nightly. Its
[separate toolchain selection](../../../config/wifi-decoder-toolchain.toml),
[dependency lock](../../../config/wifi-decoder.Cargo.lock) and
[receive patch](../../../patches/futuresdr-wlan-passive-rx.patch) keep that requirement
outside the stable workspace.

Install the selected toolchain, apply the patch once, and build only the receiver:

```sh
rustup toolchain install nightly-2026-10-27 --profile minimal
git -C repos/FutureSDR apply ../../patches/futuresdr-wlan-passive-rx.patch
cp config/wifi-decoder.Cargo.lock repos/FutureSDR/examples/wlan/Cargo.lock
cargo +nightly-2026-10-27 build --locked --manifest-path repos/FutureSDR/examples/wlan/Cargo.toml --release --bin rx --no-default-features --features soapy --target-dir build/futuresdr --jobs 2
target/release/wifi-monitor doctor --engine futuresdr
```

Check whether the patch is already applied before applying it again:

```sh
git -C repos/FutureSDR apply --reverse --check ../../patches/futuresdr-wlan-passive-rx.patch
```

The executable is `build/futuresdr/release/rx`. It uses the installed SoapySDR
library and bladeRF plugin. The patch retains the received FCS, fixes the
20 MSps receive profile, selects the requested receive connector and disables
loopback and its bias tee on the same device handle. The wrapper collects its
localhost UDP frames into PCAP and runs independent inspection.

Select this engine explicitly:

```sh
target/release/wifi-monitor capture --engine futuresdr --channel 1 --band 2g --antenna rx1 --gain 40 --duration 15 --output captures/wifi-live
```

Both upstream dependencies retain their own licenses and source conventions.
Builds and source checks establish software readiness; the selected receive
path still needs RF validation for the intended experiment.

[crafter]: https://github.com/pellegre/libcrafter/tree/f9ef000bc402eebc676f6b4708395aa8ac169450
[crafter-patch]: ../../../patches/libcrafter-ofdm-observability-recovery.patch
[crafter-data-failure-patch]: ../../../patches/libcrafter-ofdm-data-failure-accounting.patch
