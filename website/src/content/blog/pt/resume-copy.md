---
title: "O que acontece quando uma cópia é interrompida?"
description: "Pausamos uma cópia de 1.200 arquivos e reiniciamos o daemon. Os 14 arquivos já gravados mantiveram seus identificadores no disco."
date: "2026-12-20"
category: tests
---

Experimento em desenvolvimento [#740](https://github.com/bernardopg/wingdrive/pull/740).

O primeiro teste revelou uma pasta a mais. Ao retomar a cópia, o daemon colocava a pasta de origem dentro do destino outra vez. Uma contagem de arquivos sozinha deixaria o erro passar.

## Conferir nomes, conteúdo e destino

Depois da correção, comparamos cada caminho e o resumo SHA-256 de cada arquivo com a lista original. Os 1.200 coincidiram. Os 14 arquivos prontos antes da pausa mantiveram seus inodes no Linux. Observamos um único evento de conclusão.

Em outro teste, criamos uma pasta onde a operação de mover precisava gravar um arquivo. A operação falhou e preservou os 1.200 originais. A verificação não encontrou arquivos temporários da transferência.

## Quantas gravações em paralelo?

Copiamos 400 arquivos, um de 2 MiB a cada 20 e os demais de 4 KiB. Com uma, duas e quatro gravações simultâneas, medimos 201, 231 e 221 arquivos por segundo. O p95 para listar outra pasta ficou em 113, 126 e 160 ms, respectivamente.

Duas gravações por volume deram a maior vazão nesse conjunto e mantiveram a navegação abaixo da meta de 150 ms. A carga variou demais no teste só com arquivos pequenos para tirar a mesma conclusão.

## Como medimos

Medições em Linux, com um i7-1255U, 38,8 GiB de RAM, SSD NVMe, compilação de depuração e cache do sistema aquecido. Outros processos disputavam a máquina. [Método e dados brutos](https://github.com/bernardopg/wingdrive/blob/eabee574d4bcd5465fc05a2c4ee5bb9ab9d9a68e/docs/ci/job-search-replay.md).
