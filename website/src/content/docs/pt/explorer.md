---
title: O Explorer
description: Visualizações, pesquisa, Quick Preview, abas, painel duplo, terminal e atalhos de teclado.
order: 4
group: Usando o WingDrive
---

O Explorer é onde você passa o dia. Ele foi criado para ser rápido com o teclado e agradável de ler.

## Visualizações

O Explorer lembra a visualização e o sentido da ordenação ao reabrir uma pasta.
Na barra de abas, mova o foco com as setas esquerda e direita. Use Home e End
para chegar à primeira e à última aba e Enter para escolher a aba. Shift+F10
abre o menu de contexto quando o controle correspondente está em foco.

| Visualização | Ideal para |
|---|---|
| **Grade** | Pastas mistas, com miniaturas e o Inspector ao lado |
| **Lista** | Código e documentos: colunas ordenáveis, pastas expansíveis e indicadores Git |
| **Colunas** | Navegar por árvores de pastas profundas |
| **Mídia** | Pastas de fotos e vídeos |
| **Tamanho** | Encontrar o que ocupa espaço |

<div class="shots">

<figure class="shot">
<a href="/img/shots/WingListView-1600.webp"><img src="/img/shots/WingListView-1600.webp" srcset="/img/shots/WingListView-800.webp 800w, /img/shots/WingListView-1600.webp 1600w" sizes="(max-width: 960px) 100vw, 760px" width="1600" height="1102" loading="lazy" alt="Lista de um projeto com pastas expandidas e indicadores Git"></a>
<figcaption>Lista: colunas ordenáveis, pastas expansíveis e indicadores Git. No desktop, F4 abre um terminal abaixo da vista.</figcaption>
</figure>

<figure class="shot">
<a href="/img/shots/WingColumnView-1600.webp"><img src="/img/shots/WingColumnView-1600.webp" srcset="/img/shots/WingColumnView-800.webp 800w, /img/shots/WingColumnView-1600.webp 1600w" sizes="(max-width: 960px) 100vw, 760px" width="1600" height="1102" loading="lazy" alt="Visualização em colunas"></a>
<figcaption>Colunas: navegue por árvores profundas.</figcaption>
</figure>

</div>

<div class="shots">

<figure class="shot">
<a href="/img/shots/WingMediaView-1600.webp"><img src="/img/shots/WingMediaView-1600.webp" srcset="/img/shots/WingMediaView-800.webp 800w, /img/shots/WingMediaView-1600.webp 1600w" sizes="(max-width: 960px) 100vw, 760px" width="1600" height="1102" loading="lazy" alt="Visualização de mídia de uma pasta de fotos"></a>
<figcaption>Mídia: pastas de fotos e vídeos.</figcaption>
</figure>

<figure class="shot">
<a href="/img/shots/WingSizeView-1600.webp"><img src="/img/shots/WingSizeView-1600.webp" srcset="/img/shots/WingSizeView-800.webp 800w, /img/shots/WingSizeView-1600.webp 1600w" sizes="(max-width: 960px) 100vw, 760px" width="1600" height="1102" loading="lazy" alt="Visualização por tamanho"></a>
<figcaption>Tamanho: veja o que ocupa espaço.</figcaption>
</figure>

</div>

Agrupe uma pasta em seções por tipo ou data, mostre ou oculte arquivos ocultos (Ctrl+H) e filtre a pasta atual (Ctrl+Shift+F).

## Quick Preview

Pressione **Space** em um arquivo para visualizá-lo sem abrir outro aplicativo: imagens, vídeo, áudio, PDF, texto e código.

## Pesquisa

A barra de pesquisa busca em todas as localizações indexadas. Refine os resultados por **tipo**, **extensão**, **tamanho**, **data** e **arquivos ocultos**. As contagens abrangem todos os resultados, não apenas a primeira página.

<figure class="shot">
<a href="/img/shots/WingSearch-1600.webp"><img src="/img/shots/WingSearch-1600.webp" srcset="/img/shots/WingSearch-800.webp 800w, /img/shots/WingSearch-1600.webp 1600w" sizes="(max-width: 960px) 100vw, 760px" width="1600" height="1102" loading="lazy" alt="Resultados de pesquisa com filtros de tipo, extensão, tamanho e data"></a>
<figcaption>Pesquisa com filtros. As contagens cobrem todos os resultados.</figcaption>
</figure>

### Combine termos e filtros

Experimente `"relatório fiscal" AND NOT antigo OR fatura`. As aspas preservam os espaços. O AND agrupa os termos antes do OR. Assim, a busca também encontra faturas sem “relatório fiscal” no nome. Use operadores em maiúsculas. Dentro das aspas, digite \" para incluir uma aspa literal. As expressões comparam nomes de arquivo com extensão. Use a busca por palavras-chave para combinar termos dessa forma.

Acrescente `kind:image`, `size:1MB..5MB` ou `date:2026-01-01..` para filtrar toda a expressão. A data considera a última modificação em UTC. Os dois limites são inclusivos. Um quilobyte equivale a 1.024 bytes. Remova filtros conflitantes antes de aplicar um intervalo.

### Buscas e coleções

Abra o botão de marcadores ao lado da busca. Digite um nome para salvar a busca atual ou criar uma coleção com os arquivos e pastas selecionados. Para renomear, digite o novo nome e escolha Renomear. A busca salva preserva a ordenação, os filtros e a raiz indexada. Se a raiz estiver indisponível, reconecte a unidade ou salve outra busca na pasta desejada.

A coleção guarda os identificadores dos itens. Abra a coleção para consultar os caminhos atuais ou remover um membro indisponível. Excluir a coleção mantém os arquivos intactos. Essas listas ficam no banco da biblioteca atual neste dispositivo.

