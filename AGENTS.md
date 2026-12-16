# AGENTS.md — rules for contributing to KeyStats

KeyStats is a Windows tray app in Rust (direct Win32 through `windows-sys`, SQLite through
`rusqlite`) that records aggregated keyboard and mouse statistics. Read `README.md` for what it
does and `PLAN.md` for the architecture, the code structure and the decisions behind it.

## Versions and releases

- **A version lives in three files, and all three must change together:**
  - `Cargo.toml`: `version = "X.Y.Z"` (`Cargo.lock` follows on the next build: commit it too);
  - `res/app.rc`, in **4 places**: `FILEVERSION X,Y,Z,0`, `PRODUCTVERSION X,Y,Z,0`,
    `"FileVersion", "X.Y.Z"` and `"ProductVersion", "X.Y.Z"`;
  - `res/app.manifest`: `version="X.Y.Z.0"` in `assemblyIdentity`.

  `cargo test` fails (`app_resources_match_the_crate_version`) if they do not agree.
- **Never reuse a version.** Every published version is a tag `vX.Y.Z` and a GitHub release.
  Installed apps only update to a higher version, so a change that should reach users needs a
  new version number, even a one-line fix.
- **Publishing:** after the version bump is merged into `master`, run `.\release.ps1` on a clean
  `master`. It runs the tests, builds the release and creates the release with `keystats.exe`
  and `keystats.exe.sha256`. Both assets are required: the app refuses an update it cannot
  verify. Publishing is done by the maintainer; do not run `release.ps1` or create releases or
  tags unless asked.
- The repository must stay **public**: the app reads `releases/latest` without a token.

## Git, commits and pull requests

- Never commit to `master` directly. Branch from an up-to-date `master` and open a pull request;
  the maintainer reviews and merges.
- **No AI attribution:** no `Co-Authored-By:` lines for an AI and no "Generated with …" footer
  in commits or pull request descriptions.
- Commit messages in English: a short summary line, then a blank line and a few `-` bullets
  with what changed and why (see `git log`). Split unrelated changes into separate commits.
- Pull request description: a **Summary** and a **Testing** section. In Testing, say what was
  actually run and what was not tested (for example, the UI not checked on screen).
- The working tree uses CRLF (`core.autocrlf = true`); keep each file's line endings as they are.

## Building and testing

- Rust may not be on the PATH. The toolchain is in
  `%USERPROFILE%\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin`. Put that **folder** on
  the PATH, not just the full path to `cargo.exe`: the build script (`embed-resource`) runs
  `rustc` by name and fails with "program not found" otherwise.
- Before every commit: `cargo build --release` with no warnings and `cargo test` passing.
- Add unit tests for new logic, in a `#[cfg(test)] mod tests` at the end of the same file.
  Tests that touch the registry, write real files outside the temp folder or need the network
  are `#[ignore]` and listed in `README.md` (Tests).
- **Do not disturb the maintainer's running KeyStats.** Never stop, quit or message the
  installed instance. To try a build, start it with `--db <temp file>` (which skips the
  single-instance check, the update check and the Start menu shortcut), stop only the process
  you started, and delete the temporary database afterwards.

## Language and formats

- Everything is in **English**: UI text, messages, errors, code comments, doc comments, test
  names, README, PLAN.md and commit messages.
- **Exceptions, on purpose:**
  - dates in the UI stay Portuguese: day/month/year (`06/12/2026`, short `06/12`), through
    `ui::format::day`;
  - CSV export stays in the format of Excel with Portuguese regional settings: `;` separator,
    decimal comma, UTF-8 with a BOM; dates in the CSV are ISO (`2026-12-06`);
  - the keyboard drawn in the Keyboard view is the physical PT-PT ISO layout (`layout_pt.rs`);
    its key caps (`Ç`, `º`, `«`…) are not translated.
- Numbers in the UI use `ui::format` (`42,318`, `6.2%`, `1.23 km`, `2.5k`); do not format
  numbers by hand.
- Never store UI text in the database. Values written to it (like the placeholder app names in
  `foreground.rs`) are data: renaming them needs a migration (see below).

## Code

- **No new dependencies without a strong reason.** The app is a single small `.exe` (about
  2 MB). Prefer what Windows already provides through `windows-sys`: WinHTTP for HTTPS,
  `BCryptHash` for hashes, COM interfaces through their vtables. Adding a `windows-sys` feature
  in `Cargo.toml` is fine.
- **Hook callbacks do no work:** they read the event, send it on the channel and return. Anything
  slow there makes Windows remove the hook silently.
- UI state lives in `thread_local!` on the UI thread. Anything slow (network, big files) runs on
  another thread and reports back with a posted window message, like the update check in
  `tray.rs`.
- Every `MessageBoxW` or other modal dialog goes through `ui::modal` (or `ui::ask` / `ui::tell`):
  quitting while a dialog is open used to crash the app.
- Comments explain **why**, not what. Every file starts with a `//!` comment saying what it is
  for.
- Development builds (`cfg!(debug_assertions)`) and `--db` must never change the user's system
  on their own: no automatic update, no Start menu shortcut.

## Database

- Changing the schema or stored values: raise `SCHEMA_VERSION` in `db.rs`, add the migration
  inside the same transaction as the others in `Db::init`, and add a test that opens a database
  file of the previous version and checks the upgrade.
- Settings are rows in the `settings` table with English snake_case keys, read and written
  through methods on `Db` with a sensible default when missing.

## Privacy (non-negotiable)

- Never store what is typed: only aggregated counts. No key sequences, no window titles, no
  text. For applications only the `.exe` name.
- The only network access is the update check against GitHub Releases. No telemetry, no
  statistics leave the PC. Any new network use must be optional and documented in
  `README.md` (Privacy).

## Documentation

- User-visible change (UI, options, tray menu, CSV, command-line options): update `README.md`.
- Every feature or notable change: add a phase to `PLAN.md` (what, why, how it was verified,
  test count) and update its "Code structure" when files are added.
