---
title: "Quanto custa desacelerar a indexação na bateria?"
description: "Em três testes com consultas frequentes, a taxa de uso da CPU caiu de 62% a 68%. A indexação passou a levar cerca de três minutos."
date: "2026-12-20"
category: engineering
---

Experimento em desenvolvimento [#740](https://github.com/bernardopg/wingdrive/pull/740).

Imagine abrir uma biblioteca no notebook enquanto o WingDrive indexa mil arquivos. Mesmo sem digitar nada, a interface pode pedir uma nova lista de locais. Para medir esse custo, fizemos uma consulta a cada meio segundo.

## Duas bibliotecas na mesma CPU

Em cada par, dois processos usaram o mesmo núcleo lógico e bibliotecas separadas. Um recebeu um sinal simulado de descarga. O outro manteve a detecção normal. Alternamos a ordem de partida e esperamos os dois terminarem.

Na primeira tentativa, um dos pares reduziu o uso de CPU em apenas 42,7%, abaixo da meta de 50%. A revisão ampliou as pausas após uma busca ou listagem recente e reuniu as consultas dos caminhos e dispositivos em uma operação SQLite.

## O tempo que se troca por CPU

Nas três repetições com consultas, o daemon usou **62,3% a 68,3% menos CPU por segundo**. Os controles levaram de 42 a 49 segundos. Com a descarga simulada, os mesmos trabalhos levaram de 172 a 190 segundos.

Medimos tempo de CPU por segundo de relógio. Para saber se a bateria dura mais, ainda precisamos medir energia no aparelho. A carga da máquina também variou, então não dá para separar o efeito das pausas do efeito da consulta nova.

## Como medimos

Medições em Linux, com um i7-1255U, 38,8 GiB de RAM, SSD NVMe, compilação de depuração e cache do sistema aquecido. Outros processos disputavam a máquina. [Método e dados brutos](https://github.com/bernardopg/wingdrive/blob/eabee574d4bcd5465fc05a2c4ee5bb9ab9d9a68e/docs/ci/job-search-replay.md).
