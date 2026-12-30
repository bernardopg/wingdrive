---
title: Dispositivos e sincronização
description: Emparelhe seus dispositivos, sincronize a biblioteca entre eles e envie arquivos com o Wingdrop.
order: 6
group: Usando o WingDrive
---

O WingDrive conecta diretamente seus próprios dispositivos. Não há um servidor WingDrive intermediário: as conexões usam Iroh/QUIC, com criptografia de ponta a ponta.

**Vai atualizar da versão 3.20.0 ou anterior?** As perguntas sobre acesso à biblioteca aparecem a partir da versão 3.21.0. Atualize todos os dispositivos juntos e [escolha quem gerencia a biblioteca](#depois-de-atualizar-da-versão-320-ou-anterior) antes de retomar a sincronização.

## Emparelhe dois dispositivos

O emparelhamento usa um código de uso único. Um dispositivo o **gera** e o outro **se conecta** com ele.

- **12 palavras** (um mnemônico BIP39): fácil de ler e digitar, funciona na mesma rede local.
- **QR code**: contém as mesmas palavras e o ID do nó do dispositivo, funcionando entre redes e pela internet, com relay como alternativa.

Os códigos são válidos por cinco minutos e nunca são reutilizados.

No aplicativo desktop:

<ol class="steps">
<li>No primeiro dispositivo, abra a Visão geral e clique em <strong>Parear</strong> na barra superior e depois em <strong>Gerar código de pareamento</strong>.</li>
<li>No segundo, clique em <strong>Parear → Conectar com código</strong> e leia o QR code ou digite as 12 palavras. Em outra rede, cole também o Node ID mostrado em <em>pareamento entre redes</em>.</li>
<li>Os dois perguntam <strong>O que este dispositivo pode ver?</strong>. Escolha uma resposta em cada um. O emparelhamento sozinho não dá acesso.</li>
<li>Os dois aparecem em <em>Dispositivos</em> na barra lateral. Depois, clique em <strong>Configurar sincronização</strong> para compartilhar a biblioteca.</li>
</ol>

<figure class="shot">
<a href="/img/docs/pair-device.webp"><img src="/img/docs/pair-device.webp" width="1960" height="1410" loading="lazy" alt="Diálogo de pareamento com QR code, o código de 12 palavras e o Node ID"></a>
<figcaption><strong>Gerar código de pareamento</strong> mostra um QR code, as 12 palavras e o Node ID deste dispositivo.</figcaption>
</figure>

Pela CLI:

```bash
# No primeiro dispositivo
wing network pair generate

# No segundo dispositivo
wing network pair join "brave lion sunset river eagle mountain forest ocean thunder crystal diamond phoenix"

# Acompanhe o progresso
wing network pair status
```

### Segurança

- **Autenticação**: os dispositivos comprovam sua identidade com assinaturas Ed25519.
- **Confidencialidade**: todo o tráfego é criptografado com chaves de sessão.
- **Integridade**: um desafio e resposta comprova que quem se conecta conhece o código.
- **Sigilo futuro**: novas chaves são usadas em cada sessão.

Os dispositivos emparelhados enviam seu nome, tipo, sistema operacional e versão do aplicativo atuais sempre que se conectam, para que um dispositivo renomeado ou reinstalado apareça com a nova descrição.

### Se os dispositivos se acham mas não conectam

"Found the other device on the local network but could not connect to it" quer dizer que os pacotes não voltam. Duas causas comuns:

- Uma VPN no celular que roteia a rede de casa, como o Tailscale com um subnet router para a sua rede local. Tire o WingDrive da VPN ou desligue as rotas de sub-rede da VPN em casa. Gerar o código no celular e digitá-lo no computador também funciona.
- Um firewall no computador que descarta UDP de entrada quando o computador tem mais de uma conexão com a rede (cabo e Wi-Fi). Libere UDP vindo da sua rede local.

## O que significa o estado de um dispositivo

Cada dispositivo tem um só estado, igual na barra lateral, na Visão geral, na janela do Wingdrop, no app do celular e em `wing network devices`. Passe o ponteiro sobre ele para ler o motivo.

| Estado | Exemplos | O que fazer |
|---|---|---|
| Erro | O outro dispositivo perdeu o emparelhamento, ou não consegue salvar arquivos na pasta dele | Emparelhar de novo, ou escolher outra pasta naquele dispositivo |
| Desconectado | Computador desligado, celular em repouso | Nada |
| Aviso | Conexão só por retransmissor, pouco espaço livre, os últimos arquivos não chegaram | Os envios funcionam, com esse limite |
| Conectado | Mostra a rota: rede local, direta ou Tailscale | Nada |

Um dispositivo que é desligado fica desconectado na hora. Um que perde a rede, em até 40 segundos.

## Remova um emparelhamento

```bash
wing network devices
wing network revoke <device>
```

A revogação avisa o outro dispositivo, que também remove o emparelhamento. Um dispositivo offline o remove quando se conectar de novo.

Se só um de dois dispositivos se lembra de um emparelhamento, o WingDrive marca esse dispositivo e oferece **Parear de novo**. Um novo emparelhamento resolve o problema. Depois disso, o dispositivo precisa pedir permissão outra vez antes de enviar arquivos.

## O que um dispositivo pareado pode ver

O emparelhamento prova qual dispositivo está falando. Ele não dá acesso: um dispositivo pareado não vê nenhuma biblioteca, arquivo ou nome até você escolher o que ele pode ver. Ele ainda pode oferecer um Wingdrop.

No app para desktop e no navegador, o WingDrive pergunta no fim do emparelhamento:

- **Tudo. Este dispositivo é meu.** Todas as suas bibliotecas, também as que você criar depois. O dispositivo pode adicionar, alterar e excluir.
- **Só o que eu escolher.** Você escolhe as bibliotecas, e **Pode ver** ou **Pode editar** em cada uma.
- **Nada, só Wingdrop.** O dispositivo não vê nenhuma biblioteca sua.

Se você fechar a pergunta, o dispositivo não recebe nada. Para mudar a resposta depois, abra o menu ao lado do dispositivo na barra lateral e escolha **O que este dispositivo pode ver?**. Em Configurações > Biblioteca você vê quem pode usar uma biblioteca e encontra a chave **Todos os dispositivos pareados**.

Duas coisas confundem. Um dispositivo fica com o que já copiou depois que você tira o acesso. E **Só o que eu escolher** não tira o que **Todos os dispositivos pareados** dá.

Um computador gerencia cada biblioteca, e só ele muda quem pode usá-la. Se ele quebrar, cada um fica com o acesso que tem e ninguém consegue mudar isso. O WingDrive ainda não consegue passar uma biblioteca para outro computador.

Na linha de comando:

```bash
wing access list                            # cada dispositivo pareado e as perguntas em aberto
wing access grant "Laptop" --everything     # todas as bibliotecas, inclusive as futuras
wing access grant "Tablet" --library Fotos --role viewer
wing access revoke "Tablet"                 # nada, só Wingdrop
```

No celular, o WingDrive pergunta **O que este dispositivo pode ver?** quando um emparelhamento termina. Escolha **Tudo. Este dispositivo é meu.**, **Só o que eu escolher** ou **Nada, só Wingdrop**. Se você fechar a pergunta, o dispositivo não recebe mais nada. Você pode mudar a resposta depois, nos detalhes do dispositivo, na aba **Rede**. **Configurações → Biblioteca → Quem pode usar esta biblioteca** mostra quem gerencia a biblioteca e quais dispositivos a usam.

Um dispositivo fica com o que já copiou, mesmo depois que você tira o acesso dele.

Um **viewer** (leitor) lê. Um **editor** também adiciona, altera e exclui. Compartilhar uma biblioteca com um dispositivo faz dele um editor.

### Depois de atualizar da versão 3.20 ou anterior

Se um dispositivo ainda usa a versão 3.20.0 ou anterior, ele não pede que você confirme quem gerencia a biblioteca. Ele continua permitindo que todos os dispositivos pareados acessem as bibliotecas dele. Atualize esse dispositivo para que as novas regras também protejam os arquivos dele.

Uma biblioteca que está em vários dispositivos espera duas respostas. Até lá, os dispositivos não sincronizam nem abrem arquivos uns dos outros. Nada se perde, e as mudanças desse período chegam depois.

1. Abra o WingDrive em um computador que fica com você e que você usa bastante. Ele pergunta **Quem gerencia “Fotos”?**, com o nome da biblioteca. Escolha **Usar este computador**. Depois escolha os dispositivos que você conhece, ou aperte **São todos meus**.
2. Abra o WingDrive em cada um dos outros dispositivos. Ele diz que o primeiro computador quer gerenciar a biblioteca e mostra um número. Se o primeiro computador mostrar o mesmo número, aceite.

Se você fechou uma pergunta, ela está em **Esperando a sua resposta**, na barra lateral. Um dispositivo que não está pareado com o primeiro computador precisa ser pareado antes.

Um servidor sem tela responde com comandos. No computador que gerencia a biblioteca, execute `wing access manage <biblioteca> --all`. Em cada um dos outros, compare o código e execute `wing access accept`.

No celular você não precisa da linha de comando. Quando um computador quer gerenciar a biblioteca, o celular mostra o nome dele e doze números. Aceite só se o computador mostrar os mesmos números. Para gerenciar a biblioteca no próprio celular, abra **Esperando a sua resposta** na visão geral, escolha **Gerenciar neste celular** e marque os dispositivos que são seus. Seus arquivos continuam abrindo no celular enquanto a biblioteca espera. Um computador que fica sempre ligado gerencia melhor: se o único dispositivo que gerencia quebrar ou se perder, os acessos ficam como estão e ninguém pode mudá-los.

## Sincronização da biblioteca

A sincronização da biblioteca compartilha o **índice**, as etiquetas e os metadados entre dispositivos emparelhados, para que cada dispositivo possa navegar e pesquisar o que os outros têm. O conteúdo dos arquivos permanece onde está.

Clique em **Configurar sincronização** na Visão geral e escolha o dispositivo. Você pode compartilhar esta biblioteca, o que dá **Pode editar** ao outro dispositivo, ou entrar em uma biblioteca que o outro dispositivo deixa você usar. Se o outro dispositivo precisar perguntar antes, a janela diz isso e continua depois da resposta.

Na linha de comando:

```bash
wing library sync-setup setup --action share-local   # no dispositivo que contém a biblioteca
wing library sync-setup setup --action join-remote   # no dispositivo que se conecta
```

Para entrar em uma biblioteca, o dispositivo que a contém precisa dar acesso antes.

A configuração oferece três ações: `share-local` (compartilhar esta biblioteca), `join-remote` (conectar-se a uma biblioteca do outro dispositivo) e `merge`.

## Wingdrop

O Wingdrop envia arquivos para um dispositivo emparelhado:

```bash
wing network wingdrop send "iPhone" ./photo.jpg
```

Use `--wait` para o comando terminar junto com a transferência. O [código de saída](https://github.com/bernardopg/wingdrive/blob/main/docs/cli/overview.mdx#wingdrop-in-scripts) diz se os arquivos chegaram. Quando dois dispositivos têm o mesmo nome, o comando lista os IDs. Use o ID no lugar do nome.

### Enviar pelo computador ou pelo navegador

Abra o Wingdrop pelo avião de papel na barra lateral e escolha um dispositivo. Também dá para soltar os arquivos na janela primeiro e escolher o dispositivo depois. O menu ao lado de cada dispositivo envia arquivos, mostra os arquivos dele, abre as configurações, refaz ou encerra o emparelhamento. A barra lateral e a Visão geral têm o mesmo menu.

No navegador, o Wingdrop envia arquivos que estão no servidor. Ele não envia arquivos do computador que você está usando. O navegador só mostra uma oferta enquanto uma página do WingDrive está aberta. O aplicativo para computador também mostra uma notificação do sistema.

### Receber de um dispositivo emparelhado

Mantenha o WingDrive aberto no celular que vai receber os arquivos. O envio do conteúdo só começa após a aceitação. Confira o remetente, a quantidade de arquivos e o tamanho. Aceite ou recuse em até cinco minutos. Se perder o aviso, volte ao aplicativo e confira as transferências recebidas. Depois que a oferta expirar, inicie outro envio.

No computador e na web, pressione Esc para fechar o aviso sem recusar o envio. Em Arquivos chegando, selecione **Revisar** antes de a oferta expirar.

Em um servidor sem interface gráfica, liste as ofertas e aceite somente o ID correspondente.

```bash
wing network wingdrop pending
wing network wingdrop accept <id-da-oferta>
wing network wingdrop accept <id-da-oferta> --to ~/Notas   # só esta transferência
wing network wingdrop incoming
```

### Quando a conexão cai

Uma transferência aceita continua sozinha depois de uma troca de rede, uma falha ou um reinício de qualquer um dos dispositivos. Os arquivos que já chegaram não são enviados de novo, e ninguém precisa aceitar outra vez. Até o outro dispositivo voltar, os dois mostram a transferência em pausa. Dá para interrompê-la em qualquer um dos lados.

O WingDrive guarda uma transferência em pausa por 24 horas e depois remove os arquivos parciais. Se um arquivo mudar no dispositivo de origem nesse intervalo, a transferência para e pede que você envie os arquivos de novo. Os dois dispositivos precisam de uma versão posterior à 3.17.

### Ver transferências anteriores

A janela do Wingdrop lista as transferências que terminaram, nos dois sentidos, com o resultado de cada arquivo. No celular, abra **Histórico do Wingdrop** em Rede. A lista fica naquele dispositivo e não é sincronizada. Ela guarda as últimas 500 transferências de até 90 dias. Limpar a lista não remove nenhum arquivo.

Quando uma transferência falha no meio, os arquivos que chegaram continuam no outro dispositivo. Escolha **Enviar o que falta** para enviar só o restante. A outra pessoa aceita mais uma vez, e os arquivos se juntam aos que já estão lá. Uma transferência que alguém interrompeu remove o que tinha gravado.

```bash
wing network wingdrop history
wing network wingdrop history <id-do-envio>
wing network wingdrop retry <id-do-envio>
```

### Confiar em um remetente

No dispositivo que **recebe** os arquivos, habilite a aceitação automática apenas para aparelhos sob seu controle. Quem usar o aparelho autorizado poderá salvar arquivos sem confirmação. Os demais remetentes continuam pedindo permissão. Use o comando correspondente para consultar a política, conceder permissão ou revogá-la.

```bash
wing network wingdrop peers
wing network wingdrop trust "iPhone"
wing network wingdrop untrust "iPhone"
```

As versões até a 3.17 também tinham uma opção para aceitar arquivos de todos os dispositivos emparelhados. As versões seguintes a removem e não autorizam ninguém no lugar dela. Se a opção estava ativa, o WingDrive avisa uma vez, e cada dispositivo pede permissão até você autorizá-lo.

A revogação vale para as próximas ofertas. Cancele separadamente as transferências em andamento. Um novo emparelhamento exige nova autorização. Os convites avulsos pela rede local continuam exigindo confirmação.

### Enviar um arquivo sem emparelhar

Abra o Wingdrop pelo ícone de avião de papel na barra lateral do aplicativo para computador. Conecte os dois computadores à mesma rede IPv4 privada e selecione essa rede em cada um.

1. No destino, selecione **Receber** e escolha um nome e um local para o novo arquivo. Copie o convite e compartilhe em particular. Ele expira em 90 segundos.
2. Na origem, selecione **Enviar**, cole o convite e escolha o arquivo. Informe a quem vai receber o código de 16 caracteres que aparece na tela.
3. No destino, confira o nome e o tamanho do arquivo. Digite o código e selecione **Confirmar e salvar** ou recuse a oferta.

Para dispositivos que você já pareou, use a aba **Pareados**.

#### Pelo terminal

No computador que recebe o arquivo, escolha um caminho que ainda não exista.
Substitua os endereços de exemplo pelo IPv4 privado de cada computador na rede local.

```bash
wing network nearby receive --bind 192.168.1.20 --output ./foto.jpg
```

Compartilhe o convite diretamente com quem envia o arquivo. Na origem, execute

```bash
wing network nearby send --bind 192.168.1.10 "CONVITE" ./foto.jpg
```

Confira o nome e o tamanho do arquivo. No destino, digite o código de 16 caracteres
exibido na origem. Para recusar, digite `decline`. O convite expira em 90 segundos.
Cada tentativa exige um novo convite. Nenhum computador ganha acesso à biblioteca.

## Rede privada

Em Configurações, Serviços, selecione Tailscale e informe em cada dispositivo os IPv4
do Tailscale dos demais. Libere a porta UDP 47691, reinicie o WingDrive e emparelhe
por QR Code. Esse modo desativa a descoberta pública e os relays do iroh. Se o Tailscale
parar, inicie-o novamente ou escolha Automático e reinicie o WingDrive.
