# AGENTS.md

Rules for AI coding agents working in this repository. Primary language: Rust.
Optimize for: **correctness, a single source of truth, minimal LOC, type safety.**

---

## Commit attribution

- Never add a generated `Co-authored-by` trailer for a tool, agent, subagent,
  bot, or artificial identity. Never use Dot or an invented identity as an
  author, committer, or co-author. Preserve existing legitimate authorship.
- Require authorization for the existing Git identity used when committing on
  the owner's behalf. Do not set or override `user.name`, `user.email`,
  `GIT_AUTHOR_*`, or `GIT_COMMITTER_*` to invent or impersonate an identity.
- Before any automated commit, run `python3 tools/check_commit_attribution.py identities`
  and `python3 tools/check_commit_attribution.py message <message-file>`. Before
  pushing, inspect complete commit messages and run
  `python3 tools/check_commit_attribution.py range <head> <base>`.
  Do not bypass a hook. A new human co-author trailer requires that person's
  genuine attribution and direct owner review, not automated insertion.
- Hand these rules to every subagent. Subagents must not commit, change Git
  identity, or push unless the owner explicitly authorizes the exact action.

## 0. Before Writing Any Code

1. **Search first.** Before creating any `enum`, `struct`, `trait`, `fn`, constant, or macro, grep the codebase for an existing one that is identical or similar. Reuse or extend it.
2. **Never duplicate a type.** If a similar enum/struct exists, extend it, generalize it (generics, traits), or compose it. Do not create a near-copy.
3. **Read the surrounding module** to match its structure, naming, and conventions.
4. **Prefer deleting code over adding it.** The best change is the one with the fewest lines that fully solves the problem.

---

## 1. Single Source of Truth

- Every concept (type, constant, rule, mapping, config key) is defined **exactly once**.
- Derive everything else from that definition (`impl`, `From`, `TryFrom`, macros, `strum`, build-time generation).
- If the same logic appears twice, extract it. If the same shape appears three times, abstract it (trait, generic, or macro).
- Constants, limits, names, and magic values live in one place and are referenced, never retyped.

---

## 2. Type Safety Over Everything

- **Closed enums instead of strings.** Any value from a known finite set is an `enum`, never a `String`/`&str`. Parse at the boundary with `FromStr`/`TryFrom`, then pass the enum everywhere.
- **Newtypes for domain values** (`UserId(Uuid)`, `Email(String)`) instead of bare primitives.
- **Make illegal states unrepresentable.** Use enums with data, `NonZero*`, builders, and typestate where it removes runtime checks.
- **No stringly-typed APIs.** No `HashMap<String, String>` for structured data. Define a struct.
- Prefer `Option`/`Result` and exhaustive `match`. Avoid wildcard `_` arms on domain enums so new variants force compile errors.
- No panicking code in non-test code. See section 14.

---

## 3. JSON and Serde: Strictly Limited

