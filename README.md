# RUSFTP

![Crates.io License](https://img.shields.io/crates/l/rusftp)
![Crates.io Version](https://img.shields.io/crates/v/rusftp)
![docs.rs](https://img.shields.io/docsrs/rusftp)


This is a SFTP implmentation based on [russh](https://crates.io/crates/russh).

Links:
- [github](https://github.com/aneoconsulting/rusftp)
- [crates](https://crates.io/crates/rusftp)
- [docs](https://docs.rs/rusftp/)

# Rationale

Why another SFTP library?

When I started to work on this project, there were no pure Rust async SFTP client library.


# Design principles

`rusftp` is designed using the following principles:
- No panics
- No locking
- Shared client
- User facing types have no dependent lifetimes
- Futures are `Send` + `Sync` + `'static`
- Futures are eager

So you can take a `SftpClient`, clone it, and use it behind a shared referenced.
You can start multiple SFTP requests concurrently, even from multiple threads.

# Crypto backend

The cryptography is provided by `russh`, with one of the following crate features:
- `aws-lc-rs` (default)
- `ring`

To use `ring` instead of `aws-lc-rs`:

```toml
rusftp = { version = "0.3", default-features = false, features = ["ring"] }
```

At least one of them must be enabled. If both are enabled, `aws-lc-rs` is used.

`ring` does not support x86 targets without SSE2 (eg: `i586-unknown-linux-gnu`).

# Performance

Enable `nodelay` in the configuration of `russh`, which disables it by default:

```rust
let mut config = russh::client::Config::default();
config.nodelay = true;
```

Otherwise, sequential reads wait for the delayed acknowledgments of the server,
and are several times slower than with `rusftp` 0.2.

# Features

- [x] Client
    - [x] Concurrent requests
    - [x] Cloneable `SftpClient` and `File`
    - [x] File (`tokio::io` abstraction)
    - [x] Dir (`futures::stream` abstraction)
    - [x] All supported requests and messages
    - [x] Path abstraction
    - [ ] Support for well known SFTP extensions
    - [ ] User defined extensions
    - [ ] Support for direct Byte stream (ie: no [`russh`])

- [ ] Server
- Protocol Version
    - [x] version 3
    - [ ] version 4
    - [ ] version 5
    - [ ] version 6
