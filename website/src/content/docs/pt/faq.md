---
title: Perguntas frequentes
description: Respostas curtas para perguntas comuns.
order: 12
group: Avançado
---

## O WingDrive é gratuito?

Sim. O WingDrive é gratuito e tem código aberto sob a Apache License 2.0.

## O WingDrive envia meus arquivos para algum lugar?

Não. A indexação, as miniaturas e a pesquisa são executadas na sua máquina. Os dados trafegam somente entre dispositivos que você mesmo emparelha, com criptografia de ponta a ponta, ou para serviços de nuvem que você conecta.

## Ele coleta telemetria?

Não. Não há conta, telemetria nem servidor central.

## Adicionar uma localização move ou copia meus arquivos?

Não. Uma localização é indexada onde está. O WingDrive só altera arquivos quando você solicita: copiar, mover, renomear ou excluir.

## O que acontece quando desconecto uma unidade?

Os arquivos permanecem no índice, então você ainda pode pesquisá-los e ver seus metadados. Para abrir um arquivo, é preciso conectar a unidade ou ter outra cópia com a mesma identidade de conteúdo.

## Posso desfazer um erro?

Cópias, substituições, movimentações, renomeações, envios à lixeira e novas pastas, arquivos e links podem ser desfeitos com Ctrl+Z ou `wing file undo`. Um arquivo substituído por uma cópia é mantido por 7 dias.

## Quais plataformas são compatíveis?

Linux e Windows 10 e 11 são compatíveis. Macs com Apple silicon ou processador Intel têm um `.dmg` de prévia, com assinatura ad hoc e sem notarização até o marco M3. O Android é compatível, com APK ARM64 disponível nas [releases](https://github.com/bernardopg/wingdrive/releases/latest).

## Por que o Windows exibe um aviso sobre o instalador?

As versões com tag usam Authenticode quando as credenciais de assinatura estão configuradas. O SmartScreen pode exibir um alerta em instaladores sem essa assinatura. Confira o arquivo com `SHA256SUMS`.

## Como relato um erro ou solicito uma funcionalidade?

Abra uma [issue](https://github.com/bernardopg/wingdrive/issues/new/choose) ou inicie uma [discussão](https://github.com/bernardopg/wingdrive/discussions) no GitHub.

## Como posso apoiar o projeto?

Use-o, relate o que não funciona e divulgue-o. [Patrocinar no GitHub](https://github.com/sponsors/bernardopg) ajuda a manter o desenvolvimento.