- **Do not use JSON, `serde_json::Value`, or `json!` unless strictly necessary** (e.g. an external API or file format that mandates it).
- Never use `Value` as an internal data model. Model data with concrete structs and enums.
- Do not reach for `serde` by default. Do not add `Serialize`/`Deserialize` derives "just in case."
- For internal persistence, IPC, and caching, prefer typed, purpose-built representations.
- `schemars` is allowed only on types that already cross a JSON boundary, and only to generate schemas and docs (section 15).
- When serialization is truly required, confine it to a thin boundary layer (one module). Domain types stay free of serialization concerns where practical, and the rest of the code never sees raw JSON.
- Where a wire format is open-ended (a vendor's own object), one documented remainder variant is the honest model: an enum of structs plus `Vendor(Value)`, never `Value` for a field whose shapes are known.

---

## 4. Abstraction: Traits and Macros

- **Use traits** to model shared behavior, replace repeated `match` blocks, and enable static dispatch. Prefer generics + trait bounds; use `dyn Trait` only when runtime polymorphism is needed.
- **Use macros** (`macro_rules!`, derive macros) to eliminate boilerplate: repeated impls, enum/struct mappings, variant tables. A macro that removes 50 lines of repetition is better than 50 lines of copy-paste.
- **Abstract whenever it reduces total LOC and complexity.** Fewer lines is the goal, provided readability holds.
- Do not abstract speculatively. The abstraction must remove real, present duplication or simplify real logic.
- Use standard traits (`From`, `TryFrom`, `Display`, `FromStr`, `Default`, `Iterator`, `AsRef`) before inventing custom ones.

---

## 5. Architecture and Organization

- **Organize by domain, not by technical layer.** Group by feature/concept (`billing/`, `auth/`, `orders/`), each owning its types, logic, and errors. Avoid global `types.rs`, `utils.rs`, `helpers.rs`, `models.rs` dumping grounds.
- **Small files.** Target under ~300 lines per file. Split a file when it holds more than one responsibility. Split large modules into submodules (`mod.rs` or `module.rs` + `module/`).
- **Small functions.** One function, one job. Target under ~40 lines.
- Keep module APIs narrow: default to private, use `pub(crate)` over `pub`, expose a minimal interface.
- Dependencies flow in one direction. No circular dependencies between domains.
- Design for scale: adding a new variant, feature, or domain should touch as few files as possible.

---

## 6. Clean Code and Design Principles

Apply all of: **DRY, KISS, YAGNI, SOLID, Law of Demeter, composition over inheritance, separation of concerns, principle of least surprise.**

- Names reveal intent. No abbreviations, no `data`, `info`, `tmp`, `manager`, `handler` without meaning.
- Prefer iterators and combinators over manual loops when clearer.
- Prefer early returns and `?` over deep nesting.
- Apply design patterns (Builder, Strategy, State/Typestate, Newtype, Visitor, Command) where they simplify. Do not force them.
- No dead code, no commented-out code, no unused imports, no unused dependencies.
- Zero compiler and clippy warnings. Run `cargo fmt` and `cargo clippy --all-targets -- -D warnings`.

---

## 7. Testing

- **Write fewer, higher-value tests.** Do not generate exhaustive test suites. Test behavior and edge cases that matter, not every trivial path.
- No tests for getters, trivial constructors, derives, or things the compiler already guarantees.
- **Unit tests live in the same file** as the code, inside `#[cfg(test)] mod tests { ... }` at the bottom, unless the crate's tests were deliberately moved to `tests/` by domain (this repository's `norte-openai` keeps them there).
- Use `tests/` **only** for true integration tests that exercise the public API across crate boundaries.
- A test that needs a crate's internals uses a deliberate test seam on the public surface, never a `pub(crate)` leak.
- Do not duplicate test setup. Extract shared fixtures/helpers once.
- Use parameterized or table-driven tests instead of copy-pasted cases.
- Types that make invalid states unrepresentable need fewer tests. Prefer the type system over tests.

---

## 8. Documentation and Comments

- **Documentation is mandatory** on every public item (`///`) and every module (`//!`): what it is, what it does, and non-obvious invariants, errors, or panics.
- **Do not over-comment.** No comments that restate the code. Comment only the *why* of non-obvious decisions. A comment that adds no value is removed.
- **Comments describe what the code does now.** Never narrate history or changes:
  - Forbidden: "now uses X", "changed from Y", "fixed bug", "added", "removed", "refactored", "previously", "no longer", "new", "updated", "moved from", "TODO: remove old".
  - Correct: "Returns the first matching entry, or `None` when the list is empty."
- Do not leave change notes in code or docs. Change history belongs in git commits.

---

## 9. Dependencies and Errors

- Add a dependency only when it clearly reduces code or risk. Prefer `std` and what the project already uses.
- Define errors as typed enums (`thiserror` or the project standard). One error type per domain. No `Box<dyn Error>` or `String` errors in library code.
- Propagate with `?`. Add context at domain boundaries.

---

## 10. Make State Explicit

- **No implicit state machines.** Never encode state with combinations of `bool` flags, `Option` fields that must be `Some` together, or status strings. Model it as an `enum` where each variant carries only the data valid in that state.
- Transitions are methods that consume `self` and return the next state (typestate when states are known at compile time, a state enum when they are dynamic). Invalid transitions must not compile or must return a typed error.
- **Parse, don't validate.** Convert raw input into a validated type once at the boundary. Inner code receives types that are already correct and does not re-check.
- **No `bool` parameters** that change behavior. Use a two-variant enum (`Overwrite::Yes`) or separate functions.
- **Group related parameters.** More than ~4 parameters means a struct or builder. Fields that always travel together become one type.
- Time, durations, money, sizes, and units use dedicated types (`Duration`, `Instant`, `Decimal`, newtypes), never bare integers or strings.
- Configuration is a typed struct parsed once at startup and passed down, never read ad hoc from env vars or files deep in the code.

---

## 11. Ownership, Concurrency, and Safety

- **Do not `.clone()` to silence the borrow checker.** Restructure to borrow, use `Cow`, or share with `Arc` when ownership is genuinely shared.
- Accept `&str`, `&[T]`, `impl AsRef<_>`, and `impl IntoIterator` in parameters; return owned types only when needed.
- Avoid `Rc<RefCell<_>>` and `Arc<Mutex<_>>` as a default. Prefer message passing (channels), ownership transfer, or a single owning task.
- Never block inside async code. Never hold a lock across an `.await`.
- No `unsafe` without a `// SAFETY:` comment stating the invariant, and only when no safe alternative exists.
- Use `tracing` (or the project logger) for diagnostics. No `println!`/`dbg!` in committed code.

---

## 12. Scope Discipline

