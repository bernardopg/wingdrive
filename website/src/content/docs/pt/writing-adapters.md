---
title: Criar adaptadores
description: Crie um adaptador a partir do modelo, teste do jeito que o registro testa e publique na loja de adaptadores.
order: 11.5
group: Avançado
---

Qualquer pessoa pode escrever um adaptador e publicá-lo na [loja de adaptadores](/pt/adapters/). Um adaptador é um programa pequeno, em geral Python só com a biblioteca padrão, que lê uma fonte e imprime os registros dela. O WingDrive executa o adaptador, guarda os registros na sua biblioteca e mostra tudo na busca.

## Começar

```bash
wing adapter init minhas-notas   # uma pasta nova a partir do modelo em Python
cd minhas-notas
wing adapter test .              # roda cada fixtures/<caso> como o WingDrive roda
wing adapter validate .          # as verificações que o registro faz num pull request
```

O modelo cria uma nota para cada arquivo `.txt` de uma pasta. Mude os textos, a configuração, os modelos e o `sync.py`. Para testar o adaptador no app antes de publicar, `wing adapter pack . --out ../meu-registro` grava um arquivo e um índice que você assina e adiciona como registro extra (`wing adapters registry add`).

## As regras

- **Só leitura.** Um adaptador lê a fonte. Nunca grava, move nem apaga nada nela.
- **Sem telemetria.** Ele só acessa os hosts de que precisa para ler a fonte. Nada além disso.
- **Local primeiro.** Os dados vão da fonte para a sua biblioteca e para nenhum outro lugar.
- **Acesso declarado.** O `adapter.toml` lista cada caminho que ele lê, host que acessa, segredo que pede e programa que executa. A loja mostra essa lista antes da instalação. No Linux, caminhos e hosts não declarados não existem para o adaptador.
- **Segredos protegidos.** Tokens são campos secretos da configuração, guardados no chaveiro do sistema, nunca impressos nem incluídos no repositório.
- **Testado.** Pelo menos um caso do harness em `fixtures/` e testes em `tests/`, todos passando sem rede.
- **Código legível.** Repositório público, uma licença, sem código ofuscado, sem binários, nada carregado em tempo de execução.

Uma versão publicada que quebra essas regras é revogada: o WingDrive a desativa e mostra o motivo.

## Publicar

Abra um pull request em [bernardopg/wingdrive-adapters](https://github.com/bernardopg/wingdrive-adapters) que adiciona `registry/<id>.json` com o seu repositório, tag e commit. O Wingbot verifica cada push e comenta o resultado. Uma pessoa mantenedora lê o código e publica, e o adaptador chega a todo WingDrive na próxima atualização do índice.

As diretrizes completas, com cada regra e a verificação que a aplica, estão em `docs/core/adapter-guidelines.mdx` no repositório do WingDrive.
