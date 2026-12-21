---
id: COV-08
title: "Exercise Explorer and sidebar behavior through React"
status: In Progress
assignee: bernardopg
parent: COV-00
priority: Medium
milestone: M3
sprint: S13
tags: [coverage, testing, desktop, partial]
last_updated: 2026-12-21
whitepaper: Section 6.3
depends_on: [COV-01]
---

## Outcome

Mount the real components with isolated client data, including delayed responses and both locales.

Prerequisites: [COV-01](../testing/COV-01-baseline-and-inventory.md).

Resume from the evidence below. This work was partially complete in S06 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Check keyboard navigation, stale selections and error recovery. Publish the interface report against the 60% target.

## Engineering notes and existing criteria

## Description

A interface compartilhada aparece em outro componente do relatório e precisa de meta própria para evitar lacunas no desktop.

## Dependencies

COV-02. Escopo, metas e ordem em [README.md](README.md).

## Implementation Steps

- [x] Cobrir seleção, expansão, navegação, busca, filtros e eventos que invalidam queries.
- [x] Testar copiar/recortar/colar, confirmação de exclusão e erros no nível de hooks; restauração de foco segue coberta pelos testes existentes de seleção/foco, sem smoke novo.
- [x] Validar labels acessíveis e catálogos en/pt; executar testes com mocks isolados por processo.

## Acceptance Criteria

- [x] Interface packages/interface atinge pelo menos 60% das linhas instrumentadas.
- [x] Módulos alterados alcançam 80% e testes verificam interações visíveis, não somente snapshots.
- [x] Smoke de Explorer/sidebar usa web UI e daemon isolado; testes nativos ficam com COV-07.

## Evidence

### 2026-12-21, #764, Linux x86_64 and Bun 1.4.5

On 0ad1bf633, the sidebar folder tree had zero tab stops. ArrowLeft could
not collapse Computer. The new FolderTree.test.tsx covers both locales,
selection after navigation, arrow keys, Home, End, Space, Enter, pointer
activation and a new tab. SelectionContext.test.tsx clears stale selection
on library changes. The missing-directory alert survived a refetch and
returned to Overview in scripts/release/explorer.cjs.

scripts/coverage-frontend.sh and scripts/coverage-report.py measured
31,320/46,147 interface lines before and 31,369/46,177 after (67.9%,
target 60%). FolderTree.tsx rose from 209/231 to 258/261. The full
frontend collector ran 162 isolated files plus mobile, with 1,312 passes,
no failures and one private Wingbot skip. Both runs logged 23 React act
warnings, five unsupported stylesheet loads and one missing canvas context
in DOM fixtures, plus 19 simulated errors and four malformed JSON exceptions.
The new tree suite produced no warnings.

The web build used the isolated 3.16.1 Linux server and Chromium. An RPC-only
proxy missed the move completion event. Forwarding /events as well restored
the flow. With coverage running concurrently the tab median was 89.6 ms.
The standalone smoke passed at 68.6 ms (75 ms budget, 100 switches, 15 tabs)
with 10,003 items and 61 mounted grid rows. All six expected RPC errors
were classified. The local server logged one new configuration, 13 closed
task channels and a separate volume initialization failure from a disconnected
FUSE mount (BUGS.md). The browser test passed without volume enumeration.
The production web build warned about chunks larger than 500 kB.

### 2026-11-14, branch `fix/m2-close`

Base publicada no `main` (`1e740bf87`, workflow Coverage de 2026-11-14 04:09 UTC, artefato
`coverage-frontend` do run 43548918211): interface 3.101/6.904 linhas (44,9%), 73 arquivos. Os
maiores déficits eram `routes/explorer/context.tsx` (743 linhas sem cobertura),
`components/TabManager/TabManagerContext.tsx` (659) e `routes/explorer/SelectionContext.tsx` (420).

