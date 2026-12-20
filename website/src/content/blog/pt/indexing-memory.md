---
title: "Por que mil arquivos repetidos ocupavam 1,3 GiB de memória?"
description: "O consumo do daemon caiu 84% após a indexação profunda. A pista estava nas notificações enviadas ao Explorer."
date: "2026-12-20"
category: benchmarks
---

Mudança integrada à main [#739](https://github.com/bernardopg/wingdrive/pull/739).

O teste usava mil arquivos com nomes diferentes e apenas dois conteúdos. Depois de um minuto em repouso, o daemon ainda ocupava 1.308 MiB de memória física (RSS). O aumento começava antes da criação dos vetores de busca.

## Um caminho para cada cópia

Ao avisar o Explorer que um arquivo mudou, o daemon reunia os outros caminhos com o mesmo conteúdo. Se 900 arquivos eram idênticos, cada aviso podia repetir centenas de caminhos. O trabalho crescia de novo a cada cópia.

Agora, quando a estimativa passa de 1.024 referências a caminhos por lote, o daemon envia um aviso coletivo. O Explorer consulta a listagem atualizada. Você continua podendo abrir os detalhes de cada arquivo.

## O que mudou na medição

Na varredura profunda sem vocabulário opcional, o RSS após 60 segundos em repouso caiu para **207,7 MiB**. A execução original levou 368,34 segundos. A mediana de três execuções após a correção foi de 12,7 segundos. Como só temos uma execução inicial e a carga variou, o tempo serve como referência.

A matriz incluiu 48 execuções com mil ou dez mil arquivos, conteúdo distinto ou repetido, dois modos de indexação e duas configurações de vocabulário. A redução de 84% vale para o caso de mil arquivos repetidos.

## Como medimos

Medições em Linux, com um i7-1255U, 38,8 GiB de RAM, SSD NVMe, compilação de depuração e cache do sistema aquecido. Outros processos disputavam a máquina. [Método e dados brutos](https://github.com/bernardopg/wingdrive/blob/d54961c30/docs/ci/indexing-budget.md).
