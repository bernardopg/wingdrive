---
title: "Como encontrar um boleto quando o nome do arquivo não ajuda"
description: "Buscamos invoice em mil arquivos com nomes numéricos e medimos o tempo para criar e reutilizar vetores no Linux."
date: "2026-12-14"
category: benchmarks
---

Você lembra que salvou um comprovante, mas o arquivo se chama `opaque-000009.txt`. No nosso teste, o texto era apenas “pagamento boleto”. Procuramos por `invoice`, uma palavra que não aparecia no nome nem no conteúdo.

A busca normal retornou zero arquivos. A busca por semelhança encontrou **os 100 documentos de pagamento** entre 1.000 arquivos. Os outros 900 continham a palavra “guitar”. Os dez primeiros resultados eram relevantes tanto no NVMe quanto no HD USB.

## Quanto custa a primeira busca?

A primeira consulta leu os arquivos e guardou uma representação numérica de cada um na biblioteca. Repetimos a consulta 11 vezes para medir o custo de reutilizar esses dados.

![Primeira consulta e mediana das 11 seguintes no NVMe e no HD USB](/img/vector-search-pt.svg)

| Disco | Inicial | Mediana |
|---|---:|---:|
| NVMe | 310,30 ms | 36,23 ms |
| USB | 387,58 ms | 40,95 ms |

Usamos a CLI e o daemon em modo de desenvolvimento no Linux. O banco ficou no NVMe nos dois casos. O vocabulário já estava na memória. A indexação profunda ocorreu antes da medição e levou 131,53 segundos no NVMe e 127,90 segundos no HD. O sistema podia manter arquivos em cache. Uma rodada por dispositivo é insuficiente para concluir qual disco é mais rápido.

Os vetores ocuparam 425.800 bytes por biblioteca, sem contar os índices e as páginas do banco. A memória residente do daemon inteiro após a indexação e as consultas ficou entre 1,55 e 1,67 GiB. Precisamos medir as etapas da indexação em separado para explicar esse consumo.

## O que acontece quando um arquivo muda?

Reiniciamos o daemon, editamos um comprovante, apagamos outro, renomeamos um terceiro e adicionamos um novo. A busca passou a mostrar os 99 arquivos esperados nas duas bibliotecas. A versão em segundo plano devolveu os mesmos identificadores da consulta direta na primeira página do teste inicial.

## Como experimentar

Na versão que inclui a SEARCH-003, abra **Filtros** no Explorer e escolha **Nomes e textos semelhantes**. Pela CLI, use `wing search files invoice --mode semantic`. A indexação superficial considera o nome. A profunda também permite usar texto extraído ou ler os primeiros 16 KiB de arquivos de texto compatíveis.

A relação entre “invoice” e “pagamento” já faz parte do vocabulário interno. O resultado mede um caso conhecido. Em outro teste, vetores de palavras exportados do MiniLM permitiram encontrar `sea.txt` com a consulta `ocean`. O modelo opcional trabalha com palavras isoladas e perde a ordem da frase.

Veja o [método e os dados para reprodução](https://github.com/bernardopg/wingdrive/blob/main/docs/ci/vector-search.md).
