---
id: COV-04
title: "Cobrir banco, indexação e reconciliação do watcher"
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

Listagens e metadados devem permanecer consistentes quando o filesystem muda durante a indexação.

## Retomada da indexação e eventos de arquivo 2026-11-29

`job_resumption_integration_test` gera 4.800 arquivos, interrompe a indexação Content depois de dois
eventos de progresso em Processing e em Content Identification, reinicia o core e retoma o job. Ao
final confere a contagem de arquivos e que todos têm identidade de conteúdo. Antes da correção o
índice terminava com 3.800 arquivos, e a retomada na identificação deixava 89 sem identidade: as duas
fases tiravam o lote do estado antes de gravá-lo. Ver [BUGS.md](BUGS.md).

`resource_events_test`, `file_structure_test` e `phase_snapshot_test` indexam pastas geradas e
verificam que cada arquivo é anunciado uma vez com o UUID da entrada, que o último anúncio coincide
com a linha da entrada, com a identidade de conteúdo e com a listagem da pasta, e que as fases
relatadas seguem a ordem do indexador. Medição na [COV-05](COV-05-core-jobs-sync.md).

## Regressão de eventos em diretório temporário

O watcher efêmero expirava após criar `document.txt` sob uma raiz temporária com
`.tmp` no nome. O log `coverage/goal/after-sidecars/watchers.log` registra a inscrição
bem-sucedida, a criação e a ausência de eventos. O filtro agora compara o nome da entrada,
e a fixture isola os arquivos sem alterar o `HOME`. Detalhes em [BUGS.md](BUGS.md).
Os 31 testes instrumentados do crate de watcher e as duas suítes de integração passaram.
O boot temporário registrou a criação da configuração padrão e o fallback de identificação
de volumes sem permissão de escrita. A suíte persistente registrou uma colisão concorrente
de MIME, registrada separadamente no histórico de bugs.

Dois escritores de MIME agora reutilizam a mesma linha SQLite. A regressão concorrente e
o replay instrumentado do watcher persistente passaram. O replay criou a configuração
padrão e registrou o fallback de identificação dos volumes protegidos. Também emitiu
uma ocorrência não crítica de `ENOENT` ao calcular o hash do arquivo que o cenário de
extração exclui durante a indexação. O teste confirmou a exclusão. Os logs estão em
`coverage/goal/after-sidecars/mime-fix.log` e `persistent-watcher-mime-fix.log`.
O primeiro build do patch denunciou um delimitador Rust faltante, corrigido antes do replay.
A tentativa com `RETURNING` foi interrompida ao confirmar que o ORM trata zero linhas como
`RecordNotFound`. A versão validada usa a contagem de linhas do insert.



## Dependencies

COV-03. Escopo, metas e ordem em [README.md](README.md).

## Implementation Steps

- [x] Testar migrations em SQLite temporário, rollback e reabertura.
- [x] Testar rename, exclusão, subtree, hidden files, symlinks e reconciliação de UUID.
- [x] Testar eventos duplicados e concorrentes com fixtures limitadas e waits por condição.

## Acceptance Criteria

- [x] Ao menos 70% de linhas nos módulos de indexação e persistência selecionados no inventário.
- [x] Sem fixtures dependentes do checkout, da biblioteca do autor ou de sleeps fixos.
- [x] Segunda execução de indexação não duplica registros nem perde tags.

## Evidence 2026-11-10

Ambiente: Linux x86_64, `rustc 1.99.0 (b940084d7 2026-09-28)`, branch
`t3/cover-core-validation-indexing`, target exclusivo em `$PWD/target`, builds sequenciais com `-j 6`.
Commit desta tranche: `2db175935db6d349ebd59797bd0e7a8ac745354c`, após a tranche COV-06
`b4e1007296f5568e70976b18c3b36ea1873753b4`.

Foram adicionados 12 testes:

| Módulo ou contrato | Novos testes | Casos |
|---|---:|---|
| `infra/db/mod.rs` | 5 | Migrations idempotentes e reabertura, rollback de schema e dados, falha de migration sem mudanças parciais, escritores concorrentes e abertura de banco ausente |
| `ops/indexing/rules.rs`, via `indexing_rules_test.rs` | 7 | Rejeição por diretórios filhos, erros de IO, serialização JSON/MessagePack, globs inválidos, clone do ruler, nomes fora de UTF-8, links e limites das regras Git |

Todos os bancos e diretórios novos são descartáveis. A coordenação dos escritores usa canal
oneshot e timeout, sem sleeps. Nenhum teste novo acessa rede ou lixeira.

