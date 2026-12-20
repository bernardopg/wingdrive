---
title: "Como encontrar dez faturas entre 100 mil arquivos"
description: "Com uma tag seletiva e o índice aquecido, o p95 da busca por “fatura” caiu de 4.442 para 92 ms no teste com vocabulário opcional."
date: "2026-12-20"
category: benchmarks
---

Experimento em desenvolvimento [#740](https://github.com/bernardopg/wingdrive/pull/740).

O teste esconde dez documentos relevantes depois dos primeiros 5 mil candidatos. Outros dez arquivos com a mesma tag falam de violão. Os nomes não dão pistas. A busca precisa entender o conteúdo e respeitar a tag.

## Primeiro, encontrar os arquivos certos

O [primeiro ajuste](https://github.com/bernardopg/wingdrive/pull/739) aplicou o filtro antes de limitar os candidatos. A busca semântica passou a trazer os dez documentos certos nas dez primeiras posições. Ainda havia um custo alto para ler vetores que a tag descartaria.

O experimento seguinte leva até 512 identificadores elegíveis direto para a consulta SQLite. Conjuntos maiores e filtros só de exclusão continuam com a varredura em lotes.

## Quanto tempo leva uma segunda busca?

Com 100 mil registros e o vocabulário opcional, o p95 de “fatura” caiu de 4.442,31 para **92,03 ms**. Para “invoice”, passou de 3.110,07 para 87,59 ms. Com os tópicos internos, “fatura” passou de 2.496,23 para 162,14 ms. A precisão e a revocação nas dez primeiras posições permaneceram em 100% neste conjunto sintético.

O p95 corresponde à amostra mais lenta das 11 repetições aquecidas. A primeira geração dos vetores sem filtro ainda levou de 27 a 29 segundos. Se você acabou de criar o índice, essa espera continua relevante.

## Como medimos

Medições em Linux, com um i7-1255U, 38,8 GiB de RAM, SSD NVMe, compilação de depuração e cache do sistema aquecido. Outros processos disputavam a máquina. [Método e dados brutos](https://github.com/bernardopg/wingdrive/blob/eabee574d4bcd5465fc05a2c4ee5bb9ab9d9a68e/docs/ci/job-search-replay.md).
