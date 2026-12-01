# Framed transport and hosted-image integration

## Profile-1 raw framed-word format

`rf_channel_framer` emits eight complex transport slots per channel-bank output.
Each slot contains one 16-bit I word followed by one 16-bit Q word. The byte
representation for saved/native little-endian transport is I low byte, I high
byte, Q low byte, Q high byte. One record is 32 bytes.

| Slot | I word | Q word |
| --- | --- | --- |
| 0 | Magic `0x5246` | Magic `0x4f42` |
| 1 | Version and status flags | Profile ID `0x0001` |
| 2 | Source index bits 15:0 | Source index bits 31:16 |
| 3 | Source index bits 47:32 | Source index bits 63:48 |
| 4 | Signed channel 0 I | Signed channel 0 Q |
| 5 | Signed channel 1 I | Signed channel 1 Q |
| 6 | Signed channel 2 I | Signed channel 2 Q |
| 7 | Signed channel 3 I | Signed channel 3 Q |

Status-word bits are:

| Bits | Meaning |
| --- | --- |
| 15:12 | Format version, currently 1 |
| 11:8 | Channel 3..0 saturation flags |
| 7 | Sticky ADC-input loss or downstream sample-FIFO overflow |
| 6 | Sticky unsupported configuration or source-channel change |
| 5 | Physical RX2 source; zero denotes RX1 |
| 4:0 | Reserved, zero |

A record is snapshotted before serialization. Errors occurring during its
serialization appear in a subsequent record. Absence of a flag on one record
therefore cannot certify a complete acquisition. Check source indices, all
status words and native receive diagnostics. A reset clears sticky status and
begins a new epoch; it does not preserve a partially serialized record.

At 20 MSps input the nominal transport rate is 1 million records/s, or 8 million
complex transport slots/s (32 MB/s). These are custom framed words, not original
SC16 Q11 RF samples. In particular, header words may exceed the Q11 component
range. Capture them with a dedicated plain 16-bit path, preserve their bit
patterns and parse the framing explicitly. Normal IQ capture duration/count
logic based on the 20 MSps physical input is unsuitable for this transport.

## Profile-2 CONFIG-first wire format

Profile 2 retains the eight-slot, 32-byte record size and little-endian slot
encoding, but starts every valid epoch with exactly one CONFIG record. DATA
records follow only after that complete CONFIG has been accepted by the
framer's downstream ready/valid interface. Slot 0 remains magic
`0x5246,0x4f42`; slot 1 Q is profile ID `0x0002`.

| Slot-1 I bits | Meaning |
| --- | --- |
| 15:12 | Format version `2` |
| 11:8 | Channel 3..0 saturation flags; zero on CONFIG |
| 7 | Sticky input or downstream transport loss; zero on CONFIG |
| 6 | Configuration/start/source error |
| 5 | Latched physical source: RX2 when set, RX1 when clear |
| 4 | CONFIG when set, DATA when clear |
| 3:0 | Low nibble of the full CONFIG epoch |

The remaining slots depend on the record kind. A 32-bit word occupies one
complex slot with its low 16 bits in I and high 16 bits in Q. The DATA index is
64 bits, least-significant word first.

| Slot | CONFIG | DATA |
| --- | --- | --- |
| 2 | Epoch bits 15:0 / 31:16 | Source index bits 15:0 / 31:16 |
| 3 | Required rate bits 15:0 / 31:16 | Source index bits 47:32 / 63:48 |
| 4 | Phase word 0 low / high | Signed channel 0 I / Q |
| 5 | Phase word 1 low / high | Signed channel 1 I / Q |
| 6 | Phase word 2 low / high | Signed channel 2 I / Q |
| 7 | Phase word 3 low / high | Signed channel 3 I / Q |

The initial profile requires rate `20,000,000`, a nonzero 32-bit epoch and a
tag equal to the epoch's low nibble. A strict stream contains CONFIG at byte
zero exactly once, at least one DATA record, a fixed source and tag, no clipping,
loss or configuration indication, and source indexes `19, 39, 59, ...` without
64-bit wrap. The required-rate field is a contract to cross-check against RFIC
configuration; it does not measure the sample clock.

`rf_profile2_framer` accepts a start only when it is authorized, the active bank
is valid, the epoch is nonzero and neither configuration error nor transport
loss is present. An invalid or uncommitted start emits one diagnostic CONFIG
with bit 6 set, zero epoch/tag/phase words, the fixed required rate and the
source sampled at that start, then emits no DATA. The structural parser can
identify that diagnostic; strict stream validation rejects it. A configuration,
source, loss or second-start violation while CONFIG is being serialized fails
closed before DATA. During DATA, loss and configuration/start/source diagnostics
become sticky and are included in the next record snapshot; clipping describes
only that DATA snapshot. Same-edge diagnostics at a snapshot boundary are
included in that snapshot.

The framer holds its numerical bank in reset and keeps `s_ready` low until the
CONFIG slot-7 handshake. Samples presented before that boundary are deliberately
discarded and do not advance the index or assert loss. Thereafter `s_ready`
means actual bank admission. Reset discards a partial CONFIG or DATA record and
all bank state, so a new valid epoch again starts at index 19.

`rf_profile2_slot_packer` supplies the required admission boundary. Its empty
half-buffer can retain the first slot while the FIFO reports full. The second-
slot handshake and 64-bit FIFO write are the same event, with the second Q/I
word above the first Q/I word. Reset discards an unpaired slot. Consequently,
CONFIG slot 7 is also the fourth CONFIG FIFO write, and input admission opens
only on the following RX edge. Maintained simulation proves clean restart at
this boundary with test-driven `fifo_full`; a separate qualification using the
exact Quartus 23.1 DCFIFO model proves clear release, full backpressure, write
order and lower-word-first readout.

