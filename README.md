# Ceptr-rs: Semantic computing platform in Rust

Ceptr provides a new computing stack for semantic self-describing data and protocols, which enables a new kind of recomposable medium for distributed social computing.

This repository is a Rust rewrite of the [original C implementation](https://github.com/zippy/ceptr).

## Installation

You need a working [Rust toolchain](https://rustup.rs/) (stable).

Clone this repo, then build:

    cargo build

This builds the `ceptr` binary and all workspace crates.

## Usage

Run the interactive shell:

    cargo run

Or run a single command non-interactively:

    cargo run -- -c time
    cargo run -- -c receptors

The shell currently supports these commands: `time`, `receptors`, `debug`, `quit`, and `help`.

## Architecture

See [ARCHITECTURE.md](ARCHITECTURE.md) for a detailed description of the crate structure, key abstractions, and how this codebase maps from the original C implementation.

## Documentation

You can read about the broader Ceptr project here: http://ceptr.org/

Or watch a brief overview video: https://www.youtube.com/watch?v=3Db-8lD1lNA

For a broad overview of the project see [the Ceptr Revelation](http://ceptr.org/revelation/)

## Testing

Run the full test suite across all workspace crates:

    cargo test --workspace

Run tests for a specific crate:

    cargo test -p ceptr-tree
    cargo test -p ceptr-semtrex
    cargo test -p ceptr-core

The test suite mirrors the C spec tests to ensure behavioral equivalence with the original implementation.

## Development

### Contributor Guidelines

#### Tech

* We use test driven development. Adding a new function or feature should mean you've added new tests. The Rust test suite lives alongside the source code in `#[cfg(test)]` modules. Check any source file for examples.
* Elements of Style: no tabs indentation (4 spaces), standard `rustfmt` formatting.

#### Social

* Protocols for Inclusion.

We recognize the need to actively foster vibrant thriving community, which means among other things, building a culture that breaks cycles of marginalization and dominance behavior. To that end many open source communities adopt Codes of Conduct like [this one](http://contributor-covenant.org/version/1/3/0/). We are in the process of addressing the goals of such codes in what we feel is a more general way, by establishing meta requirements for each membrane within our social organism to describe its *Protocols for Inclusion*. Until we have done so please operate using the above referenced code as a general protocol for inclusion.

## License

Copyright (C) 2013-2025, Ceptr LLC & The MetaCurrency Project (Eric Harris-Braun, Arthur Brock, et. al.)

This program is free software: you can redistribute it and/or modify it under the terms of the license provided in the LICENSE file (GPLv3).

This program is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.

## Acknowledgements
