---
id: COV-03
title: "Cobrir operações de arquivos e prevenção de perda de dados"
status: Done
assignee: bernardopg
parent: COV-00
priority: High
milestone: M3
sprint: S06
tags: [coverage, testing, core]
last_updated: 2026-12-03
---

## Description

Cópia, movimentação, rename, criação e exclusão têm prioridade sobre utilitários sem risco de perda de dados.

## Dependencies

COV-02. Escopo, metas e ordem em [README.md](README.md).

## Implementation Steps

- [x] Criar fixtures temporárias com colisões, arquivos vazios, diretórios e links simbólicos.
- [x] Exercitar overwrite, conflito, destino dentro da origem, cancelamento e falha parcial.
- [x] Verificar checksum, metadados e ausência de remoção da origem em falhas.

## Acceptance Criteria

- [x] Ao menos 80% de linhas nos módulos alterados de core/src/ops/files, com lista explícita de arquivos. (Confirmed by Coverage run 47088594187 (`main` at `2dcd3aab9`, 2026-12-03): 81.4%, 6,285/7,720.)
- [x] Casos de erro e cancelamento confirmam bytes e caminhos preservados.
- [x] LCOV antes/depois com o mesmo conjunto de arquivos e testes no gate normal.

## Evidence

- 2026-11-06: `copy_symlink_test`, `copy_conflict_test`, `delete_strategy_test` (caso novo de
  links) e `app_config_action_test` entram no gate Linux de `scripts/ci-rust.sh`. Cobrem links
  dentro de pastas copiadas e movidas, conflito surgido depois da confirmação, overwrite
  escolhido e renomeação para nome ocupado. Os bugs que acharam estão em [BUGS.md](BUGS.md).
  Ainda faltam arquivos vazios, cancelamento, falha parcial e medição por arquivo de `ops/files`.
- 2026-11-10: `core/tests/copy_failure_test.rs` (14 casos, no gate Linux de `scripts/ci-rust.sh`)
  cobre arquivos e pastas vazios, conteúdo e data de modificação, cancelamento de cópia, de
  sobrescrita e de movimentação, falha de leitura, lote com um arquivo ilegível, pasta com arquivo
  ilegível, pasta com pipe e links selecionados. O cancelamento usa um pipe nomeado alimentado por
  uma thread, para parar o job no meio de um arquivo. Sete bugs corrigidos, em [BUGS.md](BUGS.md).
  Conferido pelo CLI num daemon isolado: `wing file copy --overwrite --method streaming` de um
  arquivo de 300 KB com data de 2017 e de um link quebrado; o destino ficou com os mesmos bytes, a
  data de 2017 e o link.
  Falta a medição LCOV por arquivo de `ops/files`, que decide o critério de 80%.
- 2026-11-22: `core/tests/file_ops_safety_test.rs` (11 casos, adicionado ao gate Linux de
  `scripts/ci-rust.sh`) cobre prevenção de perda de dados em criação/rename/exclusão: criação de
  arquivo vazio, conflito de nome existente, nome de pasta inválido, symlink criado e conflito
  recusado, exclusão permanente de arquivos e diretórios vazios, rejeição de alvo ausente sem tocar
  outros alvos, exclusão permanente de symlink sem tocar o alvo, envio para lixeira em sandbox XDG,
  rename recusado quando o destino já existe e rename bem-sucedido preservando conteúdo. Execução
  direcionada: `CARGO_BUILD_JOBS=2 cargo test -p wing-core --test file_ops_safety_test -- --nocapture`
  => 11 passed, 0 failed. Não houve medição LCOV antes/depois neste ambiente; critério de 80% por
  módulo alterado de `ops/files` permanece pendente e explícito.

