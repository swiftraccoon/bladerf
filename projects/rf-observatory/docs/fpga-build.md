# Build and verify the FPGA image

## Quartus baseline and custom image build

Use **Quartus Prime Lite 23.1.1 for Linux**, with **Cyclone V device support**
and the matching **Nios II Embedded Design Suite**, as recommended by the
[pinned Nuand FPGA development wiki](../../../repos/bladeRF-wiki/FPGA-Development.mediawiki).
The [pinned source's original HDL guide](https://github.com/Nuand/bladeRF/blob/fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47/hdl/README.md#required-software)
specified **20.1.1**; this workflow selects 23.1.1 and first reproduces the
unmodified pinned design. Select the free Nios II/e `tiny` configuration below.
Native host-build prerequisites are described in the [setup guide](../../../docs/SETUP.md).

Verify that the Platform Designer catalog can generate **`altera_nios2_gen2`**
before starting a fresh source build. Altera's
[Nios II preservation procedure (AN 1009, section 3)](https://docs.altera.com/r/docs/839394/current/an-1009-preserving-nios-ii-processor-ip-for-quartus-prime-version-24.1-and-newer/preserving-nios-ii-processor-ip-in-quartus-prime-standard-edition-version-24.1std-or-newer?contentId=HEj64Ii9GIhuvwmVVE_oEQ)
describes reusing previously generated IP with Quartus Standard 24.1std and
newer. Use `doctor` to check executable availability and inspect the IP catalog
separately.

First prepare an unmodified source clone and generate/build its host-side
dependencies. Run this block from the workspace root, using a fresh destination:

```sh
export RF_OBSERVATORY_ROOT="$PWD"
export RF_STOCK_SOURCE="$RF_OBSERVATORY_ROOT/build/rf-observatory/stock-source"
mkdir -p "$RF_OBSERVATORY_ROOT/build/rf-observatory"
git clone --no-hardlinks "$RF_OBSERVATORY_ROOT/repos/bladeRF" "$RF_STOCK_SOURCE"
git -C "$RF_STOCK_SOURCE" checkout --detach fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47
git -C "$RF_STOCK_SOURCE" submodule update --init --recursive
cmake -S "$RF_STOCK_SOURCE/host" -B "$RF_STOCK_SOURCE/host/build"
cmake --build "$RF_STOCK_SOURCE/host/build" --parallel 2
```

Set the installed SDK root, then enter its Nios II command shell. The example
path is a placeholder for the directory containing `quartus/` and `nios2eds/`:

```sh
export RF_QUARTUS_INSTALL=/path/to/intelFPGA_lite/23.1std
export PATH="$RF_QUARTUS_INSTALL/quartus/bin:$RF_QUARTUS_INSTALL/quartus/sopc_builder/bin:$PATH"
"$RF_QUARTUS_INSTALL/nios2eds/nios2_command_shell.sh"
```

In that shell, verify the selected compiler and tools, then build the stock A9
image before applying any custom logic:

```sh
quartus_sh --version
command -v qsys-script qsys-generate nios2-bsp-create-settings
cd "$RF_STOCK_SOURCE/hdl/quartus"
./build_bladerf.sh -b bladeRF-micro -s A9 -r hosted -n tiny -l full -S 1 -D
```

On Linux, a `NativeTcl` or ICU loader failure during BSP generation can require
the SDK's `quartus/linux64` libraries. Scope that library path to
`nios2-bsp-create-settings` and BSP compilation; retain the upstream
[BSP arguments](https://github.com/Nuand/bladeRF/blob/fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47/hdl/quartus/build_bladerf.sh#L445-L473).
Then resume the wrapper with the normal host environment and its existing
generated BSP settings. Exporting the vendor directory globally can break host
CMake through an older C++ runtime; putting system libraries first can instead
select an incompatible Tcl runtime. Check the actual BSP output and subsequent
build stages, including the RAM initialization files, before accepting success.

The stock source, submodule revisions and generated output remain isolated from
`repos/bladeRF`. The fixed work output is under
`hdl/quartus/work/bladerf-micro-A9-hosted/output_files/` in that clone, with
`hosted.rbf` and the synthesis, fitter and timing reports. Nuand's script also
creates a timestamped output bundle. Review resource utilization, setup/hold
slack, clocks and unconstrained paths; successful assembly alone does not
establish acceptable timing. Retain this stock build as the baseline.

Prepare a second fresh clone for the channel bank. These commands run inside
the same Nios II shell, retaining the exported workspace variable:

```sh
export RF_CUSTOM_SOURCE="$RF_OBSERVATORY_ROOT/build/rf-observatory/channel-bank-source"
git clone --no-hardlinks "$RF_OBSERVATORY_ROOT/repos/bladeRF" "$RF_CUSTOM_SOURCE"
git -C "$RF_CUSTOM_SOURCE" checkout --detach fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47
git -C "$RF_CUSTOM_SOURCE" submodule update --init --recursive
git -C "$RF_CUSTOM_SOURCE" apply --check "$RF_OBSERVATORY_ROOT/patches/bladerf-rf-observatory-channel-bank.patch"
git -C "$RF_CUSTOM_SOURCE" apply "$RF_OBSERVATORY_ROOT/patches/bladerf-rf-observatory-channel-bank.patch"
mkdir -p "$RF_CUSTOM_SOURCE/hdl/fpga/ip/nuand/rf_observatory"
cp "$RF_OBSERVATORY_ROOT/projects/rf-observatory/hdl/rf_observatory_p.vhd" "$RF_CUSTOM_SOURCE/hdl/fpga/ip/nuand/rf_observatory/"
cp "$RF_OBSERVATORY_ROOT/projects/rf-observatory/hdl/rf_channel_bank.vhd" "$RF_CUSTOM_SOURCE/hdl/fpga/ip/nuand/rf_observatory/"
cp "$RF_OBSERVATORY_ROOT/projects/rf-observatory/hdl/rf_channel_framer.vhd" "$RF_CUSTOM_SOURCE/hdl/fpga/ip/nuand/rf_observatory/"
cmake -S "$RF_CUSTOM_SOURCE/host" -B "$RF_CUSTOM_SOURCE/host/build"
cmake --build "$RF_CUSTOM_SOURCE/host/build" --parallel 2
cd "$RF_CUSTOM_SOURCE/hdl/quartus"
./build_bladerf.sh -b bladeRF-micro -s A9 -r hosted -n tiny -l full -S 1 -D
```

The custom image is this second clone's
`hdl/quartus/work/bladerf-micro-A9-hosted/output_files/hosted.rbf`. Keep its
location distinct from the stock image, review its fitted timing and preserve
the compiler version, source/patch/module hashes and reports. The seed and
date-omission options help specify the build inputs; they do not promise
identical bitstreams across toolchain changes.

For the guarded host wrapper, package the renamed RBF with a sibling schema-1
manifest only after fitter and TimeQuest review. The project guide's
[manifest contract](fpga-capture.md#guarded-profile-1-ram-capture) lists the required
compiler, seed, source hashes, complete timing results and artifact identity.
Keep that package and its supporting reports in private build storage.

These commands describe the board build path. The portable RTL verification
does not replace a successful Quartus fit or a loaded-image test. The custom
image's hardware clocking, native transport and receive performance remain
unqualified until those checks are performed.

## Dedicated native framed-word capture

The project guide's guarded `capture-fpga` command automates this procedure for
the fixed profile-1 contract, including input hashes, bounded capture, complete
frame validation and immediate stock restoration. This section remains the
lower-level operational and recovery reference. Use it when qualifying a new
image or diagnosing a wrapper failure; preserve the same fresh-file, RAM-only,
single-RX and restoration requirements.

Use the pinned `bladeRF-cli` with plain **16-bit binary** RX capture on a
little-endian host. This preserves transport-header words outside the Q11
component range: the pinned
[`sc16q11_sample_fixup` and binary writer](https://github.com/Nuand/bladeRF/blob/fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47/host/utilities/bladeRF-cli/src/cmd/rx.c#L39-L95)
perform endian conversion and write `int16_t` components; their former Q11
masking code is commented out. The plain
[`BLADERF_FORMAT_SC16_Q11` receive path](https://github.com/Nuand/bladeRF/blob/fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47/host/libraries/libbladeRF/src/streaming/sync.c#L645-L673)
copies bytes without the separate packed-format unpacking. On a big-endian
host the CLI writes host-order words, which must be converted before using the
little-endian decoder.

After a successful custom build and timing review, create a fresh private
capture directory from the workspace root. Load the explicit custom image
path for this session; the following is a hardware-use procedure, not evidence
that the image has already passed a board test:

```sh
cd "$RF_OBSERVATORY_ROOT"
mkdir -p captures
mkdir -m 700 captures/fpga-profile1-session
"$RF_STOCK_SOURCE/host/build/output/bladeRF-cli" -i -l "$RF_CUSTOM_SOURCE/hdl/quartus/work/bladerf-micro-A9-hosted/output_files/hosted.rbf"
```

On Linux, `A memory allocation error occurred` during image loading can mean
the shared usbfs buffer quota is too small. The loader sends the complete image
in [one bulk transfer](https://github.com/Nuand/bladeRF/blob/fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47/host/libraries/libbladeRF/src/backend/usb/usb.c#L411-L448).
Check the current ceiling and, if needed, increase it for the current boot:

```sh
cat /sys/module/usbcore/parameters/usbfs_memory_mb
printf '64\n' | sudo tee /sys/module/usbcore/parameters/usbfs_memory_mb
```

This changes the allocation ceiling rather than reserving that much RAM; see
the [kernel parameter documentation](https://www.kernel.org/doc/html/latest/admin-guide/kernel-parameters.html).
The loader begins FPGA programming before the transfer, so a failed load can
leave the FPGA unconfigured. Resolve the transfer error and reload a known-good
stock image before retrying the custom session.

At the bladeRF CLI prompt, the following example selects **RX1** and a 98 MHz
RF center. Read back the actual physical settings before starting:

```text
set bitmode 16
set rx_mux BASEBAND
set loopback none
set biastee rx1 off
trigger J51-1 rx off
set samplerate rx1 20000000
set bandwidth rx1 20000000
set frequency rx1 98000000
set agc rx1 off
set gain rx1 40
print samplerate rx1
print bandwidth rx1
print frequency rx1
print gain rx1
rx config channel=1 format=bin file=captures/fpga-profile1-session/channel-bank.frames n=8000000 samples=16384 buffers=128 xfers=32 timeout=5s
rx start
rx wait 10s
rx
```

The CLI [warns that gain changes may be deferred until the receive channel is enabled](https://github.com/Nuand/bladeRF/blob/fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47/host/utilities/bladeRF-cli/src/cmd/printset_impl.c#L787-L830).
Its pre-start gain readback can therefore describe the previous setting; retain
the warning and check gain while reception is enabled when the applied value
matters. A requested gain alone is not an applied-gain measurement.

For **RX2**, change each `rx1` setting to `rx2` and use `channel=2`; do not
enable `channel=1,2`. RX1 records have source bit 5 clear; RX2 records have it
set. The FPGA's four output channels are DSP branches of that one selected
physical input. Plain CLI bitmode 16 selects metadata-free SC16 transport;
there is no additional native metadata or packet mode in this capture command.
Do not use 8-bit or packed formats for these header words.

`n` counts **complex transport slots**, not physical RF samples. Exactly
8,000,000 slots contain 1,000,000 complete records and occupy 32,000,000 bytes,
nominally one second of 20 MSps source input. Use the exact decimal count:
the CLI's `M` suffix means a multiple of 1024², so `8M` is a different count.
Initialization and stream delivery add wall time. An `rx wait` timeout requires
checking the RX task and stopping it; it does not certify a completed capture.
The CLI can truncate an existing output file, so use a fresh session directory
and file for each attempt.

After RX is idle and reports no native error, leave the CLI and decode the raw
records with the project's dedicated `decode-fpga` command, as shown in the
[project guide](../README.md). Preserve the CLI log, file length, selected input,
actual tuning/rate settings and source/build identifiers with the capture.
The decoder rejects malformed headers, unsupported profiles, clipping/loss/
configuration flags, source changes and index discontinuities. Parsed framing
alone still does not certify the absence of RF or downstream loss.

Before using ordinary hosted-IQ applications again, reload the stock image from
the baseline build and check the reported version:

```sh
"$RF_STOCK_SOURCE/host/build/output/bladeRF-cli" -l "$RF_STOCK_SOURCE/hdl/quartus/work/bladerf-micro-A9-hosted/output_files/hosted.rbf" -e version
```

`-l` loads FPGA RAM for the session. `-L` writes flash and is not part of this
procedure. The normal version string alone does not distinguish these custom
images; preserve the loaded file's hash and source inputs with each session.

## Verification and its limits

The numerical testbench reads the same input samples and oscillator words as
the Rust model and writes every output group for exact comparison. It inserts
input gaps and long output stalls, asserting output stability and index order.
The pipeline-control testbench checks a 19-sample partial group, a complete
20-sample group draining without further input, reset at each pending stage,
and output backpressure with later samples still in flight. Its phase-zero
fixtures use an independent three-boxcar FIR response to check numerical output
after stalls and reset.
The framed-word testbench checks the fixed profile's serialized output under
short output stalls. The contract testbench exercises pending-record reset,
ADC loss, source changes, FIFO overflow and configuration flags.

`rf_channel_trigger_cdc_tb` drives off-clock trigger-arm changes through the
pinned Nuand synchronizer into the actual framer, checking delayed arrival,
sticky configuration status, disarm and a clean reset epoch. It uses the same
connection as the integration patch, but does not elaborate the complete board
top level. Source review and fitted CDC/timing assessment remain necessary;
digital simulation cannot model physical metastability.

`rf_channel_fifo_tb` instantiates the pinned Nuand `fifo_writer`, with one logical
stream enabled in its two-stream packer, and verifies each 64-bit FIFO write
against two consecutive framed slots. Its upstream `synchronizer` has a
port-attribute placement requiring GHDL's `-frelaxed-rules`; retain that narrow
compatibility option for the vendor test. Authored synthesis sources use strict
VHDL-2008 analysis and GHDL synthesis.

`rf_wishbone_master_contract_tb` instantiates the exact pinned Nuand
Avalon-to-Wishbone master. The verifier separately freezes its Qsys word-address
units and 24-bit exported address width, then checks byte-to-word examples,
serialized reads and writes, held commands, delayed ACKs and terminating unknown
addresses. The pinned handshake is unusual: `cyc` plus constant-high `stb` is
the brief request-capture window, while `sel` is the later response-wait state.
A slave must latch address, data and write-enable during `cyc`, then ACK exactly
once from that saved request only after `sel` is active.

Both bridge clocks use one simulation clock because the pinned process
sensitivity and sampled clock differ. The simulation-only show-ahead FIFO model
invalidates popped data but does not model Intel FIFO CDC, timing or
metastability. A second direct bench qualifies the standalone profile-2 register
contract, and an integration bench connects that slave to the exact pinned
master while directly driving master/slave reset with bounded skew. The register
slave also passes generic synthesis. Separate profile-2 benches exercise three
unrelated control/RX clock/phase matrices through the pinned Nuand synchronizer,
check the four-phase level handshake and 160-bit held payload, and integrate the
real register slave with RX-active rejection and the one-start-token lifecycle.
The standalone control CDC also passes generic synthesis.

The profile-2 file bench drives the real channel bank with the frozen epoch and
phase words, requires 20 leading zero inputs for an independent first-DATA
oracle, inserts output stalls and writes every CONFIG/DATA slot. Before the
production parser is used, the verifier byte-compares the complete CONFIG and
first index-19 DATA records with a literal 64-byte vector. It then strictly
parses the complete stream and compares every DATA payload with the Rust fixed-
point model. A separate lifecycle bench covers CONFIG and DATA stalls, admission
gating, invalid-start diagnostics, CONFIG-time fail-closed behavior, sticky
diagnostics, resets of partial output and restart at index 19. The framer also
passes generic synthesis. Pure Rust tests use a separate nonzero literal DATA
vector and exercise malformed headers, rates, flags, order, tags, indexes,
overflow and partial records without calling an encoder.

The maintained verifier also exercises the device-independent host controller
against a bounded CPU register model, then reconciles its requested and applied
state with a synthetic RFIC readback fixture and the strict parsed stream. A
CONFIG-only diagnostic cannot reach reconciliation because strict validation
requires at least one clean DATA record. The result exposes
`profile2_host_control_contract_passed`; this CPU check shares the transport
comparison and does not add an external GHDL stage, so the count remains 54.

`rf_profile2_init_reset_tb` checks fail-closed PLL-lock handling, the 16-cycle
system hold and two-stage RX release. `rf_profile2_slot_packer_tb` checks FIFO-
full backpressure, same-event second-slot/write behavior, exact halfword order
and partial-pair reset. `rf_profile2_integration_tb` connects the real register,
CDC, framer, bank and packer; it proves that an ordinary pre-enable stream reset
preserves a stopped commit, CONFIG occupies the first four writes before DATA
admission, a blocked partial DATA record is discarded on stop, and restart begins
with a new exact CONFIG. All three synthesizable entities also pass generic GHDL
synthesis. The maintained command comprises 54 stages and exposes three separate
success fields for init reset, slot packing and the FIFO-write-boundary lifecycle.

The maintained GHDL stages exercise the standalone entities and reference
models. The exact-FIFO model checks FIFO behavior. The full Quartus build
elaborates the generated reset controller and target top, then reports fitted
synchronizer placement and all-corner timing. Follow the
[project guide](../README.md) for the host and hardware verification procedures.
