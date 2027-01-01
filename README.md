<!-- Sightread wordmark from endpin/design at a3a870907b2c73bc1048c0ce03a86dec5df7d0c3. -->
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/sightread-wordmark-paper.png">
  <img alt="Sightread" width="224" src="docs/brand/sightread-wordmark-ink.png">
</picture>

# Sightread OpenAPI

Read an API description at runtime, inspect its operations and prepare a request
without generating a client for each service. The same Rust code can work with
different descriptions supplied by a user or loaded from a catalog.

**In development at [Endpin](https://endpin.co/).** The maintained Rust crates are
unpublished. The core crate is named `dynamic-openapi-client`. Use a local checkout
for the examples below.

## Inspect an operation

From the repository root with Rust 1.99.0, run the [inspection example](rust/client/examples/inspect.rs).

```sh
cargo run --locked --manifest-path rust/Cargo.toml -p dynamic-openapi-client --example inspect
```

Look for `POST /items/{id}` and the operation ID `create`. The example reads a
[supplied description](rust/client/examples/support/mod.rs) and makes no API call.
The [loading example](rust/client/examples/load.rs) shows where to supply your own bytes and base URL.

## Choose a client

The [core client](rust/client/) reads Swagger 2.0 and OpenAPI 3.0, 3.1 and 3.2 in
JSON or YAML. It inspects operations and schemas, works with resources you supply
and prepares requests. Feature coverage varies by edition. See the
[architecture](docs/architecture.md), [public API contract](docs/public-api-v1.md)
and [policy register](docs/policies.md) for the distinction between requirements
in OpenAPI and its cited RFCs and choices left to the client.

The optional [`dynamic-openapi-client-reqwest`](rust/reqwest/README.md)
companion provides a reusable native HTTP client. Start with its [native tutorial](rust/reqwest/README.md) and executable [send](rust/reqwest/examples/send.rs) and [response](rust/reqwest/examples/read_response.rs) examples: build with `operation.request()`, call `client.send(request).await`, then read `outcome.received_2xx_json::<T>()`. The [Rust API guide](rust/client/README.md) shows complete dynamic
calls, diagnostics, ownership and application outcome policy. The optional
[Rust Fetch companion](rust/fetch/README.md) provides Browser/Worker profiles on
Wasm with explicit host-managed replay; host qualification remains in progress.

Resource acquisition, schema evaluation, remaining serialization/coding profiles
and streaming codecs remain open work.
Browser/workerd test glue is qualification machinery, not a supported
TypeScript package. See [supported scope and verification](rust/README.md).

## Develop and verify

Use Rust 1.99.0 and Python 3.13+, then run:

```sh
python3 rust/qualification/verify.py
```

Native CI exercises Linux, macOS and Windows. Host CI builds the Wasm bridge and
runs real Chromium and local workerd probes. There are no publication or
deployment steps in Rust qualification.

## Legacy implementations

The [Go](go/README.md) and [TypeScript](typescript/README.md) implementations
are legacy and are not the maintained client. Their [legacy gates](LEGACY.md)
remain available for transitional consumers and historical reference. Capability
coverage differs from the Rust implementation. Migrating a caller requires
checking its actual needs; source landing does not establish full parity or
replace an installed package. Legacy source, tags and preserved history remain
intact while consumers migrate.