- Make the smallest change that solves the task. Do not refactor, rename, or reformat unrelated code.
- Do not change public APIs, add dependencies, or add new top-level modules without a clear need, and call these out when done.
- Modify existing code in place instead of rewriting files.
- Prefer extending an existing abstraction over introducing a parallel one.
- If requirements are ambiguous or two designs conflict with these rules, ask before building.
- Run `cargo check` frequently while working, not only at the end.

---

## 13. No Legacy Code

- **Change the code, don't preserve the old way.** When something must change, change it and update every caller, test, and doc in the same change. Do not keep the old behavior alive alongside the new one.
- No backward-compatibility shims: no `#[deprecated]` wrappers, no re-exports of old paths, no type aliases for old names, no `serde(alias)` for old fields, no feature flags or config switches that restore old behavior.
- No parallel implementations of the same thing (`foo`/`foo_v2`, `old_`/`new_`, `legacy_`). One concept has one implementation.
- Delete code that has no caller. Do not leave it "just in case."
- Breaking internal APIs is expected and fine. The compiler finds every call site, so fix them all.
- Compatibility is only maintained when explicitly requested for a specific boundary (published API, persisted data). If it seems needed, ask first.

---

## 14. No Panics

- **Never use anything that can panic in non-test code:** `unwrap`, `expect`, `panic!`, `unreachable!`, `todo!`, `unimplemented!`, `assert!`/`assert_eq!` (use `debug_assert!` only for internal invariants that cannot be violated by input).
- Also avoid implicit panics: direct indexing (`v[i]`, `&s[a..b]`), unchecked arithmetic that can overflow or divide by zero, `RefCell` double borrows, and `Duration`/`Instant` subtraction that can underflow.
  - Use `get`, `first`, `split_first`, `checked_*`/`saturating_*`/`wrapping_*` with intent, `try_from`, `let ... else`, and `?`.
