---
title: "Quanto demora para ver o primeiro resultado entre 1,1 milhão de arquivos?"
description: "No Linux, medimos separadamente o tempo até a prévia e até a página final em um NVMe e em um HD USB."
date: "2026-12-13"
category: benchmarks
---

Ao procurar um arquivo, você pode reconhecer o nome certo antes que a busca termine. Para descobrir quanto tempo essa prévia economiza, medimos quatro momentos na mesma consulta por `ledger`.

## O que apareceu na tela

Na biblioteca inteira, o daemon disponibilizou a primeira página em **15,75 ms** e a resposta final em **217,49 ms**. O cliente ainda precisa desenhar a lista. Esses tempos medem a disponibilidade dos dados.

| Escopo | Prévia | Final | Busca direta |
| --- | ---: | ---: | ---: |
| NVMe | 18,29 ms | 406,55 ms | 399,63 ms |
| HD USB | 14,56 ms | 64,69 ms | 64,05 ms |
| Biblioteca | 15,75 ms | 217,49 ms | 257,58 ms |

Os números são medianas de cinco rodadas por escopo. A confirmação de recebimento da consulta levou de 4,47 a 4,71 ms nas medianas dos três escopos. Ela indica que o trabalho entrou na fila.

## Por que o USB terminou antes?

O NVMe tinha 1.000 pastas e o HD NTFS tinha 100. Cada pasta continha 999 arquivos de fatura e um de livro-caixa. O banco da biblioteca ficava no NVMe. A diferença de volume impede comparar a velocidade dos dois discos a partir desses tempos.

A prévia usa os prefixos encontrados pelo FTS5. A resposta final inclui ocorrências no meio dos nomes e pode mudar a ordem. Usamos uma compilação de desenvolvimento do SEARCH-001 com indexação superficial. Uma rodada durante a compilação local registrou atrasos superiores a seis segundos.

[Veja os dados brutos, o gráfico e o procedimento para repetir o teste](https://github.com/bernardopg/wingdrive/blob/6c76b57/docs/ci/background-search.md).
