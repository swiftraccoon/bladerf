# Vendored source

The workspace uses the local [`soapysdr` 0.5.1 source](soapysdr-0.5.1/README.md)
through its [Cargo patch](../Cargo.toml). Local changes expose receive timestamps
and terminal flags and report errors when explicitly closing a receive stream.

The [provenance note](soapysdr-0.5.1/UPSTREAM.md) records the upstream revision,
archive hash, and local changes. License texts are
[Apache 2.0](soapysdr-0.5.1/LICENSE) and [Boost 1.0](soapysdr-0.5.1/LICENSE-BSL).
The [setup guide](../docs/SETUP.md) covers the native SDR libraries.

The [RF dashboard](../projects/rf-dashboard/README.md) embeds the unmodified
minified [htmx 2.0.11 distribution](https://github.com/bigskysoftware/htmx/tree/fa978b24e75fb03c137bf2cdae4fef0e711cf8a1/dist)
for local browser updates. The SHA-256 of `htmx.min.js` is
`d6fdc75f204e6bdefa99b69bf1e6d4ac69b8a364f77929f45c13476b4000f717`.
Its [license](htmx-2.0.11/LICENSE) accompanies the asset.
