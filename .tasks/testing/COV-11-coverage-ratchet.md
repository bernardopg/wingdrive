---
id: COV-11
title: "Enforce per-component coverage floors"
status: To Do
assignee: bernardopg
parent: COV-00
priority: High
milestone: M3
sprint: S13
tags: [coverage, testing, ci, partial]
last_updated: 2026-12-22
whitepaper: Section 6.3
depends_on: [COV-01]
---

## Outcome

Read current reports only and make the changed-line calculation explainable in CI.

Prerequisites: [COV-01](../testing/COV-01-baseline-and-inventory.md).

Resume from the evidence below. This work was partially complete in S06 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Replay missing, stale and below-floor fixtures. Verify failure identifies the component and includes the numerator and denominator.

## Engineering notes and existing criteria

## Description

A cobertura precisa de um gate por componente; média global permite esconder regressões do core com testes de utilitários.

## Dependencies

COV-01, COV-05, COV-07, COV-08, COV-10. Escopo, metas e ordem em [README.md](README.md).

## Implementation Steps

- [x] Reusar scripts/coverage-rust.sh, coverage-frontend.sh e coverage-report.py.
- [x] Versionar pisos por componente e medir cobertura das linhas alteradas em código de produção.
- [x] Falhar para relatório ausente/incompleto, denominador inesperadamente menor ou regressão, sem atualizar baseline automaticamente.

## Acceptance Criteria

- [ ] Pisos finais: core 65%, desktop 92% (meta 95%), CLI 75%, interface 60%; linhas de produção alteradas pelo menos 80%.
- [x] Gate testa limites, ausência de dados e diferenças de paths com LCOV sintético.
- [ ] PR executa escopo necessário sem duplicar builds; main publica relatório completo e status por componente.

## Implementação

- `scripts/coverage-floors.json`: pisos versionados por componente, com `min_percent` progressivo, `target_percent` final e `min_lines` para detectar denominador inesperadamente menor. Baseline inicial vem do `summary.json` publicado no branch `badges` (commit `bdf6f6b7a`, 2026-11-22T06:58Z): core 56,7%/92102 linhas, desktop 91,8%/8958, CLI 80,0%/7421, interface 74,0%/7360. Os pisos atuais respeitam o estado atual; os alvos finais ficam registrados como `target_percent`.
- `scripts/coverage-ratchet.py`: gate `check` valida floors contra `summary.json`; falha para summary/floors ausente ou inválido, componente ausente/incompleto, `lines < min_lines`, regressão abaixo do piso e cobertura de linhas de produção alteradas abaixo de 80% quando `--diff-base` e LCOVs são informados. Escreve `ratchet.json` opcional. Nunca atualiza floors automaticamente.
- `scripts/coverage-report.py`: aceita `--floors` opcional e inclui `floor_percent`, `target_percent`, `min_lines` e `floor_status` por componente no `summary.json` e colunas Floor/Status no `summary.md`.
- `.github/workflows/coverage.yml`: `fetch-depth: 0`, passa `--floors` ao report, executa `coverage-ratchet.py` quando frontend e rust tiveram sucesso, inclui `ratchet.json` nos badges/site. O check de linhas alteradas usa `github.event.before` em push.

## Evidence

- 2026-11-22, Linux, branch `test/cov-11-coverage-ratchet`, worktree `/home/bitter/.cache/opencode/wt/cov-11`.
- `python3 -m py_compile scripts/coverage-ratchet.py scripts/coverage-report.py`: OK.
- `python3 -m unittest scripts/tests/test_coverage_ratchet.py`: 17 testes, OK (13,6s). Cobertura sintética de limites, ausência de dados, denominador menor, regressão, parsing/merge de LCOV com paths absolutos/relativos e filtro de testes/gerados, e diff de linhas alteradas com repo temporário.
- Smoke manual do gate com summary sintético baseado no baseline publicado: OK; regressão forçada do core 56,6% < 56,7% falhou; denominador desktop 8000 < 8958 falhou.

## Gaps

- Os pisos finais do critério (core 65%, desktop 100%, CLI 75%, interface 60%) ainda não são todos atingíveis pelo estado atual medido; o arquivo versiona alvo final e piso progressivo atual para não quebrar o gate sem evidência de cobertura.
- O gate de linhas alteradas considera linhas presentes nos registros DA do LCOV. Arquivos de produção alterados sem entrada no LCOV não são contados como instrumentados; isso evita falso positivo, mas pode subestimar lacunas quando a coleta não instrumenta o arquivo.
- O workflow de coverage continua disparando em push main/schedule/dispatch. O critério "PR executa escopo necessário sem duplicar builds" não foi totalmente implementado porque as coletas Rust/frontend instrumentadas duplicariam builds; falta desenho de escopo por paths/componentes ou reaproveitamento seguro de artefatos.
- Não executei o workflow Coverage completo localmente (custo alto, LLVM/Xvfb/Bun/mobile). A validação local cobriu scripts Python e cenários sintéticos.

## Realignment (2026-11-23)

- PR #499 merged with progressive coverage ratchet (floors/ratchet script/workflow integration). Final AC floors/PR-scope no-duplicate-builds/full workflow E2E validation remain. Remains In Progress.

