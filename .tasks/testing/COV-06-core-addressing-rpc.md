---
id: COV-06
title: "Cobrir endereçamento, validação e contratos RPC"
status: Done
assignee: bernardopg
parent: COV-00
priority: High
milestone: M3
sprint: S06
tags: [coverage, testing, core]
last_updated: 2026-12-04
---

## Description

Caminhos locais, remotos e de conteúdo e o registro Wire sustentam operações usadas por todos os clientes.

## Dependencies

COV-02. Escopo, metas e ordem em [README.md](README.md).

## Implementation Steps

- [x] Cobrir WingPath e batches, URIs inválidas, Unicode e resolução sem seguir links.
- [x] Testar registro de queries/actions e erros de método, payload e biblioteca ausente.
- [x] Testar formatos públicos consumidos pelo ts-client sem redefinir tipos.

## Acceptance Criteria

- [x] Ao menos 85% de linhas nos módulos selecionados de endereçamento e validação. (Confirmed by Coverage run 47088594187 (`main` at `2dcd3aab9`, 2026-12-03): addressing 92.7%, wire 95.8%, `infra/api` 95.4%.)
- [x] Erros de protocolo e de domínio mantêm códigos e payloads esperados. (2026-12-04: fixture compartilhado `packages/ts-client/src/__fixtures__/daemon-errors.json`; ver seção abaixo.)
- [x] Tipos públicos continuam atuais após generate_typescript_types. (`check_generated_types` em `scripts/ci-rust.sh` regenera os tipos e falha o job Rust com qualquer diferença em `packages/ts-client/src/generated`; pegou tipos desatualizados no PR #681 antes do merge.)

## Tags e volumes pelo RPC 2026-11-29

`tags_rpc_e2e_test` indexa três arquivos e chama `tags.create`, `tags.search`, `tags.by_id`,
`tags.apply`, `tags.unapply`, `tags.delete`, `tags.children`, `tags.ancestors` e `files.by_tag` pelo
`RpcServer::execute_json_operation`. Confere a validação de nome, cor e peso, o filtro de namespace,
a mensagem para arquivos não indexados, a tag por conteúdo nas duas cópias, a hierarquia com
`include_children` e o resultado depois de excluir a tag do meio. `volume_rpc_e2e_test` lista,
atualiza, rastreia e deixa de rastrear volumes com os volumes reais do host e um disco externo
gravado na biblioteca. Os testes acharam quatro bugs na tabela de fechamento das tags e o filtro
`UntrackedOnly`, que listava discos já rastreados. Ver [BUGS.md](BUGS.md).

Medição: LCOV de `coverage.yml` em `13bda2d99` unido a uma execução limpa de `cargo llvm-cov` dos 23
arquivos da [COV-05](COV-05-core-jobs-sync.md) e dos três testes novos, no espaço de linhas do CI.

| Arquivo | Antes (CI) | Depois |
|---|---:|---:|
| `ops/tags/` | 1.408/2.982 (47,2%) | 1.872/2.990 (62,6%) |
| `ops/tags/manager.rs` | 639/1.163 (54,9%) | 711/1.156 (61,5%) |
| `ops/tags/delete/action.rs` | 0/82 (0%) | 61/88 (69,3%) |
| `ops/tags/unapply/action.rs` | 0/104 (0%) | 90/113 (79,6%) |
| `ops/volumes/` | 58/864 (6,7%) | 252/868 (29,0%) |
| `volume/manager.rs` | 586/1.306 (44,9%) | 678/1.311 (51,7%) |

## Evidence 2026-11-10

Ambiente: Linux x86_64, `rustc 1.99.0 (b940084d7 2026-09-28)`, branch
`t3/cover-core-validation-indexing`, target exclusivo em `$PWD/target`, builds sequenciais com `-j 6`.
Commit desta tranche: `b4e1007296f5568e70976b18c3b36ea1873753b4`.
Validação conjunta com COV-04 no commit `2db175935db6d349ebd59797bd0e7a8ac745354c`.

Foram adicionados 31 testes:

| Módulo ou contrato | Novos testes |
|---|---:|
| WingPath, batches, sidecars e provedores de nuvem, em `addressing_contract_test.rs` | 8 |
| `ops/files/rename/validation.rs` | 2 |
| `ops/files/create_entry/mod.rs` | 5 |
| `ops/files/compare.rs` | 4 |
| `infra/api/error.rs` | 2 |
| `infra/api/permissions.rs` | 5 |
| `infra/wire/registry.rs`, incluindo extração de tipos e escopos | 2 |
| Dispatcher, handlers registrados e `files.createFolder`, em `rpc_validation_contract_test.rs` | 3 |

Os casos incluem as 42 combinações de tipo/formato de sidecar, os dez provedores de nuvem,
Unicode, nomes fora de UTF-8 no Unix, links quebrados, conflitos de criação, nomes inválidos,
permissões, payload escalar inválido em cada handler registrado, método desconhecido,
biblioteca não selecionada ou inexistente e formato público dos erros e resultados.
O harness com watcher desativado usa diretório temporário, sem criar fixtures em HOME.
A nova integração RPC está na lista Linux de `scripts/ci-rust.sh`, usada também pela cobertura.

| Comando exato | Resultado |
|---|---|
| `CARGO_TARGET_DIR=$PWD/target cargo fmt --all -- --check` | Aprovado, código 0, nenhuma diferença |
| `CARGO_TARGET_DIR=$PWD/target cargo clippy --locked -j 6 -p wing-core -- -D warnings` | Aprovado, código 0; 3 min 42 s |
| `CARGO_TARGET_DIR=$PWD/target cargo test --locked -j 6 -p wing-core --lib` | 532 aprovados, 0 falhas, 2 ignorados preexistentes; build 4 min 14 s, testes 1,40 s |
| `CARGO_TARGET_DIR=$PWD/target cargo test --locked -j 6 -p wing-core --test addressing_contract_test --test indexing_rules_test --test rpc_validation_contract_test` | Endereçamento 15/0/0, regras 10/0/0, RPC 5/0/0, na ordem aprovados/falhas/ignorados; build 4 min 07 s |
| `CARGO_TARGET_DIR=$PWD/target cargo test --locked -j 6 -p wing-core --test rpc_validation_contract_test` | Reexecução após ampliar o caso de biblioteca ausente: 5 aprovados, 0 falhas, 0 ignorados; build 2,27 s, testes 11,15 s |
| `bash -n scripts/ci-rust.sh` | Aprovado, código 0 |

O arquivo RPC executa três testes novos e dois testes já existentes dos helpers.
Antes das correções, `CARGO_TARGET_DIR=$PWD/target cargo test --locked -j 6 -p wing-core --test addressing_contract_test`
registrou 12 aprovados e 3 falhas: URI de tipo de sidecar ausente, JSON MessagePack e esquema
`cloud`. Os três defeitos foram corrigidos e descritos em [BUGS.md](BUGS.md).
Nenhum teste novo foi ignorado; os dois ignorados da suíte unitária são o benchmark de 100 mil
entradas e a integração S3 já existentes.

Limites: não houve execução em Windows nem medição LCOV ou de linhas cobertas/instrumentadas.
Esta evidência não comprova a meta de 85%. Os formatos dos tipos públicos foram preservados;
`generate_typescript_types` não foi executado. Espaços, tags, permissões de filesystem e
validações de locations ainda precisam de novas tranches. A task passou a In Progress com o merge do #359; os critérios seguem abertos até a medição LCOV.

## Evidence 2026-11-11

Ambiente: Linux x86_64, `rustc 1.99.0`, `cargo-llvm-cov 0.9.1`, branch `test/core-coverage-1`.

Primeira tranche do core rumo a 80% de linhas. A triagem rodou as 42 suítes de `core/tests/` que o
CI não executava; as que passaram e as três novas entraram na lista Linux de `scripts/ci-rust.sh`
depois de três execuções seguidas sem falha.

| Suíte | Situação |
|---|---|
| `file_queries_test` (nova) | 9 testes: `files.media_listing`, `files.by_path`, `files.by_id`, `files.alternate_instances`, `tags.files_by_tag` e resolução de caminho |
| `index_verify_test` (nova) | 3 testes de `indexing.verify`: índice novo, mudanças por fora do índice e pasta fora de location |
| `space_layout_test` (nova) | 2 testes: layout com grupos e itens fixados, reordenação, renomeação, exclusão e erros |
| `file_sync_test` | Falhava em 9 de 10 casos com `no such table: main.entry`; 10/10 após a correção da migração |
| `folder_rename_test`, `copy_progress_test`, `config_persistence_test`, `database_migration_test`, `event_system_test`, `job_shutdown_test`, `normalized_cache_fixtures_test`, `indexing_responder_reindex_test`, `proxy_pairing_protocol_test`, `analyze_events` | Passavam e não rodavam no CI |

Fora do CI, com o motivo: `aggregate_sizes_watcher_test`, `ephemeral_watcher_test`, `fs_watcher_test`
e `file_move_test` passam, mas dependem do watcher e não passaram pelas três rodadas.
`job_resumption_integration_test` depende de tempo (a indexação passou da fase antes da
interrupção). `phase_snapshot_test` e `resource_events_test` exigem `~/Desktop`.
`volume_tracking_test` espera um volume `swap`. `wasm_extension_test` e `wasm_job_execution_test`
carregam um `.wasm` versionado compilado com o módulo de import antigo `spacedrive`; o SDK atual
usa `wingdrive`. `ephemeral_bridge_test` e `typescript_bridge_test` precisam de `node_modules` no
checkout. Os testes de pareamento, cópia e transferência entre dispositivos passam, mas levam cerca
de dois minutos cada; `transitive_sync_backfill_test` estourou o tempo de espera. Esses ficam para
a COV-05.

Bugs corrigidos (detalhes em [BUGS.md](BUGS.md), entradas "Core:"): grupos e itens de Space enviados a outros dispositivos com o ID local do pai, achado na revisão do PR; `has_more` da listagem de mídia
nunca verdadeiro e `_`/`%` tratados como curinga; resolução de caminho sem achar pasta com ponto e
escolhendo location por prefixo de string; `indexing.verify` acusando a própria pasta e os
ancestrais; `tags.files_by_tag` com erro só quando `include_children`; exclusões e reordenações de
Spaces sem sync; item de Space em grupo de outro espaço; item fixado resolvendo o arquivo errado;
`sync_conduit` com chaves estrangeiras para a tabela inexistente `entry`. A revisão do PR também
apontou o placeholder `local` e locations sem volume na resolução de caminho, itens de dois espaços
aceitos juntos na reordenação, exclusão apagada antes do registro de sync, reordenação gravada pela
metade, a pasta verificada fora da comparação do `indexing.verify` e a migração sem transação; todos
foram corrigidos com teste. As suítes novas também entraram em `cargo xtask test-core`.
Inconsistências removidas: `ops::addressing::PathResolver`, alcançável só por `WingPath::resolve`,
que nada chamava; um comentário de documentação de `filters.rs` estava sobre a função errada.

| Comando | Resultado |
|---|---|
| `cargo llvm-cov` com `wing-core --lib` e as suítes de `scripts/ci-rust.sh`, após `cargo llvm-cov clean --workspace` | 821 testes aprovados, 0 falhas |
| Componente `core/` com o filtro de `scripts/coverage-report.py` | 42.582/83.586 linhas (50,9%); o relatório do `main` tem 39.137/83.573 (46,8%) |
| As 14 suítes adicionadas ao CI, três rodadas seguidas | Sem falha |
| `cargo clippy --locked -p wing-core -- -D warnings` | Limpo |
| Testes novos contra o código antigo | `has_more`, curinga de pasta e pasta com ponto falham antes da correção |

Maiores ganhos por arquivo, em linhas: `media_listing.rs` 0 para 277, `files_by_tag.rs` 0 para 233,
`domain/space.rs` 152 para 373, `verify/action.rs` 0 para 210, `service/file_sync/mod.rs` 0 para
165, `file_by_path.rs` 0 para 157, `alternate_instances.rs` 0 para 147, `spaces/get_layout` 0 para 133.

Limites: a medição local não inclui os testes de `wing-server` e dos crates compartilhados que o
workflow de cobertura também roda, então o número do CI pode ser um pouco maior. A replicação dos
Spaces entre dois dispositivos não foi exercitada. Não houve execução em Windows nem `just ci-local`.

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

Addressing is at 76.8%, below the 85% goal.

## Evidence 2026-11-22

Ambiente: Linux x86_64, worktree `/home/bitter/.cache/opencode/wt/cov-06` (branch `test/cov-06-addressing-rpc`, base `origin/main`), `rustc`/cargo do toolchain local. Não houve alteração de tipos públicos; `cargo run --bin generate_typescript_types` não foi executado.

Testes adicionados/ajustados:

| Área | Cobertura adicionada |
|---|---|
| `core/tests/addressing_contract_test.rs` | Casos de URI inválida/Unicode (`content://`, extra em content, scheme desconhecido, sidecar com segmento extra, `local://` vazio), acessores/display de todas as variantes de `WingPath`, estabilidade de `WingPathParseError` display, comportamento de `WingPathBatch` (default, vazio, local/cloud filtering, agrupamento por device), e paridade `from_uri_with_context` com `from_uri` via harness isolado. |
| `core/src/domain/addressing.rs` (módulo de testes) | Display/From de `PathResolutionError` e `WingPathParseError`, `WingPathBatch::default/local_only`, panics de `join` para `Content` e `Sidecar`. |

Comandos executados:

| Comando exato | Resultado |
|---|---|
| `CARGO_TARGET_DIR=$PWD/target cargo test --locked -p wing-core --lib domain::addressing -j 4` | Falhou durante compilação: `rustc` SIGTERM (signal 15) ao compilar `cranelift-codegen` em `target/debug/build/...`; sem resultado de testes. |
| `CARGO_TARGET_DIR=/home/bitter/development/wingdrive/target cargo test --locked -p wing-core --lib domain::addressing -j 4` | Falhou durante compilação: `rustc` SIGTERM (signal 15) ao compilar `wing-core` (lib test build) com target compartilhado; sem resultado de testes. |
| `CARGO_TARGET_DIR=$PWD/target cargo test --locked -p wing-core --test addressing_contract_test` | Falhou durante compilação: `rustc` SIGTERM (signal 15) ao compilar `cranelift-codegen`; sem resultado de testes. |
| `CARGO_TARGET_DIR=/home/bitter/development/wingdrive/target cargo test --locked -p wing-core --test addressing_contract_test -j 2` | Falhou durante compilação: `rustc` SIGTERM (signal 15) ao compilar `wing-core` (test build) com target compartilhado; sem resultado de testes. |
| `cargo fmt -p wing-core` | Aprovado, código 0. |

Lacunas: execução de testes Cargo bloqueada por OOM/SIGTERM no ambiente ao compilar `wing-core`; não foi possível confirmar passagem dos novos testes nem medir cobertura LCOV. Critério de 85% de linhas continua sem comprovação. Registro/erros RPC e formatos públicos já tinham evidência anterior; esta tranche apenas reforça casos de addressing/URI/Unicode/batch sem alterar tipos públicos.

## Evidence 2026-11-29

`core/tests/library_lifecycle_rpc_test.rs` (8 casos, gate Linux) chama pelo
`RpcServer::execute_json_operation` ações e queries que nenhum teste alcançava: `libraries.create`,
`list`, `info`, `rename`, `open` e `delete`, `config.library.get` e `update`,
`locations.validate_path`, `update`, `rescan`, `enable_indexing`, `triggerJob` e `remove`, e o
controle de jobs. Confere mensagens de erro de validação, o config relido após fechar e reabrir a
biblioteca, os dados apagados com `delete_data` e as linhas de locations e entradas. Quatro bugs
corrigidos, em [BUGS.md](BUGS.md).

| Arquivo | Antes | Depois |
|---|---:|---:|
| `ops/locations/validate/query.rs` | 0/134 (0%) | 89/145 (61,4%) |
| `ops/locations/rescan/action.rs` | 0/60 (0%) | 52/60 (86,7%) |
| `ops/locations/remove/action.rs` | 0/37 (0%) | 29/37 (78,4%) |
| `ops/locations/update/action.rs` | 0/70 (0%) | 47/70 (67,1%) |
| `ops/locations/trigger_job/action.rs` | 0/136 (0%) | 60/136 (44,1%) |
| `ops/locations/enable_indexing/action.rs` | 0/133 (0%) | 29/133 (21,8%) |
| `ops/libraries/{create,delete,rename}` | 0/119 (0%) | 121/129 (93,8%) |
| `ops/libraries/open/action.rs` | 0/69 (0%) | 49/69 (71,0%) |
| `ops/config/library/{get,update}.rs` | 0/168 (0%) | 118/168 (70,2%) |
| `library/manager.rs` | 813/1.316 (61,8%) | 834/1.327 (62,8%) |

Mesma medição da COV-05 (LCOV do CI unido ao `cargo llvm-cov` dos testes novos). Somando os dois
testes RPC desta data (`files_rpc_e2e_test`, PR #606, e este), o core estimado vai de 58,0%
(55.385/95.488) para 59,6% (57.036/95.758).

## Realignment (2026-11-23)

- PR #501 merged with addressing/RPC contract tests; DbErr display assertion fixed post-CI. >=85% addressing/validation coverage still unproven. Remains In Progress.

## Measurement (2026-12-02)

Coverage run 46778484523 on `main` at `a8cf40e` (2026-12-02): `core/src/domain/addressing` 84.2%
(585 / 695), `core/src/infra/wire` 96.4% (636 / 660), `core/src/infra/api` 75.8% (601 / 793).
Addressing is one point below 85%.

## Evidence 2026-12-03

With the Rust test exclusions of `scripts/coverage-report.py`, run 46778484523 (`a8cf40e`) covers
397 / 498 production lines of `domain/addressing.rs` (79.7%), 406 / 424 of `infra/wire/` and 372 / 564
of `infra/api/`. The new cases exercise volume identity, content resolution in jobs and the
dispatcher through public entry points; content resolution in jobs now finds files below a location
root (BUGS.md, 2026-12-03).

Measurement, same method as COV-03 (focused suites under `cargo llvm-cov` merged with the run
46778484523 report mapped onto the current sources): `domain/addressing.rs` **92.5% (467 / 505)**,
`infra/wire/` 95.8% (406 / 424), `infra/api/` 67.0% (378 / 564). Addressing and wire pass 85%;
the API layer (middleware, types and context have no test) stays below it, so the criterion stays
open.

## Evidence 2026-12-03 (round 2)

Branch `test/cov-03-06-round2`, from `main` at `cbbe38a18`. Target: `core/src/infra/api` at 80% or
more.

New tests:

- `context.rs`: each `RequestMetadata` constructor (CLI, Swift, internal), metadata added and
  replaced, and a JSON round trip.
- `types.rs`: `ApiSurface` filtering by operation type, lookup by identifier, the current version
  string with and without a pre-release, the feature flags, and the serialized operation type.
- `middleware.rs`: the default `process`, the logging middleware (start, success and failure lines
  with the request ID, captured through a `tracing` subscriber), the metrics middleware (success and
  failure), the rate limiter (passes every request through, as documented in
  `docs/core/api.mdx`) and the pipeline builders and `execute`.
- `error.rs`: the HTTP status of every variant and the conversions from `JobError`, `anyhow::Error`,
  `String` and `&str`.
- `session.rs`: authentication levels of a device session and `with_library`.
- `rpc_validation_contract_test`, `dispatcher_runs_each_operation_kind_and_logs_the_request`: a core
  action through `ApiDispatcher` (unconfirmed reset rejected with `InvalidInput`, confirmed reset
  succeeds, a session without authentication gets 401), a library action that creates a folder, a
  library query and a core query, and the dispatcher's log lines with the request ID.

No defect was found in the API layer.

Measurement, same focused run and method as COV-03 (round 2):

| File | Baseline (run 46778484523) | After |
|---|---:|---:|
| `infra/api/context.rs` | 0 / 34 | 34 / 34 |
| `infra/api/dispatcher.rs` | 112 / 147 | 121 / 147 |
| `infra/api/error.rs` | 48 / 83 | 83 / 83 |
| `infra/api/middleware.rs` | 0 / 46 | 46 / 46 |
| `infra/api/permissions.rs` | 176 / 176 | 176 / 176 |
| `infra/api/session.rs` | 36 / 39 | 39 / 39 |
| `infra/api/types.rs` | 0 / 39 | 39 / 39 |
| **`infra/api/`** | **372 / 564 (66.0%)** | **538 / 564 (95.4%)** |

The 26 uncovered dispatcher lines are the fields of the `tracing` macros in the four generic
`execute_*` methods (the test reads those log lines, so the code runs; the regions stay at zero in
other instantiations), the `permission_layer` accessor, which nothing calls, and the error branch
of `create_base_session`. With addressing at 92.5% and wire at 95.8% (round 1, same method), every
selected module is above 85% in the focused measurement, so the criterion is checked on that basis;
a full Coverage run on `main` still has to confirm it.

## Full Coverage run 2026-12-03

Coverage run 47088594187 (`main` at `2dcd3aab9`, 2026-12-03): `core/src/domain/addressing` 92.7% (467 / 504), `core/src/infra/wire` 95.8% (406 / 424),
`core/src/infra/api` 95.4% (538 / 564). The line goal is met. The criteria on error codes and
payloads and on generated TypeScript types stay open.

Round 3 (#668). Coverage run 47199506839 (`main` at `188efa157`, 2026-12-03): `core/src/ops/tags` 85.2% (2,423 / 2,845), `core/src/ops/search` 80.9%
(1,710 / 2,113), `core/src/ops/locations` 78.4% (1,457 / 1,859); `infra/api` 95.4% and `infra/wire`
95.8% unchanged. Six defects fixed in search, tags, devices and location export (BUGS.md). The criteria
on error codes and generated types stay open.

## Error replies on the wire (2026-12-04)

`packages/ts-client/src/__fixtures__/daemon-errors.json` holds eight bad requests and the exact reply
the daemon sends for each: unknown method, library query and action without a library, a library that is
not open, a payload of the wrong shape, input that fails validation, a resource that does not exist and a
line that is not a request. `error_replies_match_the_client_fixture` (`daemon_rpc_test`) sends each one to
a real `RpcServer` over TCP and compares the reply byte for byte (`WING_UPDATE_ERROR_FIXTURE=1` rewrites
the fixture after an intended change). `daemon-errors.test.ts` feeds the same replies to
`describeDaemonError` and to `WingDriveClient.execute`, so a change on either side fails a test.

Two replies were wrong and are fixed:

- A payload of the wrong shape answered serde's text alone (`invalid type: integer \`5\`, expected a
  string`). `decode_input` now uses `serde_path_to_error` and answers `Invalid input: canonical_name:
  invalid type: ...`, like every other invalid input.
- Deleting a tag that does not exist answered `Action execution failed: Internal error: Failed to delete
  tag: Tag not found` (500). It now answers `Resource not found: tag <id>` (404) through the new
  `ActionError::ResourceNotFound`; `LocationNotFound` and `DeviceNotFound` also map to
  `ResourceNotFound` instead of `ActionExecutionFailed`. `infra/api/error.rs` tests pin the codes.
