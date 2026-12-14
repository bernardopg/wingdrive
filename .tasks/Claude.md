# Maintaining the WingDrive task board

Start with [planning rules](PLANNING.md), the [roadmap](ROADMAP.md) and the current
[sprint](sprints/). The Markdown files are authoritative. Use the board tools
for routine edits and keep task IDs stable. Write planning records in English.

Use `core/` for the daemon, indexing, storage and search, `interface/` for
desktop and distribution, `mobile/` for mobile clients, `adapters/` for
sources and `testing/` for coverage. Keep existing paths when scope moves.

## Review an existing task

1. Read the outcome, dependencies, current acceptance test and earlier evidence.
2. Locate the implementation and its tests. Reproduce the behavior before
   assuming that an unchecked historical design describes a missing feature.
3. If part of the scope shipped, retain its evidence and isolate what remains.
   Keep inactive work in To Do with the partial tag. Record why it stopped.
4. Attach new evidence to the exact checkbox it proves. A merged pull request
   closes only the criteria it covers. Follow the Definition of Done in PLANNING.md.
5. Log the decision, refresh generated tables and run the commands in the
   [board guide](../tools/board/README.md). Do not edit generated tables manually.