| Comando exato | Resultado |
|---|---|
| `CARGO_TARGET_DIR=$PWD/target cargo test --locked -j 6 -p wing-core --test indexing_rules_test` | Antes da correção: 8 aprovados, 2 falhas, 0 ignorados |
| `CARGO_TARGET_DIR=$PWD/target cargo test --locked -j 6 -p wing-core --test addressing_contract_test --test indexing_rules_test --test rpc_validation_contract_test` | Após a correção: regras 10 aprovados, 0 falhas, 0 ignorados; endereçamento 15/0/0 e RPC 5/0/0; build conjunto 4 min 07 s |
| `CARGO_TARGET_DIR=$PWD/target cargo test --locked -j 6 -p wing-core --lib` | 532 aprovados, 0 falhas, 2 ignorados preexistentes; inclui os cinco testes novos de banco; build 4 min 14 s, testes 1,40 s |
| `CARGO_TARGET_DIR=$PWD/target cargo clippy --locked -j 6 -p wing-core -- -D warnings` | Aprovado, código 0; 3 min 42 s |
| `CARGO_TARGET_DIR=$PWD/target cargo fmt --all -- --check` | Aprovado, código 0, nenhuma diferença |

As duas falhas reproduzidas eram a aceitação de uma pasta que deveria ser rejeitada pela regra
de filhos e a conversão de erro de `read_dir` em erro de MessagePack. As correções e seus limites
estão em [BUGS.md](BUGS.md). Nenhum teste novo foi ignorado.

Limites: não houve execução em Windows nem medição LCOV ou de linhas cobertas/instrumentadas;
a meta de 70% permanece sem comprovação. A prioridade foi COV-06 e os gates obrigatórios.
Não foram ampliados nesta tranche os testes de downgrade de migrations, reconciliação de UUID,
watcher com eventos duplicados/concorrentes, preservação de tags na segunda indexação ou
invariantes da closure table após move/rename/delete. A task passou a In Progress com o merge do #359; os critérios seguem abertos até a medição LCOV.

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

Indexing is at 73.7%, above the 70% goal; persistence (`infra/db`) is at 54.6%.

## Evidence 2026-11-19

The Linux Rust gate explicitly enumerates integration suites. Five existing suites were absent from
that list and consequently from the official Rust coverage collector. The gate now runs them.

| Suite | Passed | Behavior exercised |
|---|---:|---|
| `aggregate_sizes_watcher_test` | 3 | Watcher updates to aggregate directory sizes |
| `google_drive_picker_test` | 1 | Drive Picker integration with a local test server |
| `microsoft_integration_test` | 1 | Microsoft integration with a local test server |
| `uuid_reconciliation_test` | 6 | Persistent and ephemeral UUID identity, tags and library isolation |
| `volume_offline_test` | 1 | Per-device offline state |

All 12 passed on Linux with LLVM instrumentation and the collector's Cargo package selection.
The focused run had zero failures, ignored tests or compiler warnings. The full report must be
regenerated before attributing any percentage gain to these suites. The collector now invokes
`cargo llvm-cov show-env --sh` to remove the deprecated `--export-prefix` warning.

### Ponte de eventos Rust e TypeScript

A suíte de cache usa o cliente real por TCP e verifica eventos do watcher depois de
movimentar, renomear e excluir arquivos descartáveis. O primeiro replay registrou quatro
falhas de fixture por interceptar a API privada de assinaturas. Depois de remover essa
interceptação, restaram as duas falhas de movimentação, que preservavam entradas na origem.
A correção encaminha o evento aos dois escopos. Ver [BUGS.md](BUGS.md).

O replay completo da ponte de cache passou seis testes no Linux com LLVM. Outros 15
testes de busca, eventos efêmeros e filtros passaram no mesmo checkout. Os logs
`coverage/goal/after-watchers/typescript-bridge-routing.log` e
`bridge-routing-neighbors.log` não registraram avisos de compilação. As três suítes de
ponte entram no CI Linux e no coletor. As duas configurações passaram no `actionlint`.

### GitHub Actions · promoção de arquivo observada no PR #474

