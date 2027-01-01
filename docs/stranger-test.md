# The stranger cadence

The release's whole claim is that a stranger, given this repository and nothing else, can build
the crate and run its proofs from the README alone. An agent with no prior knowledge of the project runs that check on a
cadence, and the weekly `stranger cadence` job fails when the
last run is past 28 days.

What a run is:

1. Start from nothing: a fresh agent with no memory, instructions or other context about the project,
   on a clean stock Ubuntu host, cloning the repository from GitHub. It reads only what a stranger
   finds: this repository, the pages it links to, its public issues, crates.io and docs.rs.
2. Follow the README and nothing else: build, test, and run the proofs.
   The README must name the build and test commands (with any feature a test target needs), the
   bare-metal build with `rustup target add`, the Kani install before the first `cargo kani`, how
   long the proofs take and how to run one harness, what a passing run prints that looks alarming,
   how to run and revert one falsification patch, and how to check the minimum Rust version.
   Each one it lacks is a finding.
3. Note every place the README lied, omitted, or assumed. Those are findings against the README,
   not against the stranger.
4. Commit the agent's report unchanged as `docs/stranger-test-runs/YYYY-MM-DD.md`, record its date
   on the line below, and add a paragraph after that line that begins `Result of that run:`, states
   the outcome in a sentence and links the report. Each finding becomes an issue only when it
   gives a wrong result, is a security matter or blocks other work, and otherwise goes on the
   repository's cleanup issue, the one open issue titled `Cleanup: small findings` (open it if
   there is none). Report a vulnerability privately, as `SECURITY.md` says, never in a public
   issue; when the report describes one, record the date now, and commit and link the report only
   after a release carries the fix, or after the default branch does when the crate has no release.
   Link each public issue from that paragraph. The report sits in its own folder because
   the prose gates read `docs/*.md` only, and the vocabulary, spelling, service-model and link
   checks of `check / standalone` skip a report of that name there; a report kept unchanged is not
   written to pass them.

Last run: 2026-11-29

Result of that run, on version 0.1.0-pre.4: the stranger reached a passing build, 299 unit tests, 67
integration tests (one more ignored, the host driver test) and 18 documentation tests, more with the
`embedded-io-07` feature on, and all 35 Kani proofs in about 23 minutes, and it built and ran a
program of its own against the crate, without opening any source file. Kani was already installed,
so the run again could not show whether the README's install steps work. The test passes, with fixes
owed: it found two false claims in the README, that `version = "0.1"` resolves before 0.1.0 reaches
crates.io and that the proofs take at most 20 minutes, and ten gaps, the largest that the README
gives `VolumeLayout` no minimum size. A separate pull request fixes the README. The full record is
in [the run appendix](stranger-test-run-2026-11-29.md); the earlier runs' are in [the
second](stranger-test-run-2026-11-14.md) and [the first](stranger-test-run-2026-11-06.md).