- 2026-11-29: `core/tests/files_rpc_e2e_test.rs` (5 casos, no gate Linux de
  `scripts/ci-rust.sh`) chama `RpcServer::execute_json_operation`, o caminho do app, do `wing` e da
  web, com pastas reais indexadas. Cobre `files.copy` com conflito (sem escolha recusa e não toca o
  destino; `Skip`, `AutoModifyName` e `Overwrite` conferidos no disco), `files.delete` com e sem
  `recursive`, `files.rename` com nomes inválidos, `files.undo_history` e `files.undo`,
  `files.unique_to_location` e `search.files` com escopo de location nos três modos e na busca
  vazia (Recents). Quatro bugs corrigidos, em [BUGS.md](BUGS.md): Recents sem extensão nos caminhos,
  busca por location vazando para a biblioteca toda, `unique_to_location` sempre vazio e `recursive:
  false` ignorado. Medição: LCOV de `coverage.yml` em `main` (core 58,0%, 55.385/95.488) unido ao
  `cargo llvm-cov` dos testes novos, no espaço de linhas do CI, com as linhas de arquivos alterados
  mapeadas pelo diff:

  | Arquivo | Antes | Depois |
  |---|---:|---:|
  | `ops/files/delete/action.rs` | 0/46 (0%) | 65/75 (86,7%) |
  | `ops/files/query/unique_to_location.rs` | 0/168 (0%) | 99/169 (58,6%) |
  | `ops/files/copy/action.rs` | 159/369 (43,1%) | 190/369 (51,5%) |
  | `ops/files/undo/mod.rs` | 230/331 (69,5%) | 261/331 (78,9%) |
  | `ops/files/rename/action.rs` | 74/87 (85,1%) | 77/92 (83,7%) |
  | `ops/search/query.rs` | 646/1.135 (56,9%) | 741/1.202 (61,6%) |

  O critério de 80% segue aberto: `unique_to_location.rs` e `copy/action.rs` ficam abaixo.

## Measurement 2026-11-15

Coverage workflow of `main` at `5c7764815` (run 43686539472), `summary.json` on the `badges`
branch and the `coverage-rust` LCOV artifact of the same run:

| Area | Lines |
|---|---|
| Core | 53.7% (48,548 / 90,473) |
| Desktop (Tauri shell and its crates) | 90.7% (7,842 / 8,647) |
| CLI | 65.9% (4,830 / 7,330) |
| Interface (React) | 74.5% (5,159 / 6,925) |
| `core/src/ops/files` | 63.9% (5,901 / 9,234) |
| `core/src/ops/indexing` | 73.7% (6,567 / 8,909) |
| `core/src/infra/db` | 54.6% (3,020 / 5,529) |
| `core/src/domain/addressing` | 76.8% (553 / 720) |
| `core/src/infra/wire` and `infra/api` | 80.3% (1,174 / 1,462) |
| `core/src/infra/job` | 43.1% (1,294 / 2,999) |
| Sync (`service/sync`, `infra/sync`) | 72.5% (5,885 / 8,121) |

The four M3 component goals (core 50%, desktop 75%, CLI 60%, interface 60%) are met on `main`.
Moved to M3 with the rest of the coverage epic, since its open criteria are module goals and gates,
not M2 work.

`core/src/ops/files` is at 63.9% overall; the 80% criterion applies to the changed modules listed in the task.

### Duplicate detection with overlapping roots

The Linux integration test dispatches the duplicate job in four modes. It verifies exact
paths, duplicate counts and potential savings for overlapping folders and a path with
`..`. The instrumented baseline overcounted real files and the corrected run passed.
See [BUGS.md](BUGS.md) and `coverage/goal/after-watchers/duplicate-*.log`.

### File moves through reindexing and watchers

The Linux CI and coverage collector now run the existing move suite against temporary libraries
and directories. It verifies persistent and ephemeral moves, event delivery and identity across
reindexing and filesystem watcher paths. The four move scenarios and two fixture assertions
passed in two serial instrumented runs. Logs are in
`coverage/goal/next/file-move-{baseline,replay}.log`.

## Realignment (2026-11-23)

- PR #506 merged with targeted file-op safety tests (11 passed). AC >=80% altered core/src/ops/files lines not measured; remains In Progress.

## Measurement (2026-12-02)

Coverage run 46778484523 on `main` at `a8cf40e` (2026-12-02): `core/src/ops/files` 73.7% (7,142 /
9,689) at module level. The 80% criterion stays open; it also needs the per-file list.

## Evidence 2026-12-03

Run 46778484523 (`a8cf40e`) covers 7,142 / 9,689 lines of `core/src/ops/files/` counting inline
tests, and 5,311 / 7,851 production lines (67.6%) with the Rust test exclusions of
`scripts/coverage-report.py`.

New cases: browsing (`core/tests/files_rpc/browsing.rs`), filesystem actions
(`core/tests/files_rpc/filesystem.rs`), cloud listing and copies (`files_cloud_delete_test`),
duplicate detection, delete strategies and undo. `file_undo_test` and `files_rpc_e2e_test` join the
serial group of `scripts/ci-rust.sh`. They found five defects, fixed with regression tests (BUGS.md,
2026-12-03): a copy from a content ID failed for files below a location root, a cloud folder listing
returned the folder and its siblings, indexed listings never reported more results, folders first put
links before folders, and changing the permissions of a link failed with an empty error.

