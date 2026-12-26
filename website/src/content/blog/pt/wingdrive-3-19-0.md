---
title: "WingDrive 3.19.0: você decide o que sai de uma biblioteca"
description: "Uma política de compartilhamento para cada biblioteca, backups completos, registros relacionados nas suas fontes e o WingDrive em processadores mais antigos."
date: "2026-12-26"
category: releases
---

Uma senha protege a biblioteca no disco. Ela não dizia para onde uma biblioteca aberta podia enviar o conteúdo. Agora cada biblioteca tem uma política de compartilhamento: desligado, dispositivos pareados ou sem restrição.

**Uma biblioteca com senha não compartilha nada até você escolher.** Isso inclui as que você já tem, então a sincronização delas pausa depois da atualização. Abra **Configurações > Biblioteca** e escolha **Dispositivos pareados** para continuar. O que você mudar antes disso não se perde. As mudanças sincronizam assim que você permitir.

## Faça backup do que você organizou

`wing library export` grava um backup completo de uma biblioteca aberta: o índice, as tags, os dados de busca e o histórico. `wing library restore` cria uma biblioteca nova a partir dele, sem rede. Uma biblioteca com senha continua criptografada. O backup não contém os seus arquivos, então continue copiando esses arquivos como faz hoje.

## Vá de um registro ao próximo

Abra um comentário do GitHub e vá até a issue dele. Abra uma nota do Obsidian e veja quais notas apontam para ela. Cada registro abre no mesmo lugar, e voltar devolve você à busca. A busca também encontra palavras enquanto você digita e diz quando uma fonte sincronizou pela última vez.

## Seus discos continuam no lugar

Desconectar um disco não apaga mais as localizações, o índice e as tags dele. A localização aparece como offline e se atualiza quando o disco volta. O WingDrive também diz quanta certeza tem sobre o tipo de um disco e por quê, e você pode corrigir.

## Funciona em computadores mais antigos

O WingDrive agora roda em processadores de 64 bits sem SSE4.1, como o AMD Phenom II. O aplicativo de desktop também reconhece o próprio daemon quando um servidor WingDrive roda no mesmo computador.

Se vários computadores abrem a mesma pasta de biblioteca, atualize todos antes de voltar a usá-la. [Leia o guia de atualização, em inglês](https://github.com/bernardopg/wingdrive/blob/main/docs/releases/3.19.0.md).

[Escolha um instalador](/pt/download/) ou [veja todas as mudanças](/pt/changelog/).
