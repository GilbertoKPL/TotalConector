# TotalConector

Catálogo de servidores Minecraft Java e launcher para Windows, feitos em Rust. O serviço no Pelican publica o catálogo e o link do executável. No PC do jogador, o executável abre o catálogo no navegador e instala o pacote do servidor selecionado. O Prism Launcher inicia o jogo com conta Microsoft. Em servidores que aceitam conta offline, o Freesm Launcher inicia o jogo com um nickname local.

## Cadastrar o Totalcraft V1

O catálogo já aponta para a branch `main` do [TotalCraftV1Modpack](https://github.com/GilbertoKPL/TotalCraftV1Modpack), Minecraft `1.5.2` e o endereço temporário `painel.redetotalcraft.com:27705`. Para atualizar o modpack, faça commit e push dos arquivos na branch `main`. Quando o jogador clicar em **Jogar**, o launcher consulta o GitHub e baixa só os arquivos novos, alterados ou ausentes. Exclusões na branch retiram os arquivos correspondentes que o launcher instalou. A barra mostra os bytes baixados e a contagem de arquivos. O mesmo diretório da instância é reutilizado, preservando arquivos pessoais fora da lista gerenciada, como os mundos locais e as capturas de tela.

Mantenha `bin/modpack.jar` e as pastas de jogo do Technic, como `mods`, `coremods`, `config`, `lib` e `texturepacks`, no repositório público. O TotalConector monta o perfil pelo JAR. O Prism e o Freesm usam instâncias separadas. Alterações no repositório do modpack entram em vigor no próximo clique em **Jogar**. O rebuild do Pelican é para alterações no projeto TotalConector ou em seu catálogo.

O catálogo mostra os últimos commits da branch do modpack. A primeira linha da mensagem vira o título. O restante aparece como descrição. Se o commit tiver só um título, o catálogo compara com o commit anterior e resume as mudanças nos arquivos.

Para acrescentar servidores, inclua outros registros com IDs distintos em `config/servers.json`. A instalação por arquivos do GitHub usa `modpack.repository` no formato `usuario/repo`, `modpack.branch` e `minecraft_version`. O catálogo também aceita a configuração de ZIP do Prism com `modpack.version`, `modpack.url` e `modpack.sha256`.

### Aceitar conta offline no servidor Java

O Totalcraft V1 já tem `allow_offline: true` no catálogo. Para aceitar esse acesso, ajuste `online-mode=false` em `server.properties` do servidor **Minecraft Java** e reinicie esse servidor. O catálogo web apenas mostra a opção configurada. O servidor passa a aceitar contas identificadas pelo nickname, inclusive jogadores que abrem o jogo pelo Prism com conta Microsoft. [Propriedades do servidor Minecraft](https://minecraft.wiki/w/Server.properties#Java_Edition_2)

No primeiro acesso, baixe e abra o `TotalConector.exe` uma vez. Ele registra a integração para o usuário do Windows e abre o site hospedado. Informe seu **Nick** no site e clique em **Jogar**. Nas próximas sessões, abra o site diretamente. O navegador pode pedir confirmação para abrir o aplicativo. O site salva o nick e mostra o progresso enquanto o TotalConector prepara a conta offline, atualiza o modpack e abre o Minecraft. **Conta Microsoft** usa o Prism.

Na primeira execução offline, o TotalConector reutiliza um Freesm instalado ou baixa a versão portátil 2.3.2. Para o Minecraft 1.5.2, prepara o Java 8 Temurin, o cliente, as bibliotecas e os recursos oficiais que faltam. Os ZIPs do Freesm e do Java são verificados por SHA-256 e instalados em `%LOCALAPPDATA%\TotalConector\Freesm\.launcher`. Para usar uma instalação em pasta personalizada, informe o caminho completo de `freesmlauncher.exe` na variável `FREESM_LAUNCHER`. [Freesm Launcher 2.3.2](https://github.com/FreesmTeam/FreesmLauncher/releases/tag/2.3.2) · [Eclipse Temurin 8](https://github.com/adoptium/temurin8-binaries/releases/tag/jdk8u514-b01)

### API do launcher local

`POST /api/play/{id}` aceita um corpo JSON como `{"mode":"offline","nickname":"MeuNick","singleplayer":false}`. O launcher valida o nick e exige a origem local do catálogo. Uma solicitação aceita retorna `202` e continua se a página for recarregada. `GET /api/progress` retorna a etapa, os bytes e arquivos transferidos e o resultado do pedido de abertura. `singleplayer: true` abre a instância com mods pelo menu do jogo.

## Subir no Pelican

1. Envie o projeto, incluindo `Cargo.lock`, ao GitHub. No painel, importe `deploy/pelican/egg-totalconector.json`. O egg usa a mesma imagem Rust do CraftRust. [Importação de eggs no Pelican](https://pelican.dev/docs/panel/first-server/)
2. Crie o servidor web com esse egg e preencha `GIT_ADDRESS` com a URL HTTPS do projeto. Use `BRANCH=main` ou a branch real. Para um repositório privado, configure `ACCESS_TOKEN` de leitura e, se necessário, `USERNAME`.
3. Mantenha o comando de inicialização do egg e deixe o instalador rodar. Abra a porta principal da alocação HTTP do servidor. O processo usa `SERVER_PORT` automaticamente. Para publicar em um domínio HTTPS, encaminhe esse domínio à porta HTTP da alocação com o seu proxy reverso. O servidor de Minecraft continua usando o seu próprio endereço e egg Java.

O primeiro início compila com `cargo build --locked --release`. Com `AUTO_UPDATE=1`, cada início consulta a branch e compila quando o commit muda. A compilação roda em pasta temporária, e o binário anterior serve de fallback se o GitHub, a build ou a validação do novo catálogo falhar. `AUTO_UPDATE=0` reutiliza o executável disponível. O instalador do egg incorpora `deploy/pelican/start-totalconector.sh`. Se você customizar essa rotina, mantenha a versão incorporada ao JSON em sincronia.

## Publicar o executável Windows

- A versão padrão abre `http://panel.redetotalcraft.com:25572/` e consulta o catálogo do projeto pelo GitHub via HTTPS. Para mudar o domínio, configure `TOTALCONECTOR_CATALOG_URL` em **Settings → Secrets and variables → Actions → Variables** antes de compilar. Use a URL pública HTTPS com o caminho `/api/catalog`. O link **Jogar** deve ser aberto nesse mesmo domínio.
- Faça push da branch com o site atualizado e da tag `v0.3.0`. O GitHub Actions compila e publica `TotalConector.exe` no GitHub Releases. Reinicie o Pelican com `AUTO_UPDATE=1` para carregar a nova versão do site. O egg gera o link da release automaticamente. Se você hospedar o executável em outro endereço público, informe `LAUNCHER_DOWNLOAD_URL` no egg. [Links para assets de releases](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases)
- Para jogar com conta Microsoft, instale o Prism Launcher, abra `TotalConector.exe`, escolha o servidor e clique em **Jogar**. No primeiro acesso, entre com a conta Microsoft que possui Minecraft Java e siga a configuração de Java do Prism. A pasta de dados desse perfil fica em `%LOCALAPPDATA%\TotalConector\Prism`. Para uma instalação portátil do Prism, coloque o executável ao lado de `TotalConector.exe` ou indique o caminho completo na variável `PRISM_LAUNCHER`. [Opções do Prism](https://prismlauncher.org/wiki/getting-started/command-line-interface/) · [Como configurar o Java](https://prismlauncher.org/wiki/getting-started/installing-java/)

## Rodar localmente

```powershell
cargo build --locked --release
.\target\release\totalconector.exe --check
.\target\release\totalconector.exe --web
```

Em modo web, a porta padrão é `8080`. Abra `http://localhost:8080`. No Windows, execute `TotalConector.exe --local` para abrir o catálogo local. O modo local prefere `127.0.0.1:37781` para manter os mundos de navegador no mesmo endereço entre sessões. Se essa porta estiver ocupada, escolhe outra porta disponível. Para testar a integração web na máquina de desenvolvimento, configure `TOTALCONECTOR_CATALOG_URL=http://127.0.0.1:8080/api/catalog` no ambiente de teste e use o mesmo endereço de loopback no navegador.

## Single-player no navegador

No catálogo, clique em **Testar single-player no navegador** e em **Iniciar teste**. A página executa o cliente original do Minecraft Java 1.5.2 com CheerpJ, LWJGL e WebGL na máquina do jogador. O perfil inicial usa 854 × 480, gráficos rápidos, distância de renderização curta e áudio desativado. O contador mostra os FPS do jogo. Os mundos ficam no armazenamento deste navegador e deste endereço. Abra a página por HTTPS ou por um endereço de loopback local.

Para jogar com o pack completo, ative o executável Windows uma vez. No site, **Single-player com mods no PC** atualiza a instância do TotalCraft V1 e abre o menu do Minecraft. **Jogar** abre a mesma instância com o endereço do servidor.

O aplicativo inclui apenas o inicializador Java próprio em `web/singleplayer/boot.jar`. O navegador baixa o cliente original diretamente da Mojang. Para atualizar o inicializador após editar o Java, execute na raiz do projeto com um JDK moderno.

```powershell
New-Item -ItemType Directory -Force target/singleplayer-java
javac --release 8 -d target/singleplayer-java browser/BrowserGame.java
jar --create --file web/singleplayer/boot.jar -C target/singleplayer-java BrowserGame.class
```

O runtime usado no teste é a edição comunitária do CheerpJ. Consulte as condições de licenciamento para publicar esse modo. [Licenciamento do CheerpJ](https://cheerpj.com/docs/licensing)

## Capa do catálogo

O ImageGen integrado gerou a capa atual, `web/totalcraft-v1-futuro.jpg`, com este prompt.

> Use case: stylized-concept. Original ultra-wide 3:1 banner artwork without typography for a retro modded voxel game launcher. Panoramic humid jungle and green mountain basin seen from a dark rocky ledge, a stepped industrial settlement in the right half with copper machinery, layered modular structures, amber windows, an elevated rail and a slim launch gantry with cyan beacons. Blue hour sky, moody evergreen, deep petroleum blues, warm copper lights, quiet mist, small misty waterfalls. Art-directed cinematic 3D render, clean chunky geometric forms and subtle material detail, expansive depth. Keep the left half naturally dark, quiet and open for overlaid white HTML title. Bright focal point high right, readable at a short banner crop. No text, logos, letters, numbers, people, watermark, or user interface. Original assets only.

O ImageGen integrado gerou `web/totalcraft-v1.jpg` com o seguinte prompt.

> Use case: stylized-concept. Asset type: ultra-wide 3:1 game server catalogue banner, original art with no text. An original voxel-built frontier valley at twilight, with dark terraced spruce forests, rocky cubic peaks, and a small warm-lit outpost perched on the right across a turquoise river. Cinema-wide side-lit composition, quiet darker lower left where white HTML title will be overlaid, scenic cliffs in center and right, atmospheric depth, muted petroleum blue and pine green with warm amber windows and a soft lavender horizon. Sculpted block forms, rich but restrained material detail, high-end 3D environment render. No characters, text, labels, logos, watermarks, game textures, or UI. Edge-to-edge image.
