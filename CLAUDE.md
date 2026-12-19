# raptor — agent/contributor guide

A hawkBit-compatible OTA update server in Rust. Start with
`docs/src/concepts/architecture.md` for the layering and request path;
`DESIGN.md` holds the rules for any console or `raptorctl tui` change.

## Done means

- `mise run check` passes (CI also runs the Postgres, S3 and `ui` jobs).
- New behaviour has an integration test in `raptor/tests/it/` (or a unit
  test where that fits); a TUI change is checked with a `TestBackend` test
  like those in `raptor-cli/src/tui/panels.rs`, not only by compiling.
- Anything user-visible has a `changelog.d/` fragment, and the mdbook in
  `docs/src/` is updated for config keys, CLI flags, API or behaviour.
- Console changes that add or drop a Tailwind class commit the regenerated
  `raptor-ui/assets/tailwind.css` (`dx build --package raptor-ui`). CI diffs
  it: a missing class compiles, lints and tests clean but renders wrong.

## Rules the code doesn't show

- **hawkBit compatibility is the contract**: JSON field names, paging
  envelope and error bodies match hawkBit; don't "improve" the wire format.
  Stock DDI clients (SWUpdate, rauc-hawkbit-updater, Zephyr) keep working
  unchanged.
- **New features are opt-in config**: a `raptor.toml` from an earlier release
  keeps working unchanged.
- **Rust floor is 1.98.1** (`rust-version`, set by the Yocto release we ship
  in), though the pinned toolchain is newer. Nothing in CI builds on 1.98.1,
  so don't use language features or std APIs stabilised after it.
- **`raptor-api-types` stays wasm32-compatible**: serde/serde_json only, no
  new dependencies.
- **Integration tests are one binary**: a new `raptor/tests/it/*.rs` file
  needs a `mod` line in `main.rs`, or it never runs.
- **Schema changes**: a new migration in `migration/src/`
  (`mYYYYMMDD_NNNNNN_slug`; never edit an existing one) plus the entity
  change; must work on SQLite and Postgres. A uniquely-named column is a
  named composite index including `tenant`, never the inline `unique_key()`:
  SQLite can't drop that constraint without a table rebuild.
- **Layering**: handlers validate and translate; rules live in `src/domain/`;
  artifact bytes stream through `src/storage/` (addressed by sha256), never
  through the DB.
- **Adding a Management API endpoint**: DTO in `raptor-api-types` with a
  round-trip test in its `tests.rs` → handler and route in the matching
  `raptor/src/api/mgmt/` module → mapping in `mappers.rs` → test in
  `raptor/tests/it/mgmt_<feature>.rs` → `docs/src/reference/management-api.md`
  and the relevant guide.
- **CHANGELOG**: don't edit `CHANGELOG.md` directly; add one file per bullet
  to `changelog.d/` (`<issue>-<slug>.<added|changed|fixed>.md`, see its
  README), one line per change with its issue number. Anything an operator
  must act on before upgrading goes in `changed` with the remedy. Prose and
  reasoning go in the GitHub release, not here. At release,
  `mise run changelog <version>` folds the fragments in; the version is the
  next patch (1.4.0 is reserved for a milestone).
- **Non-trivial features start as an OpenSpec change** (the `openspec-*`
  skills, or the `openspec` CLI pinned in `mise.toml`); run
  `openspec validate --strict`, and archive the change once merged so
  `openspec/specs/` stays current. The code wins if a spec disagrees.
- A new crate needs `[lints] workspace = true`. `unwrap_used` is on: outside
  tests, use `expect("why it can't fail")` or return the error.
- No coverage gate: don't add tests only to raise the number.

## Commands

Tools are pinned in `mise.toml` (`mise install` once); CI runs the same tasks,
so bump a tool there, not in workflow YAML. `mise tasks` lists them.

```sh
mise run check   # lint + wasm clippy + tests
cargo test -p raptor --features otel --test telemetry   # otel-gated test
mise run test-pg   # Postgres suite in a throwaway container (needs Docker)
mise run test-s3   # S3 suite against a throwaway RustFS bucket (needs Docker)
# Against your own S3 store: needs a `raptor-test` bucket; keys default to testkey/testsecret
# (override with TEST_S3_ACCESS_KEY / TEST_S3_SECRET_KEY)
TEST_S3_ENDPOINT=http://localhost:9000 cargo nextest run -p raptor --run-ignored all
```

`dioxus-cli` in `mise.toml` must equal raptor-ui's `dioxus = "=0.7.10"`; bump
both together. To iterate on the console, run `dx serve --package raptor-ui`
beside `cargo run -- serve --config raptor.toml`
([proxy setup, `--hotpatch` caveat](docs/src/guides/web-console.md#developing-the-console)).
For an `embed-ui` build: `mise run ui`, then
`cargo build --release --features embed-ui`.

## Hooks

`.claude/settings.json` runs `cargo fmt --all` after each edit, and
`.claude/hooks/lint-on-stop.sh` runs `mise run lint` before Claude finishes
whenever Rust files differ from `origin/main`, sending a failure back to fix. It also denies
reading `raptor.toml`, the untracked local config that may hold tokens.
