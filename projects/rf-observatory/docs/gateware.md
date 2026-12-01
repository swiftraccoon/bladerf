# FPGA channel bank and framed transport

The first FPGA stage is four parallel digital downconverters. Each has its own
32-bit phase accumulator and a third-order CIC decimator. The host performs the
remaining channel-select filter, decimation and FM demodulation. This stage uses
portable VHDL rather than licensed vendor FFT/DDS blocks.

VHDL is limited to synthesizable hardware and its hardware testbenches. It fits
the existing Nuand VHDL interface and Quartus synthesis flow directly. Maintained
host software, numerical reference models and verification orchestration use
Rust; see [the reference implementation](../src/dsp.rs) and
[GHDL verification runner](../src/gateware.rs).

## Workflows

- [Framed transport and hosted-image integration](fpga-transport.md)
- [Build and verify the FPGA image](fpga-build.md)

## Numeric and streaming contract

`rf_channel_bank` accepts signed 16-bit interleaved-complex components as separate
I/Q ports. Normal bladeRF SC16 Q11 samples fit this range, while verification
also exercises the full signed 16-bit domain.

| Property | Definition |
| --- | --- |
| Input transfer | Rising clock edge with `s_valid=1` and `s_ready=1` |
| Reset | Synchronous, active high; clears all state and pending output |
| Phase configuration | Four unsigned 32-bit steps, stable throughout an epoch |
| Phase update | Lookup current phase, then add its step modulo 2^32 |
| Oscillator | Top 8 phase bits index 256 exact Q1.15 sine coefficients; cosine is a quarter-cycle offset |
| Downmix | `(I*cos + Q*sin, Q*cos - I*sin)`, signed 33-bit sums, arithmetic shift right by 15 |
| Integrators | Three cascaded signed 48-bit modular accumulators; each stage uses the current updated preceding stage |
| Decimation | 20 accepted input samples per output group |
| Combs | Three signed 48-bit modular differences with one output-period delay per stage |
| Normalization | Arithmetic right shift by 13, followed by signed 16-bit saturation |
| CIC gain | 20^3 / 8192 = 0.9765625 after normalization |
| Clipping | One output flag per channel, asserted if either component saturates |
| Source index | Zero-based last accepted input index: 19, 39, 59, … |

The source index advances on accepted samples, not on clock edges. It is not a
hardware RF timestamp or UTC clock. Input gaps introduce no numerical samples;
previously accepted samples continue through the pipeline. A new reset clears
all pending samples and starts a new index epoch. The unsigned 64-bit counter
wraps modulo 2^64; start a new epoch before crossing that boundary. Initial
outputs include the CIC's startup transient; downstream filtering has additional
settling and group delay.

The registered stages separate coefficient lookup, multiplication, mixed-sample
addition, each of the three integrators, each of the three combs, and output
normalization/saturation. The twentieth accepted sample produces output valid
after nine advancing clock edges; the earliest output transfer is the following
edge. This is pipeline latency in addition to sample-domain filter delay.
Individual integrators receive the updated preceding stage's value for the same
sample, delayed by its valid marker. Registers preserve all specified arithmetic
widths, rounding and wrap behavior. The oscillator, decimation counter and source
index advance only when an input is accepted. Pending samples drain even if no
further input arrives; an incomplete group of fewer than 20 samples produces no
output.

One complete output group is buffered. While output is valid and its consumer
is not ready, every pipeline stage freezes, the outputs and index remain stable,
and input readiness is low. Reset takes precedence over this freeze and discards
all pending samples and buffered output.
An upstream source that honors readiness loses no accepted input. An actual ADC
cannot pause its sample stream; `rf_channel_framer` reports that condition rather
than silently treating skipped samples as continuous reception.

At a physical input rate of 20 MSps, each CIC output is 1 MSps. The CIC alone is
not the complete FM channel-select filter. Its passband droop, alias rejection,
oscillator table quantization and host FIR response must be included when
assessing usable channel bandwidth and adjacent-signal rejection.

## Fixed profile 1

The board-integration wrapper currently has one compile-time profile:

| Channel | Phase step | Nominal offset at 20 MSps |
| --- | --- | --- |
| 0 | `0xb3333333` | -6 MHz |
| 1 | `0xe6666666` | -2 MHz |
| 2 | `0x1999999a` | +2 MHz |
| 3 | `0x4ccccccd` | +6 MHz |

The exact digital frequency is the signed phase step multiplied by the input
sample rate and divided by 2^32. The listed offsets are rounded descriptions.
Changing RF center frequency shifts all four channels together. Arbitrary
runtime phase programming is not implemented in this board wrapper; changing
these constants needs a newly built image and a corresponding profile contract.
The standalone bank and Rust model can test other phase configurations.

## Profile-2 control and FIFO-write integration

The tracked profile-2 path now joins the synthesizable register slave, control
CDC/start token, CONFIG-first framer, channel bank and two-slot packer through a
64-bit FIFO-write boundary. The portable wrapper is independently verified; the
target patch described below connects it to the pinned micro hosted top. Host
APIs use byte offsets, while the pinned Qsys interface removes the two low
alignment bits and presents these bus-word addresses:

