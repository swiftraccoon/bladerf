# Wi-Fi IQ replay

## Replay saved IQ

Replay does not open a radio. Supply the sample format and tuning explicitly;
raw IQ contains neither a header nor an inherent center frequency:

```sh
target/release/wifi-monitor decode-iq captures/wifi-session/iq.sc16q11 --format sc16q11 --frequency-mhz 2412 --max-samples 20000000 --decode-timeout 120 --output artifacts/wifi-decoded
```

`--format cs8` accepts headerless, signed, interleaved 8-bit I/Q, in
`I0,Q0,I1,Q1,...` order. `sc16q11` accepts the bladeRF capture representation.
Both are decoded as a 20 MSps stream. Do not relabel a recording taken at another
sample rate: resampling and its metadata must be handled explicitly first.
`--max-samples` bounds the replay work; `--decode-timeout` separately bounds CPU
wall time. Retaining IQ allows another decoder or later version to revisit the
same received waveform.

Use `--double-q11` to double SC16 Q11 components before translation and CS8
conversion. The decode report counts components saturated by the fixed gain.

When the recording was tuned off channel, use `--capture-frequency-hz` for
the saved tuning and `--frequency-mhz` for the desired Wi-Fi channel center.
For saved-IQ replay, the centers may differ by up to 5 MHz. Shifts beyond
1 MHz filter the spectrum that would wrap across Nyquist. As the offset grows,
less of the target channel lies inside the capture. The report records the
shift, saturation count, and applied filter. Frame sample offsets stay on the
original capture grid.

To check the software path without a radio, replay an independent synthetic
waveform from the pinned source dependency. These examples cover legacy OFDM
and HT20 with BCC coding:

```sh
target/release/wifi-monitor decode-iq repos/libcrafter/crafter/tests/fixtures/iq/ofdm-6-clean.cs8 --format cs8 --frequency-mhz 2412 --max-samples 10000 --output artifacts/wifi-ofdm-fixture
target/release/wifi-monitor decode-iq repos/libcrafter/crafter/tests/fixtures/iq/ht-bcc-0-gi800-len100-clean.cs8 --format cs8 --frequency-mhz 2412 --max-samples 10000 --output artifacts/wifi-ht20-fixture
```

Each fixture describes one expected frame. Its original PSDU bytes and sample
SHA-256 are recorded in the dependency's [fixture inventories][iq-fixtures],
independently of the receive decoder. Software replay does not establish
over-the-air reception, sensitivity or sustained hardware throughput.

### HE20 single-user payload replay

Build the `radio_receive` example in a separate [pinned libcrafter checkout][he-receiver].
Use that executable with `decode-he-iq` on saved 20 MSps IQ.

```sh
cargo +1.99.1 build --locked --release --manifest-path /path/to/libcrafter/Cargo.toml -p crafter --features radio --example radio_receive
target/release/wifi-monitor decode-he-iq captures/wifi-session/iq.sc16q11 --decoder /path/to/libcrafter/target/release/examples/radio_receive --frequency-mhz 2437 --output artifacts/wifi-he-decoded
```

The command publishes HE20 single-user frames with independently checked FCS,
half-open sample spans, and a `he-replay.json` receipt after inspection succeeds.
It uses the same IQ format, gain, recentering, sample and time limits as `decode-iq`.
Receiver records and diagnostics are capped at 64 MiB and 2 MiB, respectively.

For VHT20 single-user replay, use `decode-vht-iq` with the same decoder and
arguments. It accepts the pinned receiver's single-data-stream BCC and LDPC
frames, including STBC. Each published MPDU must match its VHT-SIG-A record
and pass an independent FCS check. The receipt is `vht-replay.json`.

[he-receiver]: https://github.com/pellegre/libcrafter/tree/00f1fed7ed8984cfc89360fd7ffbe19ba6c36a5b
[iq-fixtures]: https://github.com/pellegre/libcrafter/tree/f9ef000bc402eebc676f6b4708395aa8ac169450/crafter/tests/fixtures/iq
