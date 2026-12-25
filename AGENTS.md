# AGENTS.md — grpc-markup

**Status: all seven formats in the contract are implemented.** `MARKDOWN`,
`VTT`, `BOXNOTE`, `DOCLING_JSON`, `HTML`, `ASCIIDOC` and `LATEX` all parse.
`UNIMPLEMENTED` remains the response for any format outside the registry
(there is none today) and for failed sniffs. See `README.md` for what the
server does today and `docs/design.md` for the mappings.

## Read this first, in order

1. This file
2. `proto/ai/pipestream/markup/v1/` — the contract. It is fixed; the
   comments are promises the implementation keeps, not documentation of it.
3. `docs/design.md` — format mappings, projection losses, sniff precedence
4. `README.md` — build, run, wire API, environment

Sibling repos set the conventions this one follows: `grpc-xml` (the same
bidi options+chunks/events protocol, main.rs env knobs, service shape,
tests layout) and `grpc-epub` (the document-fold doctrine: dense local
refs, reciprocal parent/children, `CollectorSource` on every item,
format-prefixed `meta.custom_fields`, an `integrity_errors` checker every
fold test asserts).

## This service

gRPC collector for lightweight text markup, projecting into the gRParse
Document data plane.

- **Language:** Rust (tonic + pulldown-cmark + serde_json). No pandoc, no
  headless browser, no Python.
- **Stack:** One process, format enum on the request, sniff if unspecified.
  Nothing fetched, nothing written to disk, embedded HTML flattened never
  parsed.
- **Stream:** MarkupInfo first, content events in document order, the
  optional Document immediately before ParseStatus, ParseStatus last.
- **Extension point:** one fold module per format plus one entry in
  `parse::REGISTRY`. Do not add per-format branches anywhere else;
  `GetServiceInfo.formats`, dispatch and the `UNIMPLEMENTED` refusals all
  derive from the registry.

## Rules that outrank convenience

- The contract is fixed. A change to `proto/` is a fleet decision, not a
  local one, and the vendored `document.proto` is never edited here.
- Error taxonomy: `INVALID_ARGUMENT` for input the format's own rules
  cannot repair, `UNIMPLEMENTED` for formats outside the build and failed
  sniffs, `RESOURCE_EXHAUSTED` for the byte cap, the admission limit and
  the memory budget, `DEADLINE_EXCEEDED` for stalled uploads and parses
  past their deadline, `INTERNAL` for our own faults. The mapping lives in `service::status_for`
  and nowhere else.
- Warnings aggregate per (code, message) and never fail a parse.
- The sniff never guesses between two candidates. An explicit request wins
  outright; signatures beat heuristics; ambiguity fails closed.
- Fold tests assert `document_fold::integrity_errors` is empty. A fragment
  that fails it corrupts a merged document the fold never sees.
- Fixtures are string literals in the tests. No corpus in git, no fixture
  files on disk, no network in tests.

## Definition of done

ParseMarkup stream over a real socket, seven format folds with golden
fixtures, framing/cap/admission tests, sniff evidence tests, Document fold
integrity per format, buf-lint-clean proto, health+reflection, read-only
image. `cargo fmt --check`, `cargo clippy --all-targets` (no warnings) and
`cargo test` all green.

## Workspace

Checkout path: `/work/main/grpc-services/grpc-markup`.
Commit messages: plain prose, no em dashes (a hook rejects them). Do not
push without being asked.

## Pull requests, reviews and merges

- A draft is work in progress. It gets a compile check and nothing more.
- Every pull request shows its receipts: the tests its author wrote for it, and
  the run in which they passed. A reviewer's `PASS` means that the reviewer
  checked that those tests really exercise the function and its edge cases.
- A pull request with green checks, two real reviews and no open finding goes
  straight into main, and main is merged into `develop` afterwards. It gets the
  whole CI. It needs no new run when its last one is recent and main has hardly
  changed since.
- `develop`, which is based on main, is for changes that need testing together.
- A pull request that is ready is merged into one of the two. Whoever merges it
  closes its issues, with what proves them done. What is found on the way is
  fixed in the same pull request, not put into a follow-up issue.
- The long CI does not run on the way into `develop`. `scripts/ci-plan.sh` lists what runs
  when. Run the tests on your own machine before you call a pull request ready.
- The merged version on `develop` gets two to three review passes, by how
  complex it is, from different reviewers who did not write it. They are posted
  on the pull request from `develop` to main. It is merged with two `PASS`
  verdicts at its head, no unresolved `BLOCK`, and green checks. If main has
  something that `develop` lacks, it is merged into `develop` first. Afterwards
  `develop` is brought up to main.
- Dependency bumps keep the rule that gRParse's `AGENTS.md` gives for them.
- A pull request that breaks `develop` is reverted there, and the rest goes on
  without it.
- Nothing is pushed to main. An urgent fix is a pull request like any other.
- A reviewer may fix a draft, and says so in a comment on it before starting.
- A `BLOCK` means a problem in the code, and the reviewer names it: the file
  and the behaviour that is wrong. CI that has not finished, a reviewer
  standing aside or recusing, and a conflict are not a `BLOCK`.
- A new commit alone does not resolve a `BLOCK`. Its reviewer withdraws it
  with a later `PASS`, or a reviewer of the new head says in the `PASS` that
  the finding is fixed.
- No test is removed or weakened to make any of this pass.
- No script checks these rules in this repository yet. They come before any
  other line in it about pushing to `main` or merging it, here or on Forgejo.
