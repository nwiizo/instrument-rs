# Locate an invisible step in a request

When tracing a slow request, a developer needs to see the path from the
endpoint to a dependency before deciding where another span would help.

## v0.2.0

Use the same `--filter-path` expression for a Mermaid graph, a dry run,
automatic edits and the coverage check. Reject an empty match before any
edits. A malformed or non-finite threshold must fail before analysis. Test
the filter against two source files, then verify that the preview leaves
both unchanged.

In `examples/route-demo`, trace `GET /ready` from the Axum handler to
`status`. Add a single span with `--fix --backup --max-fixes 1`, run the
project tests and verify that a second preview proposes no changes.

## Next

Show unresolved method calls separately from direct calls. Add fixtures
with repeated names in different modules and confirm that the graph leaves
an ambiguous edge unresolved before suggesting an edit.