Measurement: the seven focused suites (`addressing_contract_test`, `rpc_validation_contract_test`,
`files_rpc_e2e_test`, `files_cloud_delete_test`, `duplicate_detection_test`, `delete_strategy_test`,
`file_undo_test`, 91 tests) ran under `cargo llvm-cov`; their LCOV was merged with the run
46778484523 report mapped onto the current sources (`coverage/cov-03-06/compare.py --production`).
`core/src/ops/files/` reaches **76.8% (6,074 / 7,905)**, below the 80% goal. Remaining gaps:
`copy/strategy.rs` (273 uncovered lines), `copy/database.rs` (182, two private estimate functions
that nothing calls), `copy/action.rs` (180), `query/directory_listing.rs` (173), `copy/job.rs` (135).

## Evidence 2026-12-03 (round 2)

Branch `test/cov-03-06-round2`, from `main` at `cbbe38a18`.

**Dead code removed.** `core/src/ops/files/copy/database.rs` held two private async methods,
`CopyDatabaseQuery::get_path_estimates` and `get_path_estimates_by_device`, and the
`SinglePathEstimate` type that only they returned. A literal search of the repository (tokensave and
`git grep`, all file types) found no caller, no `cfg`-gated use and no macro use; `lib.rs` has
`#![allow(warnings)]`, so the compiler never reported them. The commit
`refactor(core): remove unused copy database helpers` deletes 360 source lines, 180 of them
instrumented and uncovered (the file goes from 30 / 212 to 30 / 32 instrumented lines).
`get_estimates_for_paths`, which the copy job calls, stays.

**New tests.** Unit tests for the copy action builder (sources, options, missing paths, copy into
the source, dangling links, unreadable folders, nil device slugs, confirmation choices), copy and
delete inputs and outputs, create-folder input, diff input defaults, duplicate detection input
conversion, `DirectoryListingQuery::with_options` and the delete router's device count. RPC cases
for media listing on unindexed, cloud, content and sidecar addresses, and a checksum of a file on a
known but unconnected device. One defect fixed with a regression test (BUGS.md, 2026-12-03):
deleting a selection that names another device deleted nothing and reported success.

**Measurement.** `cargo llvm-cov --no-report -p wing-core --lib` with `addressing_contract_test`,
`rpc_validation_contract_test`, `files_rpc_e2e_test`, `files_cloud_delete_test`,
`duplicate_detection_test`, `delete_strategy_test` and `file_undo_test` (1,108 tests, all passed),
then `llvm-cov report --lcov`. The LCOV of run 46778484523 (`a8cf40e`) was mapped onto the current
sources with a line diff and merged with the focused LCOV; lines inside `#[cfg(test)]` items are
dropped as `scripts/coverage-report.py` does. A focused run under-counts lines that other suites
cover, and the denominator is the set of lines the focused run instruments.

| Measurement | `core/src/ops/files/` |
|---|---:|
| Baseline run 46778484523 on the sources before this round | 5,289 / 7,823 (67.6%) |
| PR #661 suites, after the dead-code removal | 6,104 / 7,717 (79.1%) |
| This round | **6,282 / 7,714 (81.4%)** |

Files below 80% after this round: `copy/strategy.rs` 68.1% (273 uncovered lines, mostly the
device-to-device push and pull paths, which need two paired devices), `copy/job.rs` 78.4%,
`copy/action.rs` 75.5%, `delete/strategy.rs` 65.6% (secure delete and remote requests),
`delete/cow.rs` 54.7%, `create_folder/action.rs` 76.5% (cloud folder creation),
`file_checksum.rs` 67.0% (the remote digest exchange), `file_by_path.rs` 77.0%,
`vcs_status.rs` 76.1%, `templates.rs` 61.9%. The per-file table is in `coverage/final-files.txt`
of the worktree (ignored by git).

The 80% criterion is checked on this focused measurement. The criterion "LCOV antes/depois com o
mesmo conjunto de arquivos e testes no gate normal" stays open until a full Coverage run on `main`
includes these tests.

## Full Coverage run 2026-12-03

Coverage run 47088594187 (`main` at `2dcd3aab9`, 2026-12-03) measures `core/src/ops/files` at 81.4% (6,285 / 7,720 lines). The run before this work,
46778484523 on `a8cf40e`, measured 67.6% with the same collector and gate. The denominator fell by
about 100 lines only because unused helpers in `copy/database.rs` were removed (PR #663). The goal
is met; the files still under 80% are listed in the round 2 section above.