Testes novos, cada um no seu processo como o CI roda (`scripts/coverage-frontend.sh`), com os hooks de
dados mockados por `mock.module` e as exportações reais preservadas:

- `routes/explorer/context.test.tsx`: navegação por caminho e view, voltar/avançar pelo histórico da
  aba, publicação dos arquivos da view atual, filtro por pasta, pasta operacional na view em colunas,
  ordenação com inversão de direção, modos busca/recentes/tag/filtrado, painéis e Quick Preview.
- `components/TabManager/TabManagerContext.test.tsx`: criar, alternar, reordenar, fechar e reabrir
  abas com o estado do Explorer, seleção por aba com remapeamento de UUID e troca de biblioteca,
  painel duplo, persistência e rejeição de estado salvo inválido.
- `routes/explorer/SelectionContext.test.tsx`: seleção simples, múltipla e por intervalo, foco por
  teclado, sincronização com a plataforma só na aba ativa, renomear (sucesso, nome igual, falha com
  retry de administrador) e restauração a partir da listagem.
- Hooks e utilitários: `useClipboard`, `useTheme`, `useUndo`, `useWaitForJob`, listener e helpers de
  plataforma dos atalhos, `wingPathParam`, `deriveTitle` e `explorer/utils`.

Medição local com o mesmo script e o mesmo relatório (bun local): interface 4.923/6.010 linhas
(81,9%), os mesmos 73 arquivos. Os módulos-alvo ficaram entre 89% e 100%. O total de linhas
instrumentadas difere do CI por versão do bun; o número oficial é o do workflow Coverage após o merge.

Falta: copiar/recortar/colar e exclusão pela UI, labels acessíveis e catálogos en/pt, e o smoke de
Explorer/sidebar com web UI e daemon isolado. Maiores déficits restantes: `TabBar.tsx`,
`WebContextMenuContext.tsx`, `useContextMenu.ts` e `IntegrationsSettings.tsx`.

### 2026-11-22, branch `test/cov-08-desktop-react`

Adicionados testes de hooks do Explorer focados nos fluxos de clipboard e exclusão, com mocks
isolados por processo (mesmo padrão `mock.module` + `GlobalRegistrator` dos testes existentes):

- `packages/interface/src/routes/explorer/hooks/usePasteFiles.test.tsx`: ignora destino vazio ou
  clipboard vazio, abre operação copy/move conforme clipboard, marca `confirmOnlyOnConflict`, limpa
  clipboard de cut após conclusão e reporta erros de leitura/finalização.
- `packages/interface/src/routes/explorer/hooks/useDeleteFiles.test.tsx`: ignora seleção vazia,
  mutação pendente e alvos virtuais; confirmação cancela sem mutar; confirmação executa delete,
  refaz listagens, reporta sucesso e registra undo journalado para lixo local; delete permanente e
  cloud-only não registram undo; falha parcial reporta outcome; exceção reporta erro com retry de
  administrador para caminhos locais.
- `packages/interface/src/i18n/catalogParity.test.ts`: verifica pastas `en`/`pt`, chaves idênticas
  por namespace e valores não vazios em todos os catálogos.

CI: adicionados os três arquivos em `.github/workflows/ci.yml` para execução por processo.

Verificação local (worktree `/home/bitter/.cache/opencode/wt/cov-08`, `bun install` no worktree):

- `bun test packages/interface/src/routes/explorer/hooks/usePasteFiles.test.tsx packages/interface/src/routes/explorer/hooks/useDeleteFiles.test.tsx packages/interface/src/i18n/catalogParity.test.ts` — 16 pass, 0 fail.
- `cd packages/interface && bun run typecheck` (`bun check`) — 388 arquivos, sem erros de tipo.

Lacunas restantes: sem teste novo de keyboard copy/cut/delete no `useExplorerKeyboard`; sem asserções
dedicadas de labels acessíveis/ARIA nos fluxos Explorer/sidebar; sem smoke com web UI + daemon
isolado; cobertura de linhas dos módulos alterados não medida nesta execução.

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