These results still do not prove CONFIG reaches a host-visible file. The
maintained verifier does not instantiate the Intel FIFO or GPIF, and the exact-
FIFO qualification stops at its read port. The GPIF starts a plain receive burst
only after a complete USB buffer has accumulated. A valid epoch eventually
crosses that threshold, but a diagnostic-only eight-word CONFIG remains below it
and is cleared on stop. Host integration must reject invalid setup before start
and must not promise a host-visible diagnostic until a defined partial-transfer
or padding contract exists. The target candidate also ties epoch-local
`transport_loss` low; a later source must be a clean event rather than a
stretched diagnostic level.

## Profile-2 Nuand integration

The [profile-2 integration patch](../../../patches/bladerf-rf-observatory-profile2.patch)
targets bladeRF source revision
[`fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47`](https://github.com/Nuand/bladeRF/tree/fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47).
Apply the self-contained patch to an isolated source copy. In addition to the
top/QIP/RX changes, it creates these ten files under
`hdl/fpga/ip/nuand/rf_observatory/`:

- `rf_observatory_p.vhd`
- `rf_profile2_p.vhd`
- `rf_channel_bank.vhd`
- `rf_profile2_init_reset.vhd`
- `rf_profile2_wb_registers.vhd`
- `rf_profile2_control_cdc.vhd`
- `rf_profile2_framer.vhd`
- `rf_profile2_slot_packer.vhd`
- `rf_profile2_integration.vhd`
- `rf_profile2.sdc`

The patch maps both pinned Wishbone clocks to the 80 MHz system clock and drives
Qsys external reset from the separate PLL/image-lifetime initializer. It selects
exactly one enabled physical ADC, uses the normal RX clock domain, bypasses the
native `fifo_writer` only when a default-off profile-2 generic is selected, and
writes packed records directly into the existing mixed-width sample FIFO. The
default generic retains the native writer for other revisions. The sample FIFO,
FX3 read path and RFIC/TX control remain upstream components.

Metadata, packet, 8-bit, highly packed, alternate RX mux and armed-trigger modes
are unsupported. RX and GPIF are forced to plain metadata-free records, and the
GPIF remains raw in both directions; ordinary raw TX remains available, but TX
metadata and packet modes are unsupported in this image. A requested unsupported
RX mode contributes to the configuration diagnostic.

The SDC constrains the exact 160-source/160-destination bundled payload to the
complete 12.5 ns control-domain prepare interval and removes only its
inapplicable hold check. It cuts the asynchronous clear pins of the two-stage RX
reset release. It also cuts one reset source to exactly two read-side DCFIFO
`rdaclr` synchronizer clear pins, matching the FIFO's enabled
`READ_ACLR_SYNCH` behavior; cardinality guards make hierarchy drift an error.

Use the [Quartus build procedure](fpga-build.md#quartus-baseline-and-custom-image-build)
to qualify an image for this target. Keep fitter, timing and assembly reports
with the image manifest. The [guarded capture procedure](fpga-capture.md#guarded-profile-2-ram-capture)
checks the loaded image and receive path on hardware.

## Profile-1 Nuand integration

The [integration patch](../../../patches/bladerf-rf-observatory-channel-bank.patch)
targets bladeRF source revision
[`fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47`](https://github.com/Nuand/bladeRF/tree/fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47).
Apply it to an isolated source copy. Copy the three synthesis files from this
directory into `hdl/fpga/ip/nuand/rf_observatory/` of that copy:

- `rf_observatory_p.vhd`
- `rf_channel_bank.vhd`
- `rf_channel_framer.vhd`

The patch adapts the micro hosted QIP/top level. It selects the single enabled
physical ADC source, sends framed words through logical stream zero, and retains
the upstream sample FIFO, FX3 and RFIC control paths. Zero or two ADC inputs enabled,
packed/8-bit samples, native metadata, packet mode, alternate RX mux selection or
armed RX triggering are unsupported and reported as configuration errors.
The wrapper forces its downstream transport to plain 16-bit, metadata-free,
normal-mux sample mode. The upstream transmit datapath/control remains present.

The bank and serializer use the existing AD9361 RX clock domain. The trigger-arm
diagnostic originates in the Nios clock domain and passes through the existing
Nuand synchronizer before entering the RX-domain sticky configuration flag.
Their reset is `rx_reset OR NOT rx_enable`, using the upstream RX-enable
synchronization. Disabling reception
therefore clears the numerical state, pending record, source index and sticky
status before a subsequent receive epoch. Downstream FIFO reset remains under
the upstream FX3/RX-enable logic. This relationship is source-level integration
evidence, not fitted clock timing or a measured restart-alignment guarantee.

The framed words do not carry measured sample rate or retune notifications.
Keep the physical source at 20 MSps and preserve its actual readback externally.
Stop reception and start a new capture file when changing sample rate, RF
center, physical input or other interpretation-critical settings. In particular,
a nominal profile ID and an increasing accepted-sample index cannot establish
that the RFIC remained continuously tuned throughout an acquisition.

Treat the resulting image as a custom channel-bank image even though the
isolated vendor build still uses its `hosted` target name. Preserve its source
revision, patch/module hashes and build reports alongside the output image;
do not substitute it silently for a stock hosted image.