O log completo do job confirmou a entrega do evento e uma inferência de move incorreta por inode.
O teste de watcher deve indexar o arquivo promovido sem mover nem substituir a raiz da localização.
Veja [registro de bugs](BUGS.md#core-reutilização-de-inode-quebrava-a-promoção-de-um-arquivo-no-watcher).

### Offline sidecar recovery

A temporary library fixture verifies sidecar discovery from disk, the ready lookup, database
presence, size updates, local availability after removal and the uninitialized library error.
The instrumented Linux test passed. It hit 365 of 569 lines in `sidecar_manager.rs`. The prior
complete profile hit 20 of 569. These are per-file profiles. The next complete collector measures
the combined core impact. The test requires no external services or media decoder.

## Evidence 2026-11-22

Ambiente: Linux x86_64, `rustc 1.100.0 (0ef1bc386 2026-11-10)`, worktree
`/home/bitter/.cache/opencode/wt/cov-04`, branch `test/cov-04-indexing-db`.

Adicionada suíte de integração `core/tests/indexing_database_reconciliation_test.rs` (4 testes)
e registrada em `scripts/ci-rust.sh` (`core_filesystem_tests`, com `--test-threads=1`).

| Teste | Cobertura |
|---|---|
| `reindex_is_idempotent_and_preserves_user_tags` | Segunda indexação não duplica entradas e preserva UUIDs e tags de usuário |
| `rename_delete_and_subtree_reconcile_database` | Rename/move de diretório, exclusão de subtree, integridade de closure após reconciliação |
| `hidden_files_and_symlinks_are_handled_without_duplicates` | Dotfiles/symlinks indexados sem duplicação e com contagem estável entre reindexações |
| `concurrent_reindex_dispatches_do_not_duplicate_entries` | Dois dispatches de reindex concorrentes aguardados por handle; sem IDs/UUIDs duplicados |

Os testes usam `IndexingHarnessBuilder` com diretórios temporários isolados, sem fixtures do
checkout/biblioteca do autor e sem sleeps fixos (esperas por conclusão de job/handle).

Comandos e resultados:

| Comando | Resultado |
|---|---|
| `cargo test -p wing-core --test indexing_database_reconciliation_test -- --test-threads=1` | 6 passed, 0 failed (4 novos + 2 helpers), 13.10s |
| `TMPDIR=$PWD/target/tmp cargo test -p wing-core --test database_migration_test` | 1 passed, 0 failed; primeira tentativa sem TMPDIR falhou por erro ambiental de I/O em `/tmp` (SQLite code 778), não relacionado à mudança |
| `cargo fmt --all -- --check` | Aprovado após `cargo fmt --all` |

Limites: não rodei a suíte completa de cobertura/LCOV; o critério de 70% para módulos de indexação
e persistência selecionados no inventário permanece aberto e requer medição do coletor. Não executei
`uuid_reconciliation_test` com sucesso neste ambiente por `Disk quota exceeded (os error 122)` ao
criar config de teste (ambiente, não regressão confirmada). Não adicionei teste de watcher de
eventos duplicados em tempo real além do cenário de dispatch concorrente; cobertura de watcher
continua dependendo das suítes existentes (`fs_watcher_test`, `ephemeral_watcher_test`).

## Realignment (2026-11-23)

- PR #507 merged with indexing/database reconciliation tests (6 passed). 70% LCOV criterion and uuid_reconciliation env run still open; remains In Progress.

## Measurement (2026-12-02)

Coverage run 46778484523 on `main` at `a8cf40e` (2026-12-02): `core/src/ops/indexing` 75.9% (6,905 /
9,096), `core/src/service/watcher` 70.7% (130 / 184), `core/src/infra/db` 60.6% (3,293 / 5,436).
Persistence is still below 70%.

## Database coverage work on 2026-12-03

The 60.6% figure above counts every Rust line, inline tests included. With the Rust test exclusions
of `scripts/coverage-report.py`, run 46778484523 (`a8cf40e`) covers 2,667 of 4,810 production lines
in `core/src/infra/db/` (55.45%). The largest gaps were the sync code of the video (216 uncovered
lines), image (200) and audio (172) metadata entities.

New cases, on disposable SQLite libraries through the real migrator:

- `database_migration_test`: the fresh schema and its seed data, media data and links surviving an
  upgrade, and repair of a partially indexed directory tree.
- `database_migration/media_sync.rs`: backfill and apply round trips for image, video and audio
  metadata, and rejection of a field with the wrong type.
- `database_migration/relationships.rs`: collections, collection entries, tag relationships and the
  tag closure through backfill, insert, update and delete, with foreign keys mapped to UUIDs.
- `ephemeral_watcher_test`: unwatching an ephemeral path removes both the OS watch and the index
  registration.

Two defects were fixed (BUGS.md, 2026-12-03): a synced media row with a field of the wrong type
panicked the daemon, and five entities sent rows whose foreign key could not be converted.

Measurement: the new suites ran under `cargo llvm-cov` on this branch (12 + 2 tests pass), and their
LCOV was merged with the run 46778484523 report mapped onto the current sources, then filtered by
`scripts/coverage-report.py`. Result for `core/src/infra/db/`: **70.9% (3,226 / 4,551)**. The
denominator is 259 lines smaller because the media entities now share one field parser instead of
54 copies; the round-trip tests also cover the removed copies. `core/src/ops/indexing` and the
watcher were not remeasured. A Coverage run on `main` confirms the number before the criterion is
checked.

## Full Coverage run 2026-12-03

Coverage run 47088594187 (`main` at `2dcd3aab9`, 2026-12-03):

| Module | Lines covered |
|---|---:|
| `core/src/ops/indexing` | 73.1% (5,705 / 7,800) |
| `core/src/infra/db` | 71.0% (3,227 / 4,545) |
| `core/src/infra/db/migration` | 80.1% (354 / 442) |
| `core/src/infra/db/entities` | 69.7% (2,803 / 4,023) |

Indexing and persistence are both above 70%, so every acceptance criterion is met.

Round 3 (#671). Coverage run 47199506839 (`main` at `188efa157`, 2026-12-03): `core/src/infra/db` 80.3% (3,547 / 4,419), `core/src/ops/indexing` 78.1%
(6,109 / 7,818), `core/src/infra/job` 77.9% (2,180 / 2,800), `core/src/domain` 88.7% (3,606 / 4,067),
`core/src/ops/media` 64.7% (1,728 / 2,671). Eight more defects fixed with regression tests, among them a
panic of persistent indexing through `indexing.index` and synced rows that panicked the apply on a field
of the wrong type (BUGS.md).
