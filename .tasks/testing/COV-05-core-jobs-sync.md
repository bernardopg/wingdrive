---
id: COV-05
title: "Cobrir jobs, checkpoints e sincronização entre dispositivos"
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

Retomada e sincronização precisam de evidência sobre recuperação de falhas e consistência, além do caminho feliz.

## Exclusões sincronizadas pelo RPC 2026-11-29

`sync_rpc_e2e_test` usa o harness de dois dispositivos e chama o RPC em Alice. Cria, aplica, remove,
reaplica e exclui uma tag, e deixa de rastrear um volume; cada passo precisa aparecer no banco de
Bob em até 30 segundos. Antes da correção a remoção e a exclusão de tags nunca chegavam a Bob, e
`volumes.untrack` não gravava tombstone nem anunciava a exclusão. Ver [BUGS.md](BUGS.md). O
`TwoDeviceHarness` guarda os cores em `Arc` para chamar o RPC.

Com os 26 arquivos numa execução limpa, o core vai a 59.254/95.463 (62,1%), contra 61,3% só com os
23 da seção abaixo. `service/sync/peer.rs` fica em 1.070/1.938 (55,2%). As linhas de produção
alteradas pela tranche ficam em 84,6%.

## Testes de integração fora do gate 2026-11-29

Vinte e três arquivos de `core/tests/` não estavam em nenhuma lista de `scripts/ci-rust.sh`, então
nem o CI nem o job de cobertura os executavam. Todos entram agora no gate Linux de sistema de
arquivos. Cada um passou três vezes seguidas com o paralelismo padrão, sem `--test-threads=1`
(69 de 69 execuções, Linux, `ddb6b0501` mais este branch).

| Arquivo | Resultado |
|---|---|
| `device_pairing_test`, `device_persistence_test`, `proxy_pairing_test`, `relay_only_pairing_test`, `relay_pairing_test` | Passam; entram no gate. |
| `cross_device_copy_test`, `file_copy_pull_test`, `file_transfer_test`, `file_transfer_with_restart_test` | Passam; entram no gate. |
| `sync_setup_test`, `transitive_sync_backfill_test` | Passam; entram no gate. |
| `volume_detection_test`, `volume_fingerprint_stability_test`, `volume_tracking_with_test_volumes` | Passam; entram no gate. |
| `job_lifecycle_test` | Teste corrigido: esperava a linha `cancelled`, mas `cancel_job` apaga a linha de propósito. |
| `sync_resilience_test` | Teste corrigido: buscava `replay.txt` pelo nome completo (a entrada guarda nome e extensão separados) e reaplicava a entrada como mudança compartilhada, mas `entry` pertence ao dispositivo. Agora reaplica duas vezes o registro que Alice enviou, por `PeerSync::apply_state_change`. |
| `volume_tracking_test` | Teste corrigido: esperava rastrear todo volume de sistema visível; o rastreamento automático vale só para volumes `auto_track_eligible`. |
| `job_resumption_integration_test` | Bug no core: a retomada perdia o lote em processamento e o bloco em identificação de conteúdo. Ver [BUGS.md](BUGS.md). |
| `wasm_extension_test`, `wasm_job_execution_test` | Bug: o `.wasm` versionado era antigo e o SDK ligava o wasm-bindgen. Ver [BUGS.md](BUGS.md). |
| `file_structure_test`, `resource_events_test`, `phase_snapshot_test` | Reescritos: indexavam o Desktop real, dormiam até dois minutos e não verificavam nada. |

Os dez arquivos de vários processos usavam `CargoTestRunner`, que rodava `cargo test --no-run`
para achar o próprio binário. No CI isso resolve outro conjunto de features e recompila a árvore;
na cobertura, compila sem instrumentação. O runner agora reutiliza o executável atual.

Medição: LCOV de `coverage.yml` em `13bda2d99` unido ao `cargo llvm-cov` dos 23 arquivos, no espaço
de linhas do CI, com as linhas de arquivos alterados mapeadas pelo diff. A soma não inclui o ganho
da #607, que entrou depois da medição de referência.

