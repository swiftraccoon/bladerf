# RF observatory

Record one wideband bladeRF window, select up to four receiver channels, and
compare a fixed-point FPGA model with a floating-point reference. The first
application is mono broadcast-FM reception. The project includes synthesizable
VHDL for the channel bank, explicit hardware-to-host framing, and an integration
patch for each custom transport profile in the pinned bladeRF micro hosted
design.

The normal `capture` command uses the ordinary hosted image. Software reference
outputs and successful HDL simulation do not establish that custom gateware was
fitted, loaded, or tested on a board. Board synthesis and hardware qualification
are separate steps described in the [HDL guide](../hdl/README.md).

## Workflows

- [Plan, capture and measure sweeps](sweeps.md)
- [Replay protocols and investigate activity](replay.md)
- [Record and inspect wideband IQ](wideband.md)
- [APRS and Morse replay](amateur.md)
- [Aircraft and maritime broadcasts](aviation-maritime.md)
- [Weather sensors, TPMS and utility meters](sensors.md)
- [DMR, DECT and Wi-Fi HaLow](digital-radio.md)
- [Broadcast FM and RDS](fm.md)
- [LTE and NR broadcast channels](cellular.md)
- [LoRa packet replay](lora.md)
- [FPGA qualification and capture](fpga-capture.md)

## Processing stages

```mermaid
flowchart LR
    A[20 MSps complex input] --> B[Four tunable NCO mixers]
    B --> C[Three-stage CIC /20]
    C --> D[Four 1 MSps channels]
    D --> E[Host FIR /4]
    E --> F[250 kSps channel IQ]
    F --> G[Mono FM discriminator]
    G --> H[Audio low-pass /5 and deemphasis]
    H --> I[50 kHz PCM WAV]
```

Rust implements capture orchestration, file parsing, reference DSP and HDL
verification. VHDL describes the clocked FPGA datapath and integrates directly
with Nuand's existing VHDL design and Quartus flow. The upstream build system
retains its own languages. This hardware-description scope does not change the
workspace's Rust policy for host software.

## Build and check

Use the pinned workspace toolchain and initialize the upstream source checkouts:

```sh
git submodule update --init --recursive
cargo build --locked --release -p rf-observatory -p bladerf-lab
target/release/rf-observatory doctor
```

The Rust application does not link a native SDR library. Live acquisition
launches the separately built `bladerf-lab` radio adapter, which needs the
[native receive stack](../../../docs/SETUP.md). Saved-IQ processing and fixture
generation require no radio. HDL verification additionally needs **GHDL 6.0.0**
or a separately qualified compatible version. The tested host target is Linux;
process supervision and private file modes use Unix interfaces.

## Outputs and failure behavior

Use a fresh output directory for each operation. Sessions are private (0700),
data/report files are private (0600), the staged CLI is private and executable
(0700), and existing output names are preserved. Derived IQ and WAV files use
`.partial` staging names until each file is complete. Publishing several outputs
is not a transaction: a late filesystem failure can leave some completed files
and some staging files. No success report is published for a failed receive
operation. Relative-analysis spectra are likewise synced and published before
the terminal `analysis.json`, so a failed analysis has no final JSON report.

Acquisition has an explicit deadline and interruption path. It first signals
the native receiver to stop, allows five seconds for cleanup, then kills and
reaps a stalled worker. Fallback cleanup may block in OS process teardown.
The custom capture ignores cancellation while attempting stock restoration.
Raw IQ and logs remain available when subsequent analysis fails. Native IQ is
untimestamped; completed files do not certify absence of dropped RF samples.

Captures, audio, metadata, build logs and generated tool output belong in the
ignored `captures/`, `artifacts/` and `build/` directories. Shared source and
documentation contain reusable configurations and contracts, not lab results.

References: [Nuand hardware](https://www.nuand.com/bladerf-2-0-micro/),
[pinned FPGA build guide](https://github.com/Nuand/bladeRF/blob/fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47/hdl/README.md),
[Altera CIC compensation note](https://docs.altera.com/api/khub/documents/tdrV3ajc~Z3nVeZC46WdHA/content).
