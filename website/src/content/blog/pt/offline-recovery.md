---
title: "Por que a busca ainda encontrava um arquivo excluído?"
description: "Um teste com 100.003 arquivos em um HD USB revelou como o índice preservava nomes antigos depois da recuperação offline."
date: "2026-12-14"
category: tests
---

Desligamos o daemon, renomeamos um arquivo, excluímos outro, editamos um terceiro e criamos um novo. Ao reiniciar, o WingDrive examinou a raiz e pulou as 100 pastas inalteradas. O índice de busca ainda devolvia o nome antigo.

## Contar arquivos não bastou

A consulta por `auditoria` encontrou 104 referências no FTS5 para 103 arquivos. Também consultamos os nomes individualmente. Duas referências obsoletas continuavam pesquisáveis, uma para o nome anterior e outra para o arquivo removido. A diferença na contagem total escondia parte do problema.

## Como verificamos a correção

Antes de inserir um nome novo, o gatilho do SQLite agora informa ao FTS5 quais termos pertenciam à versão anterior. A primeira abertura após a atualização reconstrói o índice existente. Em bibliotecas grandes, reserve tempo e espaço em disco para essa etapa.

Repetimos as mudanças com o daemon desligado. A busca direta e a busca em segundo plano encontraram os 103 resultados esperados. Nenhuma delas retornou os dois nomes retirados. O teste usou uma biblioteca isolada no Linux e um HD NTFS. O disco permaneceu conectado durante o teste.

[Consulte a tabela de resultados e as capturas do Explorer](https://github.com/bernardopg/wingdrive/blob/8adc3c8/docs/ci/desktop-audit.md).
