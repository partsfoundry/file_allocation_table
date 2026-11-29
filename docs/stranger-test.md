# The stranger cadence

The release's whole claim is that a stranger, given this repository and nothing else, can build
the crate and run its proofs from the README alone. A real agent runs that check on a
cadence, and the weekly `stranger cadence` job fails when the
last run is past 28 days.

What a run is:

1. Clone the repository fresh.
2. Follow the README and nothing else: build, test, and run the proofs.
3. Note every place the README lied, omitted, or assumed. Those are findings against the README,
   not against the stranger.
4. Record the date on the line below.

Last run: 2026-11-29

Result of that run, on version 0.1.0-pre.4: the stranger reached a passing build, 299 unit tests,
67 integration tests (one more ignored, the host driver test) and 18 documentation tests, more with
the `embedded-io-07` feature on, and all 35 Kani proofs in about 23 minutes, and it built and ran a
program of its own against the crate, without opening any source file. Kani was already installed,
so the run again could not show whether the README's install steps work. The test passes, with
fixes owed: it found two false claims in the README, that `version = "0.1"` resolves before 0.1.0
reaches crates.io and that the proofs take at most 20 minutes, and ten gaps, the largest that the README
gives `VolumeLayout` no minimum size. A separate pull request fixes the README. The full record is
in [the run appendix](stranger-test-run-2026-11-29.md); the earlier runs' are in
[the second](stranger-test-run-2026-11-14.md) and [the first](stranger-test-run-2026-11-06.md).
