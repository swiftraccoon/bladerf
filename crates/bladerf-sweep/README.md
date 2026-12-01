# bladeRF sweep geometry

RF Observatory and Digital Monitor use this crate to interpret requested
frequency ranges, sparse band dwells and exact tuner centers in saved sweeps.
`SweepRequest::admit_pass` checks tune order, readbacks, usable spans and
the total recorded IQ extent before a consumer selects a channel.

```sh
cargo test --locked -p bladerf-sweep
cargo doc --locked --no-deps -p bladerf-sweep
```

The [Rustdoc example](src/lib.rs) admits an offset visit and selects its
in-band channel. See the [sweep guide](../../projects/rf-observatory/docs/sweeps.md)
for capture commands and the [Digital Monitor guide](../../projects/digital-monitor/docs/guide.md)
for saved-file identification.
