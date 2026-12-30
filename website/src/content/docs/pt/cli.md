---
title: A CLI wing
description: Controle o daemon do WingDrive pelo terminal e por scripts.
order: 9
group: Avançado
---

`wing` é o cliente de linha de comando para o daemon do WingDrive. Ele se comunica com o mesmo daemon que o aplicativo desktop, então um script e uma janela sempre veem a mesma biblioteca.

## Daemon

```bash
wing start               # inicia o daemon em segundo plano
wing start --foreground  # executa em primeiro plano com logs
wing status              # status do daemon, da biblioteca e da rede
wing stop
wing restart
wing logs                # exibe e acompanha os logs
```

## Bibliotecas e localizações

```bash
wing library create "Personal"
wing library list
wing library switch <library>

wing location add ~/Pictures --name "Pictures"
wing location list
wing location rescan <location>
wing location remove <location>
```

Nas versões posteriores à 3.20.0, use `wing location accept-disk <id-do-local>` para comparar o índice com o disco novo. A comparação verifica apenas caminhos e tamanhos. Confira as diferenças antes de acrescentar `--apply`. Arquivos ausentes no disco novo saem do índice junto com as tags. Se alguma varredura não começar, o WingDrive já terá aceitado o disco. Execute `wing location rescan <id-do-local>` para cada local indicado no aviso.

Use `wing library create Arquivo --password` para criar uma biblioteca com bancos de dados criptografados.
Depois de reiniciar o daemon, execute `wing library open /caminho/Arquivo.winglibrary --password`.
Digite a senha quando o terminal pedir. A senha fica oculta e o WingDrive não pode recuperá-la.
Arquivos originais, prévias e configurações ficam fora desses bancos.
Outros clientes podem usar a biblioteca enquanto ela estiver aberta no daemon. `wing library lock` fecha a biblioteca, e o próximo `open` pede a senha de novo.

Uma biblioteca com senha não compartilha nada até você escolher uma política:

```bash
wing library sharing                  # mostra a política e se a biblioteca está bloqueada
wing library sharing paired-devices   # cópias, Wingdrop e sincronização com os dispositivos pareados
wing library sharing unrestricted     # também serviços de nuvem e exportações sem criptografia
wing library sharing off
```

```bash
wing library export ~/Backups/arquivo              # cria o backup de uma biblioteca aberta em uma pasta nova
wing library restore ~/Backups/arquivo --password  # restaura como uma biblioteca nova, sem internet
```

A restauração nunca sobrescreve uma biblioteca e recusa um backup danificado ou uma senha errada. O backup guarda o índice, as tags e o histórico de tarefas, não os seus arquivos. Faça o backup deles separadamente.

## Indexação e pesquisa

```bash
wing index start ~/Projects
wing index verify <location>     # compara o índice com o disco
wing search files "invoice 2026"
wing search files "invoice 2026" --background
wing search results <query-id> --wait
wing search cancel <query-id>
```

Use o identificador retornado por `--background` e mantenha a mesma biblioteca aberta. Execute `wing search results <query-id>` sem `--wait` para consultar o andamento. Os resultados expiram depois de dois minutos ou antes, se novas buscas encherem o cache.

Para ordenar nomes indexados por assunto, use `wing search files invoice --mode normal --sort-field relevance`. Em `invoice-pagamento.txt`, a palavra pagamento reforça o assunto da consulta. O nome ainda precisa corresponder à palavra pesquisada. Use `--mode fast` para pular essa etapa. No Explorer, abra Filtros e selecione Por assunto no nome.

Use `wing search files invoice --mode semantic` para encontrar arquivos relacionados mesmo quando o nome não contém a palavra pesquisada. No Explorer, selecione **Nomes e textos semelhantes** em Filtros. A indexação superficial usa os nomes. Com a indexação profunda, a primeira consulta também pode ler arquivos de texto locais compatíveis e aproveitar texto já extraído. As consultas seguintes reutilizam os vetores da biblioteca. Em locais grandes, acrescente `--background`.

## Arquivos

```bash
wing file list ~/Downloads
wing file info ./report.pdf
wing file copy ./a.txt --destination ~/Backup/
wing file rename ./old.txt new.txt
wing file mkdir ~/Projects new
wing file delete ./tmp.log
wing file undo                   # desfaz a última cópia, movimentação, renomeação, envio à lixeira ou criação
wing file history                # o que ainda pode ser desfeito
```

Se o daemon encontrar um conflito, `wing file copy` pergunta se você quer sobrescrever, renomear ou cancelar. Você pode usar um destino de `wing location list`, como `--destination local://studio/home/ana/Backup`. Acrescente `--dry-run` para conferir o plano antes de copiar.

## Tarefas

```bash
wing job list
wing job monitor                 # progresso em tempo real
wing job pause <job>
wing job resume <job>
wing job cancel <job>
```

## Rede, dispositivos e volumes

Os comandos `wing access` exigem uma versão posterior à 3.20.0 nos dois dispositivos. Veja [como conceder acesso à biblioteca](/pt/docs/devices/#o-que-um-dispositivo-pareado-pode-ver).

```bash
wing network status
wing network pair generate
wing network pair join "<12 words>"
wing network devices
wing network wingdrop send "iPhone" ./file
wing network wingdrop send "iPhone" ./file --wait   # termina com o envio, com um código de saída para scripts
wing network nearby receive --bind 192.168.1.20 --output ./file
wing network nearby send --bind 192.168.1.10 "<invite>" ./file
wing settings set --network-transport tailscale --tailscale-peers 100.64.0.2
wing network sync libraries "iPhone"      # bibliotecas de um dispositivo pareado
wing network sync setup "iPhone"          # compartilha a biblioteca atual com ele
wing access list                          # o que cada dispositivo pareado pode ver
wing access grant "iPhone" --library Fotos --role viewer
wing access revoke "iPhone"               # nada, só Wingdrop
wing devices rename "Desktop do escritório"
wing volume list
wing cloud                       # configuração interativa da nuvem
```

Em scripts, `wing --format json access list` retorna duas listas. `devices` mostra os dispositivos e `requests` traz os pedidos pendentes. Acrescente o nome do dispositivo depois de `list` para filtrar as duas listas.

Se o dispositivo tem acesso a tudo, alterar o acesso a uma biblioteca interrompe o compartilhamento automático de bibliotecas futuras. A CLI pede confirmação antes da mudança. Use `--yes` para confirmar em um script.

## Configurações, lixeira e mais

```bash
wing settings show                       # as configurações do daemon
wing settings set --theme dark
wing trash list
wing trash restore <trash-id>
wing trash restore --path local://studio/home/ana/report.pdf
wing tag files <tag>
wing file favorite ./relatorio.pdf
wing file chmod 755 ./run.sh
wing volume track <fingerprint>
wing media thumbnail ./foto.jpg
wing archive compress ./a ./b --name pacote
wing sources list
```

A restauração usa a lixeira deste dispositivo. Se dois dispositivos tiverem o nome `studio`, use `local://local/home/ana/report.pdf` para indicar o dispositivo atual.

## Múltiplas instâncias

Execute daemons isolados lado a lado para testes ou para manter bibliotecas separadas:

```bash
wing --instance test start
wing --instance test library create "Test"
wing --instance test stop
```

## Atualizações

```bash
wing update    # verifica se há uma versão mais recente e mostra como instalá-la
```

Todos os comandos têm `--help`.
