# Bluetooth monitor

Receive Bluetooth traffic with a bladeRF, retain the decoder's packet candidates,
and inspect advertising data with an independent Rust CRC check. The project
provides bounded capture sessions, Wireshark-compatible files and JSON records.
It operates passively; observing a scan request or connection request does not
require this receiver to send one.

## Workflows

- [Capture and replay Bluetooth IQ](capture.md)
- [Bluetooth observations and decoder scope](observations.md)

## Build the native engines

The Rust project uses the workspace [toolchain](../../../rust-toolchain.toml).
Initialize the upstream checkouts first:

```sh
git submodule update --init --recursive
```

Blue Dragon uses libbladeRF and `protoc`. From the repository root, prepare
a fresh source directory from the pinned revision, apply the patches in order,
and build the bladeRF backend. The source stays alongside its release build.

```bash
(
  set -e -o pipefail
  source_dir="$PWD/build/blue-dragon/source"
  mkdir -p build/blue-dragon
  mkdir "$source_dir"
  revision=$(git rev-parse HEAD:repos/blue-dragon)
  git -C repos/blue-dragon archive "$revision" | tar -x -C "$source_dir"
  export GIT_CEILING_DIRECTORIES="$PWD/build/blue-dragon"
  for patch in bladerf-rx-setup sc16q11-file-source pfb-wrap \
      pfb-eight-tap coded-scan-frequency coded-scan-multiple \
      coded-scan-known-address coded-scan-context coded-scan-trellis \
      coded-scan-omit-iq coded-scan-termination coded-complete-window \
      coded-scan-soft-preamble coded-scan-s2-metrics coded-scan-omit-squelch-iq \
      coded-scan-narrow-fallback coded-scan-phase-fallback le1m-advertising-crc
  do
    git -C "$source_dir" apply "$PWD/patches/blue-dragon-$patch.patch"
  done
  cp config/blue-dragon.Cargo.lock "$source_dir/Cargo.lock"
  cargo build --release --locked --manifest-path "$source_dir/Cargo.toml" \
    -p blue-dragon --no-default-features --features bladerf --target-dir build/blue-dragon --jobs 2
)
```

The monitor checks both required patches in `build/blue-dragon/source`.
If that directory is absent it checks `repos/blue-dragon`, supporting
existing builds made in the submodule. Both paths are relative to the selected
`--workspace`. The global `--decoder PATH` option selects the executable
independently of the source check.

The PFB patches streamline coefficient wrapping and the eight-tap AVX2 path.
The LE 1M patch prefers a complete, CRC-valid advertising packet when burst
padding would favor a shifted header under the length heuristic.
The optional [AGC cutoff patch](../../../patches/blue-dragon-agc-gain-cutoff.patch)
moves the squelch threshold comparison into gain units. Use it on runtimes
where the rounded `f32` RSSI is monotone over the AGC gain clamp. Apply it
to the prepared source with the same Git ceiling before building.

The separate lockfile pins dependencies of the upstream workspace. If the native
linker cannot find libbladeRF in a nonstandard library directory, supply its
directory through `RUSTFLAGS`, for example `RUSTFLAGS='-L native=/usr/local/lib64'`
before the build command when that directory contains the installed library.

The executable is `build/blue-dragon/release/blue-dragon`. Select it with
`--engine blue-dragon` when using the capture command, or use the default.
Check the executable and required source patch without opening a radio:

```sh
cargo run --locked -p bluetooth-monitor --release -- doctor --engine blue-dragon
```

The optional ICE9 engine needs libbladeRF, liquid-dsp, FFTW's float library,
C/C++ build tools and `xxd`. Apply the receive-path compatibility patch and build
its CPU backend:

```sh
git -C repos/ice9-bluetooth-sniffer apply ../../patches/ice9-bluetooth-bladerf-rx-bias.patch
cmake -S repos/ice9-bluetooth-sniffer -B build/ice9-bluetooth -DCMAKE_BUILD_TYPE=Release -DUSE_VKFFT=OFF
cmake --build build/ice9-bluetooth --target ice9-bluetooth --parallel 2
```

The executable is `build/ice9-bluetooth/ice9-bluetooth`. The two receive-path
patches explicitly disable the selected receive path's bias tee. The SC16_Q11
patch is file-only. `doctor` checks the decoder path and receive-setup patch.
For Blue Dragon it also checks the SC16_Q11 file-reader changes, which remain
intact across the Coded scan patch series. Build the decoder with the pinned
recipe to establish its provenance.

Both upstream projects retain their own licenses and source conventions. See the
repository
[setup guide](../../../docs/SETUP.md) and [contribution guide](../../../CONTRIBUTING.md)
for native prerequisites and project standards.
