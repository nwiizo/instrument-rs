# Changelog

## [0.2.0] - 2026-12-19

First GitHub release.

- Follow direct calls from resolved endpoint handlers and parse multiline
  Axum registrations from Rust syntax.
- Recognize chained HTTP methods, destructured handler parameters and
  calls to functions in parent modules. Count repeated custom matches.
- Apply path filters to analysis, previews, edits and coverage checks.
  Reject empty matches, missing files and invalid thresholds.
- Deduplicate repeated handler registrations and locate existing attributes
  on the actual function. Preview fixes without writing files.
- Preserve existing backups, bound edits across files and skip argument
  recording in generated tracing attributes.

The [walkthrough](CLI_USAGE.md) includes a buildable Axum project.
