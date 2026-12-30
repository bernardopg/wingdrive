<p align="center">
  <img src=".github/logo.svg" alt="WingDrive" width="96" height="96" />
</p>

<h1 align="center">WingDrive</h1>

<p align="center">
  <strong>Todos os seus discos num gerenciador de arquivos rápido.</strong><br/>
  Local-first. Indexado. Seu.
</p>

<p align="center">
  <a href="https://github.com/bernardopg/wingdrive/releases/latest"><img src="https://img.shields.io/github/v/release/bernardopg/wingdrive?label=release&color=7c3aed" alt="Última release"/></a>
  <a href="https://github.com/bernardopg/wingdrive/actions/workflows/ci.yml"><img src="https://github.com/bernardopg/wingdrive/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"/></a>
  <a href="./COVERAGE.md"><img src="https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Fcoverage.json" alt="Cobertura"/></a>
  <a href="https://github.com/bernardopg/wingdrive/actions/workflows/codeql.yml"><img src="https://github.com/bernardopg/wingdrive/actions/workflows/codeql.yml/badge.svg?branch=main" alt="CodeQL"/></a>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/licen%C3%A7a-Apache--2.0-0f172a" alt="Apache-2.0"/></a>
</p>

<p align="center">
  <a href="https://aur.archlinux.org/packages/wingdrive-bin/"><img src="https://img.shields.io/aur/version/wingdrive-bin?logo=archlinux&logoColor=white&label=AUR&color=1793d1" alt="AUR"/></a>
  <img src="https://img.shields.io/badge/Linux-suportado-2ea44f?logo=linux&logoColor=white" alt="Linux: suportado"/>
  <img src="https://img.shields.io/badge/macOS-pr%C3%A9via-d97706?logo=apple&logoColor=white" alt="macOS: prévia"/>
  <img src="https://img.shields.io/badge/Windows-supported-2ea44f?logo=windows&logoColor=white" alt="Windows: supported"/>
  <img src="https://img.shields.io/badge/Android-supported-2ea44f?logo=android&logoColor=white" alt="Android: supported"/>
  <img src="https://img.shields.io/badge/iOS-preview-d97706?logo=apple&logoColor=white" alt="iOS: preview"/>
  <a href="https://github.com/sponsors/bernardopg"><img src="https://img.shields.io/badge/patrocinar-%E2%99%A5-db2777?logo=githubsponsors&logoColor=white" alt="Patrocinar"/></a>
</p>

<p align="center">
  <a href="#instalação">Instalação</a> ·
  <a href="#primeiros-passos">Primeiros passos</a> ·
  <a href="#destaques">Destaques</a> ·
  <a href="#documentação">Docs</a> ·
  <a href="#roadmap">Roadmap</a> ·
  <a href="#apoie-o-projeto">Apoie</a> ·
  <a href="./README.md">English</a>
</p>

<p align="center">
  <a href="https://wingdrive.org/pt/#film"><img src="website/public/video/wingdrive-loop.webp" alt="Arquivos passam entre um celular, um notebook, um servidor doméstico e um disco com o WingDrive" width="900"/></a><br/>
  <strong>Uma foto, todos os seus dispositivos.</strong><br/>
  <a href="website/public/video/wingdrive-hero.mp4">Ver o filme · 42 s</a> · <a href="website/public/video/wingdrive-wingdrop.mp4">Wingdrop</a> · <a href="website/public/video/wingdrive-themes.mp4">Temas</a> · <a href="website/public/video/wingdrive-vertical.mp4">Versão vertical</a> · <a href="media-kit/">Media kit</a>
</p>

O WingDrive reúne pastas locais, discos externos e volumes de nuvem em uma biblioteca. O índice guarda informações sobre os arquivos e mantém os originais no lugar. Você pode pesquisar e organizar arquivos locais sem uma conta do WingDrive.

## Novidades da versão 3.21.0