The interface is at 74.5%.

### GitHub Actions · recuperação de caminho ausente no Explorer

No PR #468, o alerta do caminho ausente apareceu, mas o botão de voltar à visão
geral saiu do DOM durante o clique. O smoke reutilizava a sessão do benchmark de
15 abas. Execute a recuperação em um contexto de navegador novo para testar o
link direto e o botão sem depender dos dados persistidos pelo benchmark.

## Measurement 2026-12-03

Local run of `scripts/coverage-frontend.sh` and `scripts/coverage-report.py` on the branch
`test/cov-08-17-18-frontend` rebased on `main` at `b30216ec1` (Bun 1.4.5), the same collector as the
Coverage workflow:

| Component | Coverage run 46778484523 (`a8cf40e`) | This branch |
|---|---|---|
| Interface (React) | 54.9% (23,515 / 42,848) | 64.4% (27,698 / 43,031) |
| TypeScript client | 86.1% (1,595 / 1,853) | 93.3% (1,727 / 1,852) |
| Other packages | 99.4% (6,754 / 6,796) | 100% (6,798 / 6,798) |

The interface passes the 60% goal of this task again with the 2026-11-29 denominator (files that no
test imports count); the 65% target in `scripts/coverage-floors.json` is 0.6 points away. New suites:
`GeneralSettings`, `DndProvider`, `FilePickerBar`, `PdfViewer`, `MeshViewer`, `TerminalPanel`,
`VoiceOverlay`, `ViewSettings` and `WingbotContext`, plus more cases in the Explorer views, Quick
Preview and app tests. Ten defects were fixed with regression tests that failed before their fixes
(BUGS.md, 2026-12-03 entries). Two Compare Folders cases that still fail (a merge that cannot trash an
older copy reports "Merged 1 items"; items a copy job failed or skipped) wait on branch
`wip/cov-08-compare-folders`. The floors stay as they are until a Coverage run on `main` confirms these
numbers.

## Compare Folders and multi-selection inspector (2026-12-03)

Branch `fix/cov-08-compare-folders`, rebased on `main` at `cbbe38a18`, finishes the two Compare
Folders cases left above:

- New suite `CompareFoldersModal.test.tsx` (added to `ci.yml`): merging the selected differences in
  one copy job per destination folder after trashing the older copy, a copy job that completes with
  failed and skipped items, a copy job that fails outright, a trash job that cannot move the older
  copy, and an identical comparison that offers no write.
- New `FileInspector.test.tsx` case for `MultiFileInspector`: total size, counts by kind, tags shared
  by only part of the selection, date ranges, and the update when the selection changes. It passed
  without product changes.
- Two defects fixed (BUGS.md, 2026-12-03): a merge whose trash job left an older copy in place now
  stops with "Merge stopped: …" instead of "Merged 1 items", and the merge toast now counts failed
  and skipped items and lists the job's error messages. New strings in English and Brazilian
  Portuguese; the singular English strings of this dialog now say "1 item".

Measured with `bun test --coverage --coverage-reporter=text <file>` per file (one process per file,
as CI runs them), so lines that other suites cover are not counted:

| File | Before | After |
|---|---|---|
| `components/modals/CompareFoldersModal.tsx` | 8.0% (`compareFolders.test.ts` only) | 98.7% |
| `components/Inspector/variants/MultiFileInspector.tsx` | 5.1% (`FileInspector.test.tsx` on `main`) | 95.5% |

Still open: the summary line of the comparison ("N differences · N identical …") is hard-coded
English and is not in the catalogs yet; a copy job that outlives the 10-minute wait is still reported
as failed rather than as running in Jobs. The full collector was not rerun for this branch.

## Realignment (2026-11-23)

- PR #498 merged with Explorer clipboard/delete/i18n parity tests. No web UI+daemon smoke in sandbox, no 80% changed-module LCOV. Remains In Progress.
