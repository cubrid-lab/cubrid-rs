# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/).

## [Unreleased]

### Changed
- The DSN `timeout` (default 30s, `0` = unbounded) is now a total deadline: one
  for connect plus handshake, and one for each request/response exchange. The
  Tokio client previously bounded only the TCP connect, so statements longer than
  `timeout` now fail with an I/O `TimedOut` error; raise `timeout` for them. The
  sync client previously restarted the limit on every socket read.
- A timed-out or failed write retires the session; nothing is replayed (#74).

## [0.1.0] - 2026-03-16

### Added
- Initial project scaffolding
- Pure Rust async CUBRID database driver
- Connection management and query execution
- Type mapping for CUBRID data types
- Schema reflection support
- Comprehensive test suite