| Escopo | Antes | Depois |
|---|---:|---:|
| Core | 55.193/95.294 (57,9%) | 58.534/95.450 (61,3%) |
| `infra/job/` | 1.544/3.001 (51,4%) | 1.770/3.003 (58,9%) |
| `service/network/` | 3.581/7.807 (45,9%) | 4.363/7.807 (55,9%) |
| `service/network/protocol/pairing/` | 1.037/2.734 (37,9%) | 1.396/2.734 (51,1%) |
| `service/sync/peer.rs` | 1.041/1.938 (53,7%) | 1.062/1.938 (54,8%) |
| `volume/manager.rs` | 586/1.306 (44,9%) | 670/1.306 (51,3%) |
| `ops/files/copy/` | 1.942/3.339 (58,2%) | 2.401/3.339 (71,9%) |
| `infra/extension/` | 78/663 (11,8%) | 288/663 (43,4%) |

As linhas de produção alteradas ficam em 92,9% (`coverage-ratchet.py changed-lines`). Localmente os
23 arquivos somam cerca de 9 minutos; `transitive_sync_backfill_test` responde por 3.

## Controle de jobs pelo RPC 2026-11-29

`core/tests/library_lifecycle_rpc_test.rs::jobs_pause_resume_and_cancel_through_rpc` (gate Linux de
`scripts/ci-rust.sh`, com `--test-threads=1`) indexa 3.000 arquivos por `locations.add` e chama
`jobs.active`, `jobs.pause`, `jobs.list`, `jobs.resume`, `jobs.info` e `jobs.cancel` pelo
`RpcServer::execute_json_operation`. Confere a linha `paused` com `paused_at`, a recusa de pausar
duas vezes e de retomar um job concluído, a conclusão depois de retomar, o cancelamento de um
rescan em execução (linha removida) e as respostas para um id desconhecido. Antes da correção o job
retomado nunca terminava: o executor devolvia o `Interrupted` cru em vez de `Paused` e `resume_job`
não retomava a task. Ver [BUGS.md](BUGS.md).

Medição: LCOV de `coverage.yml` em `main` unido ao `cargo llvm-cov` do teste novo, no espaço de
linhas do CI, com as linhas de arquivos alterados mapeadas pelo diff.

| Arquivo | Antes | Depois |
|---|---:|---:|
| `infra/job/manager.rs` | 825/1.708 (48,3%) | 920/1.715 (53,6%) |
| `infra/job/executor.rs` | 186/288 (64,6%) | 186/296 (62,8%) |
| `ops/jobs/control/{pause,resume,cancel}.rs` | 3/29 cada (10,3%) | 29/29 cada (100%) |
| `ops/jobs/list/query.rs` | 0/37 (0%) | 34/37 (91,9%) |
| `ops/jobs/info/query.rs` | 0/33 (0%) | 30/33 (90,9%) |
| `ops/jobs/active/query.rs` | 0/42 (0%) | 38/42 (90,5%) |

`executor.rs` perde 2 pontos porque a correção acrescenta 8 linhas que o caminho de pausa cobre só
em parte. `core/tests/job_lifecycle_test.rs` continua fora do gate: `cancel_running_job_persists_cancelled_state`
espera a linha `cancelled`, mas `cancel_job` remove a linha.

## Offline backfill evidence 2026-11-19

The Linux gate now runs `file_sync_simple_test` and `sync_backfill_race_test`. The backfill
fixture uses an in-memory transport, disposable core directories and 128 generated files. It
checks the exact file names on both peers after sequential and concurrent indexing and rejects
duplicates. A third case exercises a colliding device slug. The fixture propagates indexing and
backfill errors, bounds the convergence wait and shuts down both cores.

The final instrumented run and its repeat passed all 10 tests with zero failures, ignored tests or
compiler warnings. Merging the two suite profiles into the partial baseline for the unchanged
core source increased covered lines from 47,720/91,497 to 48,165/91,497. For
`core/src/service/sync/`, the partial comparison is 2,462/4,876 to 2,751/4,876. This is an
incremental comparison and the full published component measurement remains separate.
Logs and LCOV are in `coverage/goal/core-sync-backfill-final.log` and
`coverage/goal/core-sync-backfill/`.