- **Acesso à biblioteca.** O pareamento por si só já não dá acesso. Escolha quais dispositivos podem consultar ou editar cada biblioteca.
- **Proteção dos arquivos.** Confira o que será copiado para outro disco. O WingDrive só conta a segunda cópia depois de verificá-la e atualizar o índice.
- **Troca de disco.** Compare o disco novo com o índice e confira as diferenças antes de aceitar a substituição.
- **Transferências.** Pause cópias na nuvem e retome de onde parou.

Se várias instâncias usam a mesma pasta de biblioteca, pare todas, atualize-as juntas e reinicie-as. Use a mesma versão do daemon, da CLI, do servidor e do aplicativo de desktop.

Ao atualizar da versão 3.20.0 ou anterior, [escolha quem gerencia cada biblioteca compartilhada](https://wingdrive.org/pt/docs/devices/#depois-de-atualizar-da-versão-320-ou-anterior). Antes de aceitar, confira se os códigos coincidem nos dois dispositivos. Mantenha o gerente disponível. Se você perder o único gerente, não poderá alterar as permissões. Dispositivos que ainda usam a versão antiga continuam dando acesso a todos os dispositivos pareados.

[Notas da versão](https://github.com/bernardopg/wingdrive/releases/tag/v3.21.0) · [Histórico](CHANGELOG.md)

> **Alpha.** Linux, Windows e Android são suportados. macOS e iPhone estão em prévia. Veja abaixo as condições de assinatura e instalação.

## Instalação

| Onde | Como |
|---|---|
| Arch Linux e derivados | `yay -S wingdrive-bin` (estável), ou `yay -S wingdrive-nightly` para todo release, inclusive alpha, beta e rc |
| Qualquer Linux (x86_64) | AppImage, `.deb` ou pacote Flatpak em [Releases](https://github.com/bernardopg/wingdrive/releases/latest) |
| Windows 10 e 11 (x64) | `.exe` ou `.msi` em [Releases](https://github.com/bernardopg/wingdrive/releases/latest). O SmartScreen pode avisar quando a versão sai sem assinatura Authenticode |
| macOS (Apple silicon ou Intel), prévia | `brew install --cask bernardopg/wingdrive/wingdrive` ou [DMG](https://github.com/bernardopg/wingdrive/releases/latest). A Apple ainda não notarizou o aplicativo. O Gatekeeper pode bloquear a abertura. |
| Android (ARM64) | APK em [Releases](https://github.com/bernardopg/wingdrive/releases/latest) |
| iPhone (iOS 18 ou mais novo), prévia | `.ipa` sem assinatura em [Releases](https://github.com/bernardopg/wingdrive/releases/latest), assinado no telefone pelo [SideStore](https://sidestore.io) ou AltStore com um Apple ID gratuito ([guia](https://wingdrive.org/pt/docs/installation/)) |
| Servidor sem interface | `docker run -d -p 8080:8080 -v wingdrive-data:/data ghcr.io/bernardopg/wingdrive/server`, ou o arquivo `wing-server` para Linux x86_64 em [Releases](https://github.com/bernardopg/wingdrive/releases/latest) |
| Linha de comando | `wing` vem em todo pacote desktop e no arquivo `wing-server`; no Windows há também `wing-<versão>-windows-x64.zip` com `wing.exe` e `wing-daemon.exe` |
| A partir do código | `just setup && just dev-desktop` ([guia](./docs/readme/installation.md)) |

Cada release traz um `SHA256SUMS` único para todos os arquivos: `sha256sum -c SHA256SUMS --ignore-missing`.

Depois de instalado, o WingDrive pode abrir pastas pelo `xdg-open` e pelo "Mostrar na pasta" de
outros apps, iniciar com a sessão e ficar na bandeja.

## Primeiros passos

1. **Adicione suas pastas.** Na Visão geral, clique em **Adicionar armazenamento** e depois em
   **Pasta local**. O WingDrive indexa a pasta onde ela está; nada é movido nem copiado.
2. **Navegue e busque.** Escolha a vista (grade, lista, colunas, mídia, tamanho), aperte
   <kbd>Espaço</kbd> para a Visualização rápida e <kbd>F3</kbd> para dois painéis.
   <kbd>Ctrl</kbd>+<kbd>Z</kbd> desfaz a última operação com arquivos.
3. **Conecte o resto.** **Configurações → Integrações** entra no Google Drive e no Google Fotos;
   **Parear** liga seus outros computadores.
4. **Traga seus apps.** **Fontes → +** abre a loja de adaptadores: instale o Obsidian ou o GitHub e
   as notas e repositórios aparecem na busca.

O [guia do usuário em wingdrive.org](https://wingdrive.org/pt/docs/) mostra cada passo com capturas de tela.

## Destaques

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/public/WingListView.webp" alt="Lista de um projeto com pastas expandidas e emblemas do Git"/>
      <p><strong>Trabalhe onde o código está.</strong> Emblemas do Git em arquivos e pastas, pastas
      que expandem na lista e um terminal embutido sob a vista (F4) que acompanha a navegação.</p>
    </td>
    <td width="50%" valign="top">
      <img src="docs/public/WingSearch.webp" alt="Busca com filtros de tipo, extensão, tamanho e data"/>
      <p><strong>Ache em segundos.</strong> A busca filtra por tipo, extensão, tamanho, data e
      arquivos ocultos, com contagens sobre o resultado inteiro.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/public/WingMediaView.webp" alt="Vista de mídia de uma pasta de fotos"/>
      <p><strong>Veja as pastas do seu jeito.</strong> Vistas em grade, lista, colunas, mídia e
      tamanho, seções por tipo ou data, e Visualização rápida para imagem, vídeo, áudio, PDF, texto e código.</p>
    </td>
    <td width="50%" valign="top">
      <img src="docs/public/WingContextMenu.webp" alt="Menu de contexto com opções de compactar"/>
      <p><strong>Tudo que um gerenciador de arquivos faz.</strong> Copiar para e Mover para,
      compactar e extrair, modelos, service menus do Dolphin, permissões, checksum SHA-256 e desfazer.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/public/WingIntegrations.webp" alt="Configurações, Integrações com contas Google e sincronização com a nuvem"/>
      <p><strong>Suas nuvens como pastas locais.</strong> Entre no Google Drive e no Google Fotos pelas
      Configurações, com várias contas. Copie, mova, edite nos seus apps e mantenha pastas
      sincronizadas nos dois sentidos.</p>
    </td>
    <td width="50%" valign="top">
      <img src="docs/public/WingOverview.webp" alt="Visão geral com armazenamento, aparelhos, locations e volumes"/>
      <p><strong>Todos os discos num relance.</strong> A Visão geral resume armazenamento, arquivos
      indexados, aparelhos, locations e volumes, e é onde você adiciona armazenamento, pareia
      aparelhos e configura o sync.</p>
    </td>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/public/WingAdapterStore.webp" alt="Detalhes do Obsidian na loja de adaptadores: os caminhos que ele lê, sem rede, e o acesso aplicado neste computador"/>
      <p><strong>Traga seus outros apps.</strong> A loja de adaptadores instala adaptadores para o
      Obsidian e o GitHub, mostrando antes os arquivos, servidores e segredos de que cada um precisa.
      No Linux eles rodam isolados num sandbox.</p>
    </td>
    <td width="50%" valign="top">
      <img src="docs/public/WingAdapterSource.webp" alt="Um cofre do Obsidian sincronizado: seis notas com caminhos e texto"/>
      <p><strong>Busque tudo junto com seus arquivos.</strong> Notas, repositórios, issues e pull
      requests viram fontes que você navega e busca; cada sincronização lê só o que mudou.</p>
    </td>
  </tr>
</table>

**E mais**

- Cada arquivo ganha uma identidade de conteúdo BLAKE3, então o mesmo arquivo em dois aparelhos é um só.
- Pareie seus aparelhos via Iroh/QUIC para sincronizar a biblioteca e enviar arquivos com o Wingdrop.
- Google Drive e Google Fotos com várias contas: navegar, copiar, editar em apps locais, sincronizar
  pastas e enviar fotos. OneDrive com um registro de app Microsoft seu. S3, Dropbox, Azure Blob e
  GCS como volumes via OpenDAL.
- Uma loja de adaptadores assinados e revisados (Obsidian, GitHub) que mostram as permissões antes
  de instalar, rodam isolados com o bubblewrap no Linux e avisam quando há versão nova. Escreva o
  seu em Python ou qualquer linguagem: [registro](https://github.com/bernardopg/wingdrive-adapters).
- CLI `wing` e `wing-server` para scripts e máquinas sem interface, no mesmo daemon.
- Inglês e português do Brasil, e temas como Catppuccin, Gruvbox, Dracula e Tokyo Night.

## Documentação

| Assunto | Comece por |
|---|---|
| Guia do usuário, com capturas | [wingdrive.org/pt/docs](https://wingdrive.org/pt/docs/): [Primeira execução](https://wingdrive.org/pt/docs/first-run/) · [Explorer](https://wingdrive.org/pt/docs/explorer/) · [Nuvem](https://wingdrive.org/pt/docs/cloud/) · [Adaptadores](https://wingdrive.org/pt/docs/adapters/) · [Dispositivos](https://wingdrive.org/pt/docs/devices/) |
| Adaptadores | [Guia do usuário](https://wingdrive.org/pt/docs/adapters/) · [Catálogo](https://wingdrive.org/pt/adapters/) · [Contrato dos adaptadores](./docs/core/adapters.mdx) · [Design da loja](./docs/design/adapter-store.md) · [Publicar um](https://github.com/bernardopg/wingdrive-adapters/blob/main/CONTRIBUTING.md) |
| Instalação e primeiro uso | [Instalação](./docs/readme/installation.md) · [Primeiros passos](./docs/overview/get-started.mdx) |
| Bibliotecas e locations | [Gerenciar bibliotecas](./docs/overview/manage-libraries.mdx) · [Adicionar locations](./docs/overview/add-index-locations.mdx) |
| Servidor e CLI | [Self-hosting](./docs/overview/self-hosting.mdx) · [Deploy no Linux](./docs/cli/linux-deployment.mdx) · [CLI](./docs/cli/overview.mdx) |
| Aparelhos e sync | [Pareamento](./docs/core/pairing.mdx) · [Sync da biblioteca](./docs/core/library-sync.mdx) · [Nuvem](./docs/core/cloud-integration.mdx) · [Integrações](./docs/core/integrations.mdx) |
| Como funciona | [Arquitetura](./docs/readme/architecture.md) · [Arquitetura do core](./docs/core/architecture.mdx) · [Indexação](./docs/core/indexing.mdx) |
| Extensões | [SDK de extensões](./docs/extensions/introduction.mdx) |
| Contribuir | [CONTRIBUTING](./CONTRIBUTING.md) · [AGENTS](./AGENTS.md) · [Ambiente de dev](./docs/core/development-environment.mdx) · [Testes](./docs/core/testing.mdx) |
| Projeto | [Changelog](./CHANGELOG.md) · [Cobertura](./COVERAGE.md) · [Roadmap](./.tasks/ROADMAP.md) · [Segurança](./SECURITY.md) · [Créditos](./CREDITS.md) |

A documentação técnica e o planejamento em `.tasks/` estão em inglês (sprints antigos ainda têm trechos em português).

## Como funciona

Um `wing-daemon` guarda todo o estado. O app desktop (Tauri 2 + React 19), a CLI `wing` e o
`wing-server` com a interface web são clientes leves que falam JSON-RPC com ele; o app mobile embute
o mesmo core em Rust. Stack: Rust, Tokio, SQLite (SeaORM), Iroh/QUIC, BLAKE3, OpenDAL.

Privacidade por padrão: indexação, miniaturas e busca rodam na sua máquina, o tráfego entre
aparelhos pareados é cifrado e as operações destrutivas têm proteção (a exclusão segura recusa
sistemas de arquivos copy-on-write, cópias não escrevem dentro da própria origem e montagens do
sistema nunca são ejetadas). Adaptadores são processos separados: no Linux cada um roda no
bubblewrap só com os caminhos que declara e sem rede se não declarar servidores, e nunca vê os
tokens do próprio WingDrive.

## Roadmap

| Milestone | O que traz |
|---|---|
| **M1** · feito | Um gerenciador de arquivos desktop confiável no Linux, a partir de um bundle de produção |
| **M2** · feito | Integração como gerenciador de arquivos padrão no Linux e Explorer com painel duplo (F3). Falta o acompanhamento de cobertura do desktop |
| **M3** · agora | Instalação, atualização, assinatura e testes nativos por plataforma |
| **M4** · feito | Recuperação verificada de arquivos, espelhamento e sincronização |
| **M5** · feito | Indexação com limites de recursos e busca incremental e semântica |
| **M6** · a seguir | Identificar cópias independentes e proteger o último exemplar antes de mover dados |
| **M7** · a seguir | Restaurar bibliotecas protegidas e limitar ou revogar o acesso de convidados |
| **M8** · depois | Validar provedores de armazenamento e a atualização das fontes importadas |
| **M9** · depois | Pré-visualizações, extensões com permissões limitadas e assistência local opcional |

O plano vivo, sprint a sprint, está em [`.tasks/`](./.tasks/ROADMAP.md).

## Apoie o projeto

O WingDrive é feito às claras por um único desenvolvedor. Se ele economiza seu tempo, considere
[patrocinar no GitHub](https://github.com/sponsors/bernardopg). Relatos de bug, ideias e pull
requests ajudam tanto quanto: [Issues](https://github.com/bernardopg/wingdrive/issues/new/choose) ·
[Discussions](https://github.com/bernardopg/wingdrive/discussions).

## Contato

- Site: [wingdrive.org](https://wingdrive.org/pt/)
- Discord: [servidor do WingDrive](https://discord.gg/n8uwvrYMCh)

**Bernardo Gomes**, autor e mantenedor

- E-mail: [bernardo.gomes@bebitterbebetter.com.br](mailto:bernardo.gomes@bebitterbebetter.com.br)
- Site pessoal: [bebitterbebetter.com.br](https://bebitterbebetter.com.br)
- Instagram: [@be.pgomes](https://instagram.com/be.pgomes)

Relate falhas de segurança em particular pelo
[GitHub Security Advisories](https://github.com/bernardopg/wingdrive/security/advisories/new)
([SECURITY.md](./SECURITY.md)), nunca em issues públicas.

## Política de assinatura de código (code signing policy)

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org): assinatura de código gratuita do SignPath.io, com
certificado da SignPath Foundation. Só são assinados os programas que o GitHub Actions compila a
partir deste repositório, e cada pedido de assinatura é aprovado à mão.

- Commit e revisão: [Bernardo Gomes](https://github.com/bernardopg). Pull requests de outras pessoas
  são revisados antes do merge.
- Aprovação: [Bernardo Gomes](https://github.com/bernardopg).
- Privacidade: este programa não transfere nenhuma informação para outros sistemas em rede, a não
  ser quando o usuário ou quem o instala ou opera pede isso. As verificações que ele pode fazer
  sozinho, e como desligar cada uma, estão na
  [política de privacidade](https://wingdrive.org/pt/privacy/).

A política completa está em [wingdrive.org/pt/code-signing](https://wingdrive.org/pt/code-signing/).

## Licença

[Apache-2.0](./LICENSE). O WingDrive nasceu do código do Spacedrive; essa origem e todos os avisos
de terceiros estão em [CREDITS.md](./CREDITS.md). Os ícones de tipos de arquivo em
`packages/assets/icons` continuam sob GPL-3.0-only.
