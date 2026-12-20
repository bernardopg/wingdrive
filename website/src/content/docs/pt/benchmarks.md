---
title: Testes de desempenho
description: Entenda as medições de indexação, busca e cópia de pastas e repita os testes no seu computador.
order: 5.5
group: Usando o WingDrive
---

Os testes de 20 de dezembro de 2026 usaram versões em desenvolvimento no Linux, com i7-1255U, 38,8 GiB de RAM e SSD NVMe. Cada resultado descreve uma carga específica. Os números não permitem prever o desempenho no celular ou em uma unidade de rede.

## Indexação e memória

Na [indexação profunda com duplicatas](/pt/blog/indexing-memory/), a memória residente após um minuto em repouso caiu de 1.308 para 207,7 MiB com mil arquivos. Para comparar com sua biblioteca, registre quantos arquivos têm o mesmo conteúdo, se você usa um vocabulário opcional e quanto tempo o daemon ficou em repouso. O pico de memória durante a indexação é outra medida.

O [relatório de indexação](https://github.com/bernardopg/wingdrive/blob/d54961c30/docs/ci/indexing-budget.md) inclui comandos para as varreduras superficial e profunda e o teste de precisão do filtro na main.

## Experimentos do PR #740

- [Busca por tag](/pt/blog/filtered-search/). Separe a primeira geração de vetores das buscas seguintes. Nas repetições, registre o tamanho da tag e compare os identificadores retornados com uma lista independente de resultados esperados.
- [Cópia de pastas](/pt/blog/resume-copy/). Meça a navegação durante a cópia. Após reiniciar, compare os caminhos relativos e os resumos dos arquivos. Confira se uma falha ao mover preserva os originais.
- [Indexação na bateria](/pt/blog/battery-indexing/). Registre o tempo de CPU e o tempo total. O teste simulou a descarga. Uma taxa menor de uso da CPU pode aumentar a espera.

## Como repetir um teste

Use a revisão indicada no [relatório dos experimentos](https://github.com/bernardopg/wingdrive/blob/eabee574d4bcd5465fc05a2c4ee5bb9ab9d9a68e/docs/ci/job-search-replay.md). Compile a CLI e o daemon em modo de depuração. Execute os scripts indicados com bibliotecas descartáveis e guarde a saída JSON. Anote os outros processos ativos. Para calcular o p95, ordene as amostras, multiplique a quantidade por 0,95 e arredonde a posição para cima.

Por exemplo, o p95 da listagem de uma pasta durante a indexação profunda foi de 219 ms com a máquina sobrecarregada e de 47 ms com carga menor. Só a segunda execução atingiu a meta de 150 ms para desktop. A versão também mudou entre as execuções. Não podemos atribuir a diferença apenas ao código.
