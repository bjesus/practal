# Notice

This directory contains a modified copy of `ruma-events` 0.36.0 from the
[Ruma project](https://github.com/ruma/ruma), licensed under the MIT license
(see `LICENSE`). Copyright (c) Ruma Contributors.

Modifications made by Practal contributors (2026):

- Allow the `hashes` field on `EncryptedFile` to be optional, to support
  MSC4571 / FLOE encrypted attachments used by Beeper bridges.
