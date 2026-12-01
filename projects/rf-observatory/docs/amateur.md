# APRS and Morse replay

## Decode APRS packet radio

`identify iq aprs` replays a single 1,200-baud Bell 202 channel from saved
little-endian SC16 Q11 IQ. It accepts 20 MSps sweep dwells and 2 MSps targeted
captures. Use the actual capture center and sample rate from the native
sidecar. Offset the tuning from the channel to avoid receiver DC. Keep the
channel and 12 kHz of margin inside the central 80% of the sampled band. Use
the APRS frequency for your region. The example uses 144.390 MHz, commonly
used in the US and Canada.

```sh
target/release/bladerf-lab capture --frequency 143890000 --sample-rate 2000000 \
  --channel 1 --duration 30 --output captures/aprs.sc16q11
target/release/rf-observatory identify iq aprs captures/aprs.sc16q11 \
  --center-hz 143890000 --channel-hz 144390000 --sample-rate-hz 2000000 \
  --output artifacts/aprs.json
```

Select the connector carrying the intended receive feed. Ensure the report's
parent directory exists. The decoder checks HDLC framing and FCS and retains
AX.25 UI frames with the control and PID used by APRS. The JSON report keeps
addresses, frame and information bytes, printable text when available, and
the input sample where each frame decision was made. That index includes
receiver filter and decoder delay. Identical decodes from parallel timing
hypotheses count once per occurrence. The report hashes every analyzed input
byte. `--max-samples` limits the prefix, with a file limit of 200 million
samples. Zero frames means that no frame passed validation in the analyzed
extent. The [APRS protocol reference](https://www.aprs.org/doc/APRS101.PDF)
describes the application formats carried in the packet information field.

### Replay APRS from a sweep

```sh
target/release/rf-observatory identify series aprs captures/observatory-series \
  --channel-hz 144390000 --output artifacts/aprs-sweep.json
```

Pass the completed capture directory. Use `identify series` for a repeated sweep,
and repeat `--channel-hz` for up to 32 distinct frequencies. For each channel,
the command replays every saved dwell whose actual tuning covers it. Each
dwell starts with independent decoder state. Use offset tunings to reduce
interference from receiver DC.

The report distinguishes absent RF coverage, covered prefixes shorter than
the nominal 140 ms minimum frame duration, and completed decoder attempts.
Each attempt binds the pass receipt, sidecar and analyzed IQ bytes. Use
`--max-samples-per-dwell` to limit each prefix and `--max-total-samples` to
bound the planned work across all channels and dwells. The default total is
200 million samples. A plan that exceeds the limit fails before decoding.
Use longer dwells for intermittent packet traffic.

## Decode Morse on one RF channel

```sh
target/release/rf-observatory identify iq morse captures/cw.sc16q11 \
  --center-hz 147105000 --channel-hz 147555000 --sample-rate-hz 2000000 \
  --mode cw --wpm 20 --output artifacts/morse.json
```

Use the actual center and rate from the capture sidecar. The command accepts
2 or 20 MSps SC16 Q11 IQ. In `cw` mode, select the frequency of the keyed
carrier. For a keyed tone on narrowband FM, select `--mode nfm` and use
`--tone-hz` to set the audio tone (750 Hz by default).

Supply a known character speed from 8 to 40 WPM or omit `--wpm` to estimate
it. The decoder uses standard International Morse spacing. The report retains
up to 512 character records, with positions on the 1 kHz power-envelope grid
and raw patterns for unresolved characters. The selected frequency and
plausible timing are the evidence for the transcription. See
[ITU-R M.1677-1](https://www.itu.int/rec/R-REC-M.1677-1-200910-I/).

`--max-samples` selects the original-rate prefix. The report binds its
SHA-256 and writes to a new private file. Envelope positions include receiver
filter delay.

### Decode Morse profiles across a sweep

```sh
target/release/rf-observatory identify series morse captures/observatory-series \
  --profile cw:144050000 --profile nfm:147555000:750:20 \
  --output artifacts/morse-sweep.json
```

Select up to 32 profiles as `cw:CHANNEL_HZ[:WPM]` or
`nfm:CHANNEL_HZ:TONE_HZ[:WPM]`. Use `identify sweep` for one completed sweep.
Each profile needs 12 kHz of RF margin inside the central 80% of the dwell.
Prefixes under 96 ms are marked short. Character recovery also needs
enough complete marks and gaps for a timing fit.

Each eligible IQ prefix is read and hashed once. Speed hypotheses for the
same channel, modulation and tone share a power envelope. The report
charges the selected samples per profile and retains text and timing by
dwell. Each dwell starts its own transcription.
