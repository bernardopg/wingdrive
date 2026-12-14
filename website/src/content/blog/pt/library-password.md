---
title: "O que a senha de uma biblioteca protege?"
description: "Como testamos seis bancos SQLCipher no Linux e quais arquivos continuam fora da proteção da senha."
date: "2026-12-13"
category: engineering
---

Ao criar uma biblioteca protegida, o WingDrive usa SQLCipher para guardar os bancos locais de índice, tarefas e sincronização. Os arquivos originais ficam onde estavam e mantêm as permissões do sistema.

## Duas bibliotecas, seis bancos

Criamos duas bibliotecas temporárias com a mesma senha aleatória e inserimos um marcador em cada uma. Os seis bancos apresentaram cabeçalhos diferentes. O SQLite comum recusou a abertura de todos eles.

Reiniciamos o daemon e tentamos abrir a primeira biblioteca sem senha e com uma senha incorreta. As duas tentativas falharam. Com a senha correta, a biblioteca voltou com o mesmo identificador. Na segunda, repetimos a abertura pelo terminal com a entrada da senha oculta.

## Onde termina a proteção

Depois que você desbloqueia a biblioteca, os clientes com acesso ao daemon podem consultá-la. A senha cobre os bancos locais em repouso. Arquivos originais, prévias, exportações, configurações e réplicas remotas ficam fora deste teste. Guarde a senha. Esta implementação não oferece recuperação de senha perdida.

[Veja o roteiro de testes e as limitações](https://github.com/bernardopg/wingdrive/blob/87a1481/docs/ci/library-encryption.md).
