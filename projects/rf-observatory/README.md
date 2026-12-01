# RF observatory

Record and survey wideband bladeRF IQ, sweep frequency ranges, run a four-channel
FM reference receiver, and verify the FPGA channel bank and framed transports.

## Quick start

[Initialize the workspace submodules](../../repos/README.md), then build the host
tools and inspect the available decoders from the repository root.

```sh
cargo build --locked --release -p rf-observatory
target/release/rf-observatory doctor
target/release/rf-observatory identify iq --help
```

For live capture, also build [bladerf-lab](../../tools/bladerf-lab/README.md)
with the [native receive stack](../../docs/SETUP.md).

For archived sweeps, use `identify sweep` or `identify series`. For Rust
callers, `cargo doc --open --no-deps -p rf-observatory` opens the API examples.

## Guides

- [Plan and capture a frequency sweep](docs/sweeps.md#sweep-a-frequency-range)
- [Find activity and save IQ clips from a sweep](docs/replay.md#triage-a-saved-sweep)
- [Wideband capture and spectrum analysis](docs/wideband.md#record-and-inspect-a-wideband-window)
- [APRS packet-radio replay](docs/amateur.md#decode-aprs-packet-radio)
- [Sensor identification from saved IQ](docs/sensors.md#identify-433-mhz-ook-sensors)
- [LoRa preamble probing and packet decoding](docs/lora.md#probe-a-lora-channel)
- [FM reference receiver](docs/fm.md#select-several-fm-stations)
- [Profile-1 and Profile-2 transport workflows](docs/fpga-capture.md#custom-fpga-transport)
- [FPGA contract, build and verification](hdl/README.md)