## Offline pairing sessions 2026-11-19

An isolated handler fixture creates local session codes, rejects duplicate joins, removes expired
sessions, and checks the selected code through cancellation. The old lookup took the last value
from a hash map. The direct algorithm reproducer found an older code after the third insertion.
See [BUGS.md](BUGS.md) and `coverage/goal/pairing/hash-map-before.log`.

The three instrumented cases passed twice, including the signed exchange between two
temporary registries, persistence on both peers and matching directional keys. The focused
pairing profile exercised 230 lines of the handler, 165 lines on the initiator and 126 on
the joiner. Logs and LCOV are under `coverage/goal/next/pairing/` in the primary checkout.

## Dependencies

COV-04. Escopo, metas e ordem em [README.md](README.md).

### Checkpoints de miniaturas

Os testes do formato MessagePack cobrem retomada sem local, variantes personalizadas e seleção
vazia explícita. Também carregam quatro registros antigos, com local e progresso ausentes,
presentes em conjunto ou presentes isoladamente. O teste de compatibilidade verifica os
parâmetros originais, o progresso e a seleção padrão aplicada quando variantes não foram gravadas.
O diagnóstico e a correção constam no [registro de bugs](BUGS.md#core-checkpoints-de-miniaturas-perdiam-opções-e-podiam-impedir-a-retomada).

O ensaio isolado compilou as estruturas de serialização contra Serde e MessagePack da workspace.
Três casos falharam no código anterior e os quatro passaram com a correção. O ensaio verifica
o formato persistido. A execução da fila de miniaturas e a geração de imagens não fazem parte
dessa medição. Logs em `coverage/goal/next/thumbnail-checkpoint-*.log`.

## Implementation Steps

- [x] Testar retomada de checkpoint, cancelamento, retries, estados terminais e limpeza.
- [x] Cobrir conflitos, desconexão, backfill e idempotência com dois dispositivos temporários.
- [x] Reaproveitar sync_metrics_test, sync_realtime_test e sync_backfill_test.

## 2026-11-22 targeted job/sync coverage

Added isolated tests following existing fixtures/patterns (no external services):

- `core/src/service/sync/retry_queue.rs` unit tests: due-entry exponential backoff, max-retry drop, and due-only selection across devices (4 tests).
- `core/tests/job_lifecycle_test.rs`: cancel a running indexing job persists `Cancelled`; `cleanup_history` removes only old terminal `job_history` rows; terminal completed job rejects resume and reports info (3 tests).
- `core/tests/sync_resilience_test.rs` (TwoDeviceHarnessBuilder, like sync_realtime/sync_metrics): disconnect blocks convergence then fresh post-reconnect changes converge; replaying the same shared change is idempotent with no duplicate rows (2 tests).

Verification attempted in `/home/bitter/.cache/opencode/wt/cov-05` on 2026-11-22:

- `cargo fmt --all` — applied formatting fixes to new tests.
- `CARGO_BUILD_JOBS=2 cargo test -p wing-core retry_queue --lib -- --nocapture` — **not completed**; rustc for `wing-core` lib tests was SIGTERM'd (signal 15) during compilation.
- `CARGO_BUILD_JOBS=1 cargo test -p wing-core --test job_lifecycle_test --no-run` — **not completed**; rustc for `wing-core` was SIGTERM'd (signal 15) during compilation.

Environment note: concurrent rustc/cc1 processes from other worktrees were present on the host (`ps` showed large rustc jobs in cov-04/wt-bitter-ws-cov). I did not kill unrelated processes. Results are unverified locally due memory pressure; CI or a quiet host should run: `cargo test -p wing-core retry_queue --lib` and `cargo test -p wing-core --test job_lifecycle_test --test sync_resilience_test -- --nocapture`.

## Acceptance Criteria

- [x] Ao menos 70% nos módulos selecionados de job/sync com contagens por arquivo.
- [x] Sem operações duplicadas após retomar ou reenviar eventos. (2026-12-04: retomada de cópia, assinatura de eventos durante o fluxo e reaplicação de mudanças; ver seção abaixo.)
- [x] Core atinge pelo menos 65% de linhas no relatório completo, sem reduzir denominador para cumprir a meta.
      (Coverage run 46778484523, `main` at `a8cf40e`, 2026-12-02: 66.1%, 55,077 / 83,276. The
      denominator fell on 2026-11-29 because the report stopped counting Rust test code; no production
      code was excluded, per `scripts/coverage-floors.json`.)

## Job failure diagnostics 2026-11-19

The existing `own_data_location_test` was missing from the Linux gate. Its first instrumented run
logged that the indexer correctly refused the daemon data folder but failed with an empty job
summary message. The isolated rerun disables networking explicitly and records the same failure.
The original test's network startup was incidental and is removed from the fixture. See
[BUGS.md](BUGS.md) for the cause. Logs are retained in `coverage/goal/core-offline-sync.log` and
`coverage/goal/job-failure-before.log`.

The corrected `own_data_location_test` now runs in the Linux gate and verifies the failure
message in the list, details and matching event. LLVM runs of `own_data_location_test`,
`job_shutdown_test`, `copy_failure_test`, `location_remove_jobs_test` and `event_system_test`
passed 25 tests with zero failures, ignored tests or compiler warnings.
The successful run is in `coverage/goal/job-failure-after.log`.

## Manual resume from persisted state

A paused copy row with serialized job state is inserted into a disposable job database.
The test resumes it by ID through JobManager, verifies the copied bytes and checks the
persisted terminal status. It also checks missing-job errors and the refusal to resume
a terminal job. All three instrumented shutdown and resume tests passed on Linux.
See `coverage/goal/next/job-resume-tests.log` in the primary checkout.

## File transfer stream contracts

The instrumented file transfer suite passed 14 tests on Linux, including the new push and
pull cases. The tests run the framed stream handler in memory with temporary files. Push
checks the destination bytes, terminal session and acknowledgment. Pull checks metadata,
chunk order, per-chunk hashes and the final checksum. The log is
`coverage/goal/next/transfer-stream-tests.log` in the primary checkout.

### GitHub Actions · remoção de localização durante indexação

Os PRs #468 e #470 expuseram a corrida de cancelamento em `location_remove_jobs_test`.
O teste exige estado terminal `Cancelled` antes de apagar a localização.
Veja [registro de bugs](BUGS.md#core-remover-uma-localização-retornava-antes-de-o-indexador-parar).

## Realignment (2026-11-23)

- PR #502 merged with job lifecycle/sync resilience tests. Local compile/tests hit SIGTERM under host pressure; coverage not measured. Remains In Progress.

## Measurement (2026-12-02)

Coverage run 46778484523 on `main` at `a8cf40e`: the core component reads 66.1% (55,077 / 83,276).
The core denominator was 95,463 lines before 2026-11-29 and is 83,276 now: on 2026-11-29 the report
stopped counting Rust test code (`scripts/coverage-floors.json`), so the 65% criterion is met. The job and sync modules: `infra/job` 75.4% (2,173 / 2,882), `service/sync` 74.1%
(4,142 / 5,593), `infra/sync` 81.8% (3,164 / 3,867), all above 70% at module level; the criterion
asks for counts per file, which this run does not record.

## Full Coverage run 2026-12-03

Coverage run 47088594187 (`main` at `2dcd3aab9`, 2026-12-03):

| Module | Lines covered |
|---|---:|
| `core/src/infra/job` | 74.7% (2,091 / 2,800) |
| `core/src/service/sync` | 71.3% (3,506 / 4,918) |
| `core/src/infra/sync` | 77.1% (2,284 / 2,962) |

Per file (files with at least 100 instrumented lines):

| File | Lines covered |
|---|---:|
| `core/src/infra/job/manager.rs` | 1,360/1,718 (79.2%) |
| `core/src/infra/job/executor.rs` | 187/285 (65.6%) |
| `core/src/infra/job/handle.rs` | 77/125 (61.6%) |
| `core/src/infra/job/database.rs` | 104/122 (85.2%) |
| `core/src/infra/job/context.rs` | 64/110 (58.2%) |
| `core/src/infra/job/generic_progress.rs` | 86/110 (78.2%) |
| `core/src/service/sync/peer.rs` | 1,224/1,952 (62.7%) |
| `core/src/service/sync/backfill.rs` | 742/1,073 (69.2%) |
| `core/src/service/sync/mod.rs` | 308/463 (66.5%) |
| `core/src/service/sync/metrics/collector.rs` | 320/327 (97.9%) |
| `core/src/service/sync/metrics/snapshot.rs` | 267/269 (99.3%) |
| `core/src/service/sync/activity.rs` | 104/215 (48.4%) |
| `core/src/service/sync/metrics/types.rs` | 148/150 (98.7%) |
| `core/src/service/sync/state.rs` | 93/134 (69.4%) |
| `core/src/service/sync/protocol_handler.rs` | 103/117 (88.0%) |
| `core/src/infra/sync/registry.rs` | 345/461 (74.8%) |
| `core/src/infra/sync/peer_log.rs` | 302/383 (78.9%) |
| `core/src/infra/sync/watermarks.rs` | 245/277 (88.4%) |
| `core/src/infra/sync/fk_mapper.rs` | 197/265 (74.3%) |
| `core/src/infra/sync/checkpoints.rs` | 205/240 (85.4%) |
| `core/src/infra/sync/event_log/logger.rs` | 130/151 (86.1%) |
| `core/src/infra/sync/peer_watermarks.rs` | 129/148 (87.2%) |
| `core/src/infra/sync/config.rs` | 134/137 (97.8%) |
| `core/src/infra/sync/syncable.rs` | 23/134 (17.2%) |
| `core/src/infra/sync/event_log/types.rs` | 101/129 (78.3%) |
| `core/src/infra/sync/transaction.rs` | 60/119 (50.4%) |
| `core/src/infra/sync/event_log/query.rs` | 91/114 (79.8%) |
| `core/src/infra/sync/event_log/aggregator.rs` | 97/106 (91.5%) |
| `core/src/infra/sync/hlc.rs` | 85/100 (85.0%) |

The 70% criterion is met for each module. The criterion on duplicate operations after a resume or a
replayed event stays open: `sync_resilience_test` covers a replayed shared change, but no test yet
covers a resumed job.

Round 3 (#670). Coverage run 47199506839 (`main` at `188efa157`, 2026-12-03): `core/src/service/sync` 80.4% (3,956 / 4,918), `core/src/infra/sync` 89.2%
(2,641 / 2,962), `core/src/service/network` 75.2% (6,514 / 8,661), `core/src/ops/network` 73.2%
(873 / 1,193), `core/src/service/file_sync` 87.4% (795 / 910). Two defects fixed: the remote delete
handler panicked on every request, and a network fingerprint did not verify against its own identity.
The criterion on duplicate operations after a resume stays open. `proxy_pairing_test` and
`transitive_sync_backfill_test` failed intermittently in CI during this round (also on `main`) and
passed locally in the CI order; they need their own follow-up.

## No duplicate operations after resume or resend (2026-12-04)

- **Resumed copy.** `a_resumed_copy_does_not_copy_finished_sources_again` (`job_shutdown_test`) resumes a
  persisted `FileCopyJob` with overwrite on and the first source marked done. The destination keeps the
  file the first run wrote (edited since), the second source is copied, and no other file (such as an
  undo backup) appears.
- **Events resent to new subscribers.** `subscribers_joining_mid_stream_get_each_event_once_in_order`
  (`daemon_rpc_test`) streams 1,500 events while 24 clients subscribe at spread points, and checks that
  each one gets every event once, in order, without gaps. It found a bug: the broadcaster buffered an
  event before it looked up the subscribers, and a subscriber read the buffer before it registered, so an
  event in that window arrived twice or not at all, and replayed events could follow newer live ones.
  With the code before the fix the test failed 4 of 5 runs ("got events out of order"); with the fix
  (buffer and broadcast under the connections lock, replay and register under its write lock) it passed
  8 of 8.
- **Resent sync changes.** Already covered: `state_change_replay_is_idempotent` (`sync_resilience_test`)
  applies the same record twice, and `sync_backfill_race_test` rejects duplicate files after concurrent
  backfill; indexing resumption counts the files after each interruption point
  (`job_resumption_integration_test`, `verify_index`).
