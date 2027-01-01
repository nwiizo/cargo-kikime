# cargo-kikime

See which bugs your Rust tests catch, and which ones a test change lets through.

Kikime (効き目) makes a small change to your Rust source, runs the tests, and records which tests fail. It repeats the experiment with the integration tests from a Git revision. A test rewrite can catch a new bug and lose an old one while leaving the score unchanged. Kikime reports both changes.

## Quick start

You need Git, stable Rust, and [cargo-nextest](https://nexte.st/). The initial implementation has been exercised with Rust 1.101.0 and cargo-nextest 0.9.155 on macOS. Install from a checkout of this repository.

```sh
cargo install --locked --path .
cargo kikime --help
```

From the Git root of a trusted, single-package Rust project, run one of these commands.

```sh
cargo kikime check
cargo kikime diff --base HEAD
cargo kikime diff --base origin/main --format json
```

`check` runs the current tests against each mutation. `diff` uses the named commit as its baseline and includes staged, unstaged, and non-ignored untracked tests in the current run. Only files under `tests/` may differ. Use `HEAD` when editing tests locally, or a branch reference when the branch contains only test changes.

## Example

Suppose `accept(x)` evaluates `x >= 0 && x <= 10`. The old test checks `accept(0)`. You edit it to check `accept(10)`. Both versions pass, and each detects one of the two boundary changes.

```text
LOST     src/lib.rs:1:35  >= -> >
  before: cutoff::limits accepts_limit
  after:  none
GAINED   src/lib.rs:1:45  <= -> <
  before: none
  after:  cutoff::limits accepts_limit
```

Keep both inputs to protect both boundaries. Run `cargo kikime diff --base HEAD` again to verify the fix. See the [CLI tests](tests/cli.rs) for an executable example.

## Replaying a bug

Kikime automatically swaps `<` with `<=` and `>` with `>=` in Rust expressions under `src/`. To reproduce a specific bug, save a case such as `.kikime/reject-zero.json` next to your project's `Cargo.toml`.

```json
{
  "file": "src/lib.rs",
  "from": "x >= 0",
  "to": "x >= 1"
}
```

The exact `from` text must occur once in the specified Rust file. Include enough context to distinguish similar expressions. Run a single case by its file stem or use a generated location from the current report.

```sh
cargo kikime check --only reject-zero
cargo kikime check --only src/lib.rs:1:35
```

Commit the case before comparing tests. Location IDs depend on the current source. Named cases work across line moves as long as the text still matches.

## Reading the results

| Finding | Interpretation |
| --- | --- |
| `LOST` | At least one previous test detected the change and all current tests pass. Kikime repeats both observations to confirm the loss. |
| `GAINED` | Only the current tests detect the change. |
| `KILLED` | A current test detects the change. In a comparison, the previous tests detected it too. |
| `SURVIVED` | Every observed test passes with the mutation. Review whether the changed behavior matters. |

Exit code 0 means the measurements completed without a confirmed loss. A surviving mutation by itself does not fail the command. Exit code 1 means at least one confirmed loss. Exit code 2 means the comparison could not be completed, for example because a baseline failed, no tests ran, a build failed, or the test inventory changed under mutation.

`--format json` writes a versioned report to stdout. Each mutation includes its ID, source file, replacement, change and the test names in `before` and `after`. An empty array means no test detected the mutation. A null `before` means `check` did not run a comparison. Check the exit code before consuming a report. Diagnostics go to stderr.

## Scope and limits

- Run only on trusted projects and revisions. Builds and tests execute with your permissions. Temporary copies keep edits out of your checkout but cannot isolate external side effects.
- The project must be self-contained and use regular files. Git-ignored files, Git metadata, external path dependencies, symlinks and multi-package workspaces are outside the supported scope. If the copy has no lockfile, Cargo resolves dependencies once for both runs.
- Kikime uses nextest with default Cargo features, its own profile settings and zero retries. It compares named test failures against a passing baseline. Doctests are outside the report. Unexpected test exits, timeouts and incomplete reports stop the run.
- Candidate selection is syntactic. It skips ordinary inline `#[test]` functions and `#[cfg(test)]` modules. It does not expand macros or resolve all conditional compilation. A surviving change can be equivalent or outside the active build.
- Each mutation runs separately. Start with a small project. Test and source files should stay unchanged while the snapshots are being prepared.

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-targets --locked
```

Integration tests use temporary Git repositories and invoke cargo-nextest on small, dependency-free Rust packages.
