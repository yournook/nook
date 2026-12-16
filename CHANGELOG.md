# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html). Versions stay at `0.x` until 1.0.

## [Unreleased]

### Added

- Control the log level with the `NOOK_LOG` environment variable, and report errors with their cause.
- `nook daemon run` runs the daemon in the foreground. Only one daemon runs per data directory, and `SIGTERM` or `SIGINT` stops it together with the processes it supervises.

[Unreleased]: https://github.com/yournook/nook/commits/main