O histórico começa desativado. Escolha quantas buscas manter e pressione Enter no campo de busca para registrar uma consulta. Use as setas para navegar pelas buscas recentes. Limpar o histórico afeta só a biblioteca aberta. Desativá-lo também apaga a lista. Desbloqueie a biblioteca para consultar as listas.

## Abas, painel duplo e terminal

- **Abas**: Ctrl+T abre uma, Ctrl+W fecha e Ctrl+Shift+T reabre a última.
- **Painéis laterais**: arraste a borda da barra lateral ou do Inspector para mudar a largura, ou foque a borda e use as setas. Um duplo clique na borda restaura a largura padrão. O WingDrive guarda as larguras neste dispositivo e oculta um painel enquanto a janela não tiver espaço para ele.
- **Painel duplo**: F3 divide o Explorer em dois para copiar e comparar lado a lado.
- **Terminal acoplado**: F4 mostra um terminal abaixo da visualização que acompanha a pasta atual. Shift+F4 abre seu próprio terminal nessa pasta. Escolha o comando em **Settings**; se estiver vazio, usa `xdg-terminal-exec`, `$TERMINAL` ou um terminal instalado.

## Git

Em um repositório, arquivos e pastas exibem indicadores dos estados modificado, adicionado, não rastreado e ignorado, de modo que a visualização em lista também funciona como um `git status` rápido.

## Etiquetas

As etiquetas organizam sem mover arquivos. Pressione Alt+G para entrar no modo de etiquetas; depois, 1–9 e 0 ativam ou desativam suas dez primeiras etiquetas na seleção. Escape sai do modo de etiquetas.

## Atalhos de teclado

No macOS, leia Ctrl como Cmd.

| Ação | Atalho |
|---|---|
| Paleta de comandos | Ctrl+Shift+P |
| Configurações | Ctrl+, |
| Quick Preview | Space |
| Renomear | F2 |
| Abrir seleção | Enter |
| Inspector | Ctrl+I |
| Focar na barra de caminho | Ctrl+L |
| Voltar / avançar / pasta superior | Ctrl+← / Ctrl+→ / Ctrl+↑ |
| Copiar / recortar / colar | Ctrl+C / Ctrl+X / Ctrl+V |
| Duplicar | Ctrl+D |
| Desfazer | Ctrl+Z |
| Mover para a lixeira / excluir permanentemente | Delete / Shift+Delete |
| Nova pasta / novo arquivo | Ctrl+Shift+N / Ctrl+Alt+N |
| Selecionar tudo / inverter / por padrão | Ctrl+A / Ctrl+Shift+I / Ctrl+S |
| Atualizar | F5 |
| Arquivos ocultos | Ctrl+H |
| Painel duplo | F3 |
| Terminal | F4 |
| Nova janela | Ctrl+N |
| Fechar todas as janelas do Explorador | Ctrl+Shift+W |

## Preferências do desktop

O tamanho da janela acompanha a escala da tela disponível. Fechar todas as
janelas do Explorador mantém as tarefas em segundo plano. Em Configurações,
Biblioteca permite criar ou abrir bibliotecas criptografadas e configurar a
sincronização. Para excluir outra biblioteca, confira a pasta e digite o nome
exato. Essa ação apaga todo o diretório da biblioteca.

Em Privacidade, limpe as buscas recentes ou desative o histórico da biblioteca.
As buscas salvas ficam disponíveis.

Em Aparência, ative a sincronização automática e escolha a mesma pasta
sincronizada nos dois computadores. Mantenha o WingDrive aberto. A cada dez
segundos, ele consulta o tema e o idioma em `wingdrive-appearance.json`.
Se o arquivo ainda não existir na configuração inicial, o aplicativo o cria.
Use uma pasta já compartilhada pelo seu serviço de sincronização.

Se os dois computadores alterarem a mesma opção de formas diferentes, a
sincronização pausa. Importe dessa pasta para manter a versão compartilhada
ou publique para manter a versão deste computador. Parar a sincronização
preserva o arquivo. Contas, permissões e histórico ficam no dispositivo.

## Espelhamento de pastas

Abra **Espelhamento de pastas** e vincule duas pastas indexadas neste dispositivo.
A seta aponta para o destino. Revise os caminhos e os conflitos antes de copiar.
Por padrão, os arquivos extras ficam no destino. Se decidir removê-los, o
WingDrive guarda esses arquivos junto com as versões anteriores no mesmo
volume. Reserve espaço para as cópias e as versões guardadas.

Use **Histórico de gerações** para conferir a conclusão ou restaurar arquivos.
O cancelamento solicita a parada no próximo ponto de verificação. Após uma
interrupção, recupere o espelhamento pendente antes de iniciar outro.
Desvincular as pastas mantém os arquivos no disco e remove o acesso ao
histórico do par.

### Agendar novos arquivos

Após uma cópia manual verificada, abra **Agendar novos arquivos**. Escolha
um intervalo de 1 a 1440 minutos. Mantenha o daemon em execução com a
biblioteca aberta. Mudanças na origem podem antecipar a verificação.
Se o daemon ficar desligado, o WingDrive faz uma única verificação ao voltar.

A cópia automática mantém os arquivos exclusivos do destino. Se duas versões
diferirem, o lote aguarda revisão. Compare os dois códigos BLAKE3 e aprove as
substituições ou cancele para manter as duas versões no lugar. A prévia mostra
onde a versão anterior será guardada. Se um caminho for arquivo de um lado e
pasta do outro, resolva a diferença manualmente e revise outra vez.

Restaurar uma geração, alterar as regras de indexação ou cancelar uma cópia
em andamento interrompe o agendamento. Confira as pastas antes de reativá-lo.
