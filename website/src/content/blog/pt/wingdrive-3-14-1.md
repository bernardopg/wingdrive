---
title: "WingDrive 3.14.1 retoma uploads interrompidos no OneDrive"
description: "O envio continua do último byte confirmado e a janela de transferências mostra o progresso de arquivos grandes no Google Drive e no OneDrive."
date: "2026-12-11"
category: releases
---

Imagine enviar um vídeo grande e perder a conexão perto do fim. Na versão 3.14.1, o WingDrive consulta quanto o OneDrive já recebeu e continua do próximo byte. O envio em partes também permite transferir arquivos maiores que a memória disponível.

## Como acompanhar uma transferência

Abra a lista de tarefas durante uma cópia. O percentual, a velocidade e a estimativa de tempo restante acompanham os bytes transferidos, mesmo quando a fila contém um único arquivo. Se a rede cair, os indicadores ficam parados até a transferência continuar.

A medição por bytes vale para envios e downloads no Google Drive e no OneDrive. A retomada de upload descrita aqui é específica do OneDrive.

[Baixe a versão 3.14.1 e consulte as notas completas](https://github.com/bernardopg/wingdrive/releases/tag/v3.14.1).
