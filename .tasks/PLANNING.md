# Planning WingDrive

[Roadmap](ROADMAP.md) · [Sprint files](sprints/) · [Task schema](task.schema.json)

## Decide what to start

Use the current sprint's pull order. The first assignment is the highest
ready outcome, followed by one independent task if capacity permits. Count
at most two active non-epic tasks across the project. A lead task can span
multiple windows. Its acceptance test determines completion.

| Order | Decision | Example |
|---|---|---|
| Interrupt | Reproduced data loss, unintended disclosure or unusable upgrade | Stop affected writes, preserve a fixture and document recovery |
| High | Removes a daily blocker or establishes evidence for several dependent tasks | Measure deep scan cost before changing concurrency |
| Medium | Completes a known flow after its prerequisites | Save an Explorer search after its query contract is stable |
| Low | Optional reach, external feasibility or speculative automation | Evaluate a provider with no supported integration yet |

When priorities tie, choose the task with the clearest user impact and the
fewest unresolved dependencies. Prefer a verified improvement on supported
platforms over a new channel with no update path. Record the reason for any
change in the sprint log.

## Read the records

- A milestone identifies an outcome and its exit conditions. The number is
  stable. The phase in the roadmap determines ordering. Independent tracks can run together.
- A parent groups related work. A dependency in `depends_on` is a prerequisite.
  A historical parent can be complete while a new follow-up remains open.
- The sprint field assigns a two-week review window. Only the pull order is
  proposed for execution. Other rows are reserve or earlier deliveries.
  Counts include epics and early deliveries. Do not interpret them as velocity.
- Keep original sprint dates, logs and shipped task records. At a review,
  move unfinished work to its next realistic window and log what remains.
- Use English in planning files. Keep stable task IDs and paths, and include
  the appropriate paper section when a claim comes from the design. A paper
  reference explains intent. Only a test or observed result proves delivery.

## Definition of Ready

Write the user outcome, current implementation, smallest useful change and
explicit exclusions. Check every prerequisite against the current branch.
Describe the starting fixture, action, expected result and failure behavior.
Name any required platform, account or device. If a credential, external
approval or host is unavailable, record the blocker and pick independent work.
Do not use a simulated result to close a real-device criterion.

## Status and evidence

Use `To Do` for queued work. The `partial` tag preserves previous progress
while a task is parked. Keep completed checkboxes, evidence and unresolved
risks. Use `In Progress` only while actively working. When resuming, verify
the latest implementation before reusing older design notes. The outcome
and acceptance test at the top define the current scope. Reconcile older
criteria explicitly and move additional scope to linked follow-ups before
closing. Never discard a failing criterion to make a task pass.

## Definition of Done

1. Check every acceptance item and attach the revision, environment, command,
   expected and observed results, failures and remaining limits. Link an
   artifact or regression test. Keep credentials and personal paths out.
2. Exercise interruption and recovery for writes. Compare digests and item
   sets, including a repeated operation. For interface changes verify keyboard,
   localization, narrow layouts and native behavior where claimed.
3. For performance claims report dataset, build profile, hardware, cache state,
   sample count, baseline and distribution. For releases verify the published
   checksums, update feed and actual install channel. A CI build alone cannot
   establish publication or successful upgrade.
4. Run relevant formatting, Clippy and type checks. Merge the tested revision
   into main. Mark Done with the merge reference and update the sprint log.
   State any unavailable checks explicitly.

## Review every two weeks

Demonstrate the goal using the sprint fixture. Publish the result, failed
assumptions and one decision for the next window. Split oversized work by
a user-visible outcome. Recheck blocked items and keep the active limit
when carrying work forward. Rebuild generated tables and run the strict
board check after changes.

## Board

`just board` opens the board at <http://127.0.0.1:7357>: To Do, In Progress and Done columns for the
current sprint, drag between columns, filters by sprint, milestone and epic, progress per sprint and
per milestone, and editing of each task's status, sprint and checklist. Agents use the same board
through the `wingdrive-board` MCP server (`.mcp.json`). Both edit the files here, so the `.md` stays
the source of truth. Details in [tools/board/README.md](../tools/board/README.md).

The **Board** table (in each sprint) and the **Progress** table (in the roadmap) are generated from
the front matter between `<!-- board:begin … -->` markers. Do not edit them by hand: `just
board-sync` rebuilds them, and CI fails when they are stale. The rest of the sprint (goal,
commitment order, log, review and retro) is written by hand.

## Commands

```bash
just board-check                                                 # broken references, WIP, tables
just board-sync                                                  # rebuilds the generated tables
cargo run --bin task-validator -- list --milestone M1            # milestone scope
cargo run --bin task-validator -- list --sprint S01              # sprint board
cargo run --bin task-validator -- list --milestone M1 --status "To Do"   # milestone backlog
cargo run --bin task-validator -- validate                       # schema of the staged tasks
```

Planning files (`PLANNING.md`, `ROADMAP.md`, `sprints/SNN.md`) have no hyphen in their names, so
the validator does not treat them as tasks.
