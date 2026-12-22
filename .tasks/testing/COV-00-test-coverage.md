---
id: COV-00
title: "Close measured coverage gaps on one revision"
status: To Do
assignee: bernardopg
parent: DEV-000
priority: Medium
milestone: M3
sprint: S13
tags: [epic, coverage, testing, core, desktop, cli, partial]
last_updated: 2026-12-22
whitepaper: Section 6.3
---

## Outcome

Coordinate the component inventory, regression tests and report collectors. Keep existing percentage targets and exclusions visible.

Resume from the evidence below. This work was partially complete in S06 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Link reports for all four components from the same merged revision. Missing reports or a failed collector cannot count as passing.

## Engineering notes and existing criteria

## Description

Aumentar a cobertura com testes de comportamento e de recuperação de falhas. O plano usa a
infraestrutura entregue na DEV-006 e prioriza perda de dados, contratos entre clientes e daemon
e regressões do uso diário no desktop. Entregas críticas entram no M2; integração completa e
gates finais fecham no M3. A divisão e os critérios de medição estão em [README.md](README.md).

## Implementation Steps

- [x] [COV-01](COV-01-baseline-and-inventory.md): Medir baseline e inventariar lacunas por componente
- [x] [COV-02](COV-02-contract-regression-tests.md): Adicionar a primeira suíte de regressões de contratos
- [x] [COV-03](COV-03-core-file-operations.md): Cobrir operações de arquivos e prevenção de perda de dados
- [x] [COV-04](COV-04-core-indexing-database.md): Cobrir banco, indexação e reconciliação do watcher
- [x] [COV-05](COV-05-core-jobs-sync.md): Cobrir jobs, checkpoints e sincronização entre dispositivos
- [x] [COV-06](COV-06-core-addressing-rpc.md): Cobrir endereçamento, validação e contratos RPC
- [ ] [COV-07](COV-07-desktop-native.md): Cobrir shell desktop, IPC e segurança do undo
- [x] [COV-08](COV-08-desktop-react.md): Cobrir fluxos do Explorer e sidebar na interface React
- [x] [COV-09](COV-09-cli-unit-contracts.md): Cobrir parsing, configuração e saída do CLI
- [x] [COV-10](COV-10-cli-daemon-integration.md): Testar CLI com daemon isolado e filesystem real
- [ ] [COV-11](COV-11-coverage-ratchet.md): Aplicar metas progressivas e impedir regressão de cobertura
- [ ] [COV-12](COV-12-coverage-final-validation.md): Auditar metas, estabilidade e evidências do épico
- [ ] [COV-13](COV-13-merged-main-coverage-closure.md): S08 carryover: coverage closure on merged-main same-SHA evidence
- [x] [COV-14](COV-14-server.md): Cover the server (`wing-server`), goal 75%
- [x] [COV-15](COV-15-mobile.md): Cover the mobile app, goal 85%
- [x] [COV-16](COV-16-shared-crates.md): Cover the shared Rust crates, goal 75%
- [x] [COV-17](COV-17-ts-client.md): Cover the TypeScript client, goal 90%
- [x] [COV-18](COV-18-other-packages.md): Cover the other frontend packages, goal 100%

## Acceptance Criteria

- [ ] Core com pelo menos 65% de linhas cobertas, desktop 95% e CLI 75% no relatório completo.
- [ ] Interface React compartilhada com pelo menos 60%, medida separadamente do shell desktop.
- [ ] Pelo menos 80% de cobertura nas linhas de produção alteradas, com erros e limites relevantes.
- [ ] Código não instrumentado listado; exclusões justificadas, sem remover arquivos para atingir metas.
- [ ] Todas as filhas Done com evidência, CI aprovado e merge no main conforme PLANNING.md.
- [ ] Limites de runtime e plataformas registrados; cobertura Linux não comprova macOS/Windows.

## Planning review, 2026-12-22

Ticked the children whose task files are Done. [Coverage run 51063379316](https://github.com/bernardopg/wingdrive/actions/runs/51063379316) on `main` at `dc579357f` (3.17.0)
passed the ratchet: core 79.2%, desktop 92.1% (7,042/7,649), CLI 95.2%, server 91.7%, mobile 85.2%.
Owner decision of 2026-12-22: the desktop floor is 92% and its target is 95%. This replaces the earlier 100% target. The desktop is above the floor and below the target.