| Host bytes | Bus word | Access | Value or meaning |
| --- | --- | --- | --- |
| `0x00` | 0 | RO | ID/layout `0x52460201` |
| `0x04` | 1 | RO | Capabilities `0x00001f04` |
| `0x10..0x1c` | 4..7 | RW | Four shadow phase words |
| `0x20` | 8 | WO | Commit magic `0x434d4954` (`CMIT`); reads return zero |
| `0x24` | 9 | RO | Status |
| `0x28` | 10 | RO | Last applied 32-bit epoch |
| `0x2c` | 11 | RO | Full epoch associated with the last outcome |
| `0x30..0x3c` | 12..15 | RO | Four last-applied phase words |

The capabilities low byte is the channel count, four. Bits 8 through 12 denote
stopped-RX commit, a fresh four-word bank after every accepted dispatch, full
outcome-epoch readback, an explicit apply result and one outstanding apply
request. Unknown reads return `0xbad0add0`; unknown and read-only writes have no
effect. Every address still receives exactly one ACK.

Status bit 31 is busy, bit 30 is outcome-valid, bit 29 is applied/success, bit
28 is the synchronized RX-active input, bits 27:24 are the reason, bits 23:20
are the current written mask and bits 19:0 are zero. Reason zero means none or
success; 1 is bad magic, 2 incomplete mask, 3 RX active, 4 epoch exhausted and
5 downstream apply rejection.

Every phase word is legal, including zero and duplicates. A commit is accepted
only when all four words have been written since reset or the previous accepted
dispatch, RX-active is clear, no request is busy and the epoch can advance.
Acceptance freezes the four words and next epoch, clears the mask and exposes
`apply_valid`; that payload remains unchanged until a later synchronized rising
event on `apply_done`. A stale or held-high result cannot complete a future
request without returning low and rising again. Writes while busy stage the next
bank. Any commit write while busy ACKs without changing the
pending request or status. Other rejections preserve shadows and mask and use
the priority bad magic, RX active, incomplete mask, then epoch exhaustion. An
apply rejection consumes the dispatched mask but does not update applied
readback, so a retry needs four fresh writes.

The standalone profile-2 control CDC captures the four phase words and epoch in
a 160-bit control-domain holding payload. A four-phase request/response **level**
handshake crosses only control signals and the one-bit result; it is not a toggle
protocol. The payload is stable for a full control clock before request assertion
and remains stable until response return-to-zero. Both control and RX clocks must
keep running for the exchange to finish.

The RX domain rechecks that RX-enable is low before accepting an apply. A later
successful stopped-RX apply replaces the previously armed words and epoch and
leaves one saturating token for a future start; it never queues a second start.
An RX-enable rising edge takes priority over an apply on the same RX clock. Every
such edge emits one start pulse: an armed token authorizes it and is consumed,
while a missing token produces an unauthorized start and no valid active bank.
RX-enable held high across reset release therefore becomes an unauthorized start
after RX reset releases. Stopping RX clears active-epoch validity but does not
re-arm a consumed token or discard an unused one.

Control and RX reset inputs are overlapping views of one PLL/image-lifetime
profile-init event. That reset drives the generated Qsys external reset, register
slave and control CDC, with synchronized release in the RX domain. Isolated
reset of only one side is not a recovery protocol. The FX3 `GPIO_SYS_RST` pulse,
ordinary RX reset and RX disable are stream-lifetime events: they clear the
framer, numerical bank and packer, but must not clear the applied bank or start
token. The target top also clears the physical sample FIFO on stop or profile
init reset. A successful register outcome means the RX domain accepted the
complete payload and armed the token; it does not mean that RX started or a
framed record was emitted.

Profile-init reset clears bus state, shadows, masks, pending apply, outcomes and
applied readback. The generated Qsys reset coherently resets its master; the
master's exported `wbm_wb_rst_i` conduit remains unused internally.
The multi-call write/commit/poll/readback sequence also requires one caller-side
transaction owner; thread-safe individual host calls alone do not make that
sequence atomic.

The safe Rust host-control core enforces that caller-side ownership with an
exclusive mutable register interface. It validates the literal ID, capabilities
and byte-offset map; requires stopped RX, an unexhausted epoch and no partial
bank; writes and reads back all four shadows; commits; polls to a bounded,
correlated outcome; and verifies applied epoch and words. An error never
authorizes capture and does not roll back partial register state. Strict capture
reconciliation additionally requires requested, applied, RFIC-readback and wire
CONFIG state to agree. This borrow does not provide global or cross-process
exclusion. The native server owns and serializes one handle for one session, but
cannot exclude another process from opening the same device.

The adapter package exposes a CPU fixture over bounded, versioned,
length-prefixed IPC. Its typed operations allow the frozen profile-2 reads, four
shadow writes, commit and shutdown. Requests and responses are lockstep with
consecutive IDs beginning at one, and a session handles at most 256 requests.
This fixture qualifies protocol framing and lifecycle only. A separate x86-64
Linux native command owns one device handle and implements the same allowlisted
register operations; it does not load an FPGA image, configure RF, capture or
transmit. Another device-free command hashes a selected libbladeRF build into a
sealed snapshot, resolves the pinned ABI and calls only its version function.

RF-observatory's `verify-profile2-adapter` action binds the existing Controller
to this fixture through the shared typed client. The client applies a finite
deadline to each write/read exchange, rejects inexact version/ID/result replies
and explicitly shuts down and reaps the child. The successful CPU check is not
native-register, USB, loaded-FPGA or RF evidence.

Profile 2 includes a control-to-FIFO-write path, a strict host parser and a
self-contained pinned target patch. The offline verifier checks the schema-2
image manifest and its evidence files. The guarded capture command requires an
explicit RX connector and loads the image into RAM for receive-only operation.
