# Plano de cobertura

Épico [COV-00](COV-00-test-coverage.md), ligado à DEV-000. Segue
[PLANNING.md](../PLANNING.md): roadmap, milestone, épico, task e sprint de duas semanas.
A DEV-006 já entrega runners, LCOV, badges e publicação; este plano amplia os testes.

## Metas de linhas

| Componente | Referência publicada | Meta final |
|---|---:|---:|
| Core (`core/`) | 52,4% (47.789/91.258) | 65% |
| Desktop (`apps/tauri/`) | 88,7% (7.892/8.896) | 95% (piso de 92%) |
| CLI (`apps/cli/`) | 65,6% (4.715/7.192) | 75% |
| Interface (`packages/interface/`) | Medida separadamente | 60% |
| Server (`apps/server/`), [COV-14](COV-14-server.md) | 61,1% (250/409) | 75% |
| Mobile (`apps/mobile/`), [COV-15](COV-15-mobile.md) | 80,8% (5.370/6.649) | 85% |
| Shared crates (`crates/`), [COV-16](COV-16-shared-crates.md) | 68,9% (4.842/7.032) | 75% |
| TypeScript client (`packages/ts-client/`), [COV-17](COV-17-ts-client.md) | 86,1% (1.595/1.853) | 90% |
| Other packages (`packages/*`), [COV-18](COV-18-other-packages.md) | 99,4% (6.754/6.796) | 100% |

The last five rows were added on 2026-12-03 from Coverage run 46778484523 (`main` at `a8cf40e`).
On 2026-11-29 the report stopped counting Rust test code and started counting frontend files that no
test imports (`scripts/coverage-floors.json`), so the core denominator fell from about 95,000 to
83,276 lines and the interface denominator rose to 42,848 lines. Measurements before that date are
not comparable with later ones.

A [referência publicada](https://github.com/bernardopg/wingdrive/actions/runs/44300266610)
mede o SHA `92f507c3270f9006faf91c64de5ea21bfc39564f` em 2026-11-18. As metas usam o
relatório completo e os contadores de linhas. Para 100%, os contadores de linhas
cobertas e instrumentadas precisam ser iguais.

As porcentagens contam linhas instrumentadas, conforme [COVERAGE.md](../../COVERAGE.md).
Código Rust não compilado e TypeScript não importado podem ficar fora do denominador.
A COV-01 deve listar essas lacunas e manter o escopo comparável antes/depois. Não reduzir
exclusões ou escolher só arquivos fáceis para elevar a média. Linhas novas/alteradas de produção
terão piso de 80% na COV-11; branches de falha relevantes exigem assertivas mesmo sem métrica
de branch disponível. O número de testes não substitui medição de cobertura.

## Ordem e capacidade

1. COV-01 estabelece a referência e o inventário; COV-02 entrega a primeira suíte de contratos.
2. COV-03, COV-06, COV-07 e COV-09 protegem arquivos, endereçamento, shell e CLI no M2.
3. COV-04 e COV-08 ampliam indexação e fluxos React no M2.
4. COV-05 e COV-10 cobrem recuperação/sync e CLI com daemon no M3.
5. COV-11 ativa os pisos após as suites passarem; COV-12 verifica o conjunto e fecha o épico.

COV-01 a COV-04, COV-06, COV-07 e COV-09 estão In Progress (#343, #344, #358, #359 e #362; a
COV-07 já mede 81,5% e o core 50,9% após a primeira tranche da COV-06); bugs achados pelas suítes ficam em [BUGS.md](BUGS.md). As demais ficam no backlog sem `sprint`.
Não acrescentar compromisso ao S04/S05 já ocupado: puxar no máximo duas tasks por vez para o
sprint com capacidade, preencher `sprint` e atualizar o quadro e o log juntos. Não inventar
S06 nem datas antes do planning. Um teste implementado neste branch só vira Done após cumprir
critérios e a Definition of Done, incluindo merge no main.

## Evidência por entrega

Siga a [skill de cobertura](../../.agents/skills/wingdrive-test-coverage/SKILL.md) para
triagem de diagnósticos, registro de bugs e publicação. O relatório oficial de componente
é a métrica da meta geral do CLI. A medição restrita a código de produção continua útil
para direcionar os testes da COV-09.


Registrar SHA, ambiente/plataforma, comandos, contagens cobertas/instrumentadas por arquivo e
componente, LCOV/summary e duração. Todos os testes novos entram no runner normal e no de
cobertura. Rodar os testes da área alterada antes do push; `just ci-local` é opcional.

Usar diretórios temporários, SQLite local descartável e processos/endpoints exclusivos.
Não alterar HOME/XDG do processo principal nem o daemon do autor. Serviços reais só entram
em integração isolada; nenhuma credencial externa é necessária. React roda com mocks isolados
por processo, como o CI atual. Testes nativos e validação de UI são evidências distintas.

```bash
scripts/coverage-rust.sh coverage/rust/rust.lcov
scripts/coverage-frontend.sh coverage/frontend
python3 scripts/coverage-report.py coverage/site coverage/rust/rust.lcov $(find coverage/frontend -name lcov.info)
```

O relatório completo é a referência das metas. Relatórios focados servem para diagnosticar
arquivos; não comprovam os pisos de componente.

Desde 2026-11-29 o relatório completo já deixa de fora os itens `#[cfg(test)]` (inclusive as
matrizes `args/matrix.rs`) e conta como descobertos os arquivos TypeScript que nenhum teste importa
(COVERAGE.md, "How it is measured"). Os pisos foram recalibrados para essas regras.
`scripts/coverage-cli-production.py` aplica as mesmas regras só a `apps/cli/` de um LCOV focado,
para diagnóstico rápido da COV-09:

```bash
cargo llvm-cov --locked -p wing-cli --bin wing --lcov --output-path target/cov-cli/cli.lcov
python3 scripts/coverage-cli-production.py target/cov-cli/cli.lcov
``` Falha de um runner deixa aquele componente
sem evidência atual, mesmo que um badge anterior ainda exista.