## Measurement fix (2026-11-29)

- The report counted `#[cfg(test)]` code as covered production code and left out TypeScript files no test imports. Both are fixed (BUGS.md, first entry); floors re-baselined on `a61df8b32` with the new rules: core 59.1%, desktop 89.6%, CLI 74.1%, server 60.9%, shared crates 68.9%, interface 13.2%, TypeScript client 54.0%, other packages 15.2%, mobile 2.6%.
- The changed-line gate now reads `merged.lcov`, so a changed file that no test imports counts as uncovered instead of being skipped. This closes the second gap above for TypeScript; Rust files that no test binary compiles are still skipped.
- `scripts/tests/` runs in the CI "Repository Metadata" job.

## Measurement (2026-12-02)

Coverage run 46778484523 on `main` at `a8cf40e` (2026-12-02): every component is at or above its
floor. Against the final floors: core 66.1% (65%), CLI 78.2% (75%) and changed production lines
91.7% (80%) pass; desktop 89.2% (100%) and interface 54.9% (60%) do not. The core denominator fell
from 95,463 to 83,276 lines on 2026-11-29, when the report stopped counting Rust test code.

## Floors raised 2026-12-03

After Coverage run 47088594187 (`main` at `2dcd3aab9`, 2026-12-03), every component floor in `scripts/coverage-floors.json` sits 0.5 points under its
measured value: core 68.4, desktop 91.2, CLI 77.8, server 76.6, mobile 85.0, shared crates 82.3,
interface 64.6, TypeScript client 92.8, other packages 99.5. The changed-lines check of that run
read 90.2% (1,022 / 1,133). The final floors criterion stays open only for desktop (100%).

After Coverage run 47199506839 (`main` at `188efa157`, 2026-12-03), the floors moved again to 0.5 points under each measurement: core 78.3, CLI 95.0, server
91.2, shared crates 82.8; the others are unchanged (desktop 91.2, mobile 85.0, interface 64.6,
TypeScript client 92.8, other packages 99.5). The final floors criterion stays open only for desktop.

## Changed-line check without code changes (2026-12-04)

The scheduled Coverage run 47280753230 on `main` at `cd0d2c77b` failed with "Changed-line check
found no instrumented production lines". Its base `188efa157` differed only in the 3.13.0 version
bump and JavaScript lockfiles, so there was nothing to measure, and every component was above its
floor. `check_changed_production_lines` now passes such a diff and records
`"skipped": "no instrumented production lines changed"` in `ratchet.json`; the unit test that
expected a failure now expects the skip.

## Publication and floor checks on 2026-12-21

The [replay](../../docs/ci/coverage-inventory.md) reproduced the desktop,
CLI and changed-line regressions on 8e837a836. Comparing rounded percentages
let 9,119/10,000 lines pass a 91.2% minimum. The gate now uses raw counts.
The report step rejected a missing artifact and a stale revision before
publication. The standalone tests also cover empty and truncated files,
digest mismatches and unexpectedly small denominators. The floors remain
unchanged. A new scheduled run is still required to verify publication.

## Shared package pull request gate, 2026-12-21, #764

On c5b1de995 the Linux PR commands ran the shared list once under Bun 1.4.5,
checked each expected LCOV, merged tracked package sources and checked
the revision and floors against 0ad1bf633. Interface covered 31,369/46,177,
ts-client 1,799/1,926 and the remaining packages 6,919/6,921. The changed
line check passed 32/32 against 80%. See scripts/ci-frontend-tests.txt
for the common list used by Windows, Linux and scheduled coverage.

All 72 Python tests passed, including fixtures for a missing shared report,
an uncovered package, a below-floor result and rejection of a partial report
by the full gate. The shared check does not measure Rust or mobile. The
desktop target and complete main publication are still open.

## Release verification, 2026-12-21

Run 50811992818 measured desktop 6,771/7,601, CLI 7,069/7,696 and
changed lines 4,819/6,605. The filtered report missed 146 lines in the
desktop Wingdrop bridge, 162 in location history and 29 in CLI mirrors.
Keep all floors and the full changed-line range.

On Linux x86_64 with Rust 1.100.1, nine focused Tauri tests passed,
including child process protocol errors and preference synchronization.
The file_queries_test review case rejected a changed set of exclusion
patterns and preserved the files. All 23 cli_daemon and cli_process
cases passed after fixing stale binary selection (BUGS.md). They include
two CLI processes in a private network namespace and cancellation of a
mirror preview against a real daemon. These are test results only.
Measure the resulting line counts with the full workflow.

The isolated Bun suites also passed 52 cases for search, mirror review
and shared controls. Their individual LCOV reports covered 412/472 lines
in SearchLibrary, 369/518 in MirrorPanel, 150/150 in NumberStepper and
107/107 in TabBar. These counts describe the focused runs. Only the
combined report measures the component gates.

## Coverage target, 2026-12-22

Owner decision of 2026-12-22: the desktop floor is 92% and its target is 95%. This replaces the earlier 100% target. The floor in `scripts/coverage-floors.json` went from 91.2% to 92.0%.
The older 100% figures above are kept as history. The final floors criterion needs a full run with the new floor before it is checked.