- Return a typed error for every failure path. Do not hide a panic behind a comment saying it "can't happen."
- When an invariant seems to justify an `expect`, encode it in the type instead (`NonEmpty`, `NonZero*`, newtypes, enums, parse-don't-validate) so the failure case does not exist.
- Enforce with lints, not goodwill. In the workspace `Cargo.toml`:

```toml
[workspace.lints.clippy]
unwrap_used = "deny"
expect_used = "deny"
panic = "deny"
todo = "deny"
unimplemented = "deny"
unreachable = "deny"
indexing_slicing = "deny"
arithmetic_side_effects = "deny"
```

- Tests may relax these lints (`clippy.toml`: `allow-unwrap-in-tests = true`, `allow-expect-in-tests = true`, `allow-indexing-slicing-in-tests = true`).

---

## 15. Generated Documentation

- **Docs must not need manual edits when code changes.** Anything derivable from the code is generated from the code, never hand-written or hand-copied.
- Never hand-maintain lists, tables, or counts of: enum variants, CLI flags, config keys, environment variables, error codes, routes, feature flags, schemas, supported formats, or version numbers.
- Generate them from the single source of truth using derive/macros (e.g. `strum`, custom derives), `build.rs`, or an `xtask`/script (`cargo xtask gen-docs`). Write the output into the docs between generated-section markers.
- `schemars` is an approved generator when a JSON/serde boundary already exists (config files, external APIs). Derive `JsonSchema` on the boundary types, emit the schema from an `xtask`, and render config and API reference docs from it. Do not add `serde` or JSON to a type only to get a schema. Use `strum` or a custom derive for plain enum and CLI listings.
- **CI verifies freshness:** regenerate in CI and fail on drift (`git diff --exit-code`). A stale generated file fails the build.
- Hand-written docs describe stable concepts, intent, and architecture only. They reference generated sections or code instead of copying values.
- Examples in docs are compiled and tested (rustdoc code blocks and `cargo test --doc`) so they cannot rot.
- Other derived artifacts follow the same rule: JSON schemas, API clients, OpenAPI specs, changelogs, and tables of contents are generated, never edited by hand.
- When adding a new enum, flag, or config option, make sure it flows into the generated docs automatically. If it does not, fix the generator, not the doc.

---

## 16. Tooling Enforces the Rules

- Prefer a failing check over a written rule. If a rule here can be automated, add it to CI.
- Required CI gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo test --doc`, generated-docs freshness (section 15), `cargo deny check` (licenses, advisories, bans), and `cargo machete` (unused dependencies).
- Centralize lints in `[workspace.lints]` and inherit them in every crate with `[lints] workspace = true`.
- **Never silence a problem to make a check pass.** No `#[allow(...)]`, `#[cfg(...)]` hacks, loosened lints, skipped tests, or edited CI config to hide a failure. Fix the cause. If an `#[allow]` is truly justified, it is as narrow as possible and carries a one-line reason.
- Add a CI check for file length (default max ~300 lines) and for duplicated code where a tool is available.
- Keep one command per task (`just`, `cargo xtask`, or Makefile) so agents and humans run the same checks.

---

## 17. API Design

- Follow the Rust API Guidelines: `as_*` (cheap borrow), `to_*` (costly copy), `into_*` (consumes), no `get_` prefix on getters, `new`/`try_new`/`from_*` constructors, `iter`/`iter_mut`/`into_iter`.
- Fields are private by default. Construct through `new`, `TryFrom`, or a builder that guarantees invariants.
- Mark results and builders that must not be ignored with `#[must_use]`.
- Use `#[non_exhaustive]` only on public enums and structs of library crates meant for external consumers. Inside the workspace, matches stay exhaustive.
- Use sealed traits when external implementations must be prevented.
- Derive only the traits that are needed (`Debug`, `Clone`, `PartialEq`, `Eq`, `Hash`, `Copy`, `Default`). Derive `Copy` for small plain types.
- Prefer one clear way to do a thing. Do not provide multiple overlapping constructors or entry points.

---

## 18. Security and Performance

- Secrets never appear in source, logs, `Debug` output, or errors. Wrap them in a dedicated type (`secrecy::SecretString` or a newtype with a redacted `Debug`).
- Treat all external input as hostile. Parse it into types at the boundary and enforce size limits and timeouts.
- No SQL, shell, or path built by string concatenation. Use parameterized queries, typed command builders, and path types.
- **Simple first, then measure.** Do not optimize without a benchmark (`criterion`) or profile showing the need. When optimizing, keep the simple version in git history, not in code.
- Avoid unnecessary allocations and copies in hot paths by borrowing, but never at the cost of clarity elsewhere.
- Use async only for real I/O concurrency. Keep CPU-bound work off async executors.

---

## 19. Agent Workflow

- **Read before writing.** Inspect the relevant modules, existing types, and tests before changing anything.
- **Verify before claiming done.** Run the CI gates from section 16 and report their actual result. Never say something works without running it. If something could not be run, say so.
- Do not delete, weaken, or skip tests to get green. If a test is wrong, fix the test and explain why.
- Keep changes small and reviewable. Do not mix refactors with behavior changes.
- Commit messages use the imperative mood and describe the change (Conventional Commits if the repo uses them). History lives in commits, never in code comments.
- The final report is short: what changed, what was verified, and anything the user must decide. No long recaps of the code.
- If a request conflicts with these rules, state the conflict and ask instead of silently choosing.
- **Never push to `main`.** Not directly, not by force, not as a fast-forward. `main` moves only through a merge the user performs by hand.
- **Branch first.** Every change starts on a new branch off `dev` (for example `feat/<topic>` or `fix/<topic>`). Never commit on `dev` or `main`.
- **Open the pull request against `dev`**, never against `main`. Say so with the branch name and a short summary of the change.
- Pushing to a feature branch and opening that pull request is fine when the user asked for it; merging is the user's decision, so never merge, squash, or enable auto-merge on any branch.

---

## 20. Pre-Submit Checklist

Before finishing, verify:

- [ ] No duplicated enum, struct, constant, or logic. Everything reuses the single source of truth.
- [ ] No `String` where a closed enum belongs.
- [ ] No `serde_json::Value`, `json!`, or gratuitous `serde`.
- [ ] Repetition replaced by traits, generics, or macros where it reduces LOC.
- [ ] Code organized by domain, no oversized files or functions.
- [ ] Unit tests are in-file under `#[cfg(test)]` (or in `tests/` by domain where the crate keeps them there). Test count is minimal and meaningful.
- [ ] Public items documented. Comments describe current behavior only, with no change narration.
- [ ] `cargo fmt` and `cargo clippy -D warnings` pass, and tests pass.
- [ ] State is modeled with enums/typestate, with no bool/Option flag combinations and no bool behavior parameters.
- [ ] No clone-to-appease-borrowck, no unnecessary `Arc<Mutex<_>>`, and every `unsafe` has a `SAFETY` note.
- [ ] The diff touches only what the task requires.
- [ ] No legacy code, shims, aliases, or duplicate old/new paths. All call sites are updated.
- [ ] No `unwrap`, `expect`, `panic!`, indexing, or unchecked arithmetic in non-test code. Panic lints pass.
- [ ] No hand-maintained docs for derivable facts. Generators exist and CI checks freshness.
- [ ] No `#[allow]`, skipped tests, or weakened CI to get green.
- [ ] Public API follows naming conventions, with private fields and `#[must_use]` where needed.
- [ ] No secrets in code or logs, and external input is parsed into types at the boundary.
- [ ] All CI gates were actually run, and the report states the real results.
- [ ] Work happened on a new branch off `dev`, and the pull request targets `dev`, not `main`.
- [ ] Net LOC is as small as it can reasonably be.
