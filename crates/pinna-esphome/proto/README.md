# Vendored ESPHome API schema

Fetched unmodified from the ESPHome repository at commit
`92723c905c72b39a60a56bfc3f110284f0a72e6c` (`92723c90`), path
`esphome/components/api/`.

| file                | sha256                                                             |
| ------------------- | ------------------------------------------------------------------ |
| `api.proto`         | `ccb0ba27d7d3683caf127929c92838834a2d46283e70a0ef4ae1cfc5915e62df` |
| `api_options.proto` | `7a2e0a76abc5f8da60e170b2f217f6b91cc3ddfae18b7c3cd60ab198c99e43e5` |

`build.rs` compiles them with `protox` (pure Rust, no `protoc`) and `prost-build`,
and derives the message-id table from the `(id)` message option.

License: ESPHome publishes everything except its C/C++ runtime sources under the
MIT license (see the repository LICENSE); these `.proto` files are MIT.
