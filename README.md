# multidesk

[![CI](https://github.com/arthurjosebona/MultiDesk/actions/workflows/ci.yml/badge.svg)](https://github.com/arthurjosebona/MultiDesk/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/arthurjosebona/MultiDesk?include_prereleases)](https://github.com/arthurjosebona/MultiDesk/releases)
[![Licença: MIT](https://img.shields.io/badge/licen%C3%A7a-MIT-blue.svg)](LICENSE)

**Um teclado, um mouse e um headset para todos os seus computadores.**

O multidesk compartilha mouse e teclado entre computadores da mesma rede
local e encaminha áudio em tempo real nos dois sentidos. Leve o cursor até a
borda da tela do desktop e ele passa para o notebook; fale no microfone do
headset ligado ao desktop e sua voz chega ao Discord que está rodando no
notebook, enquanto o som do notebook toca no mesmo fone.

- 🖱️ **Mouse e teclado contínuos** entre telas, com layout configurável
  (esquerda, direita, acima, abaixo).
- 📋 **Área de transferência compartilhada**: texto e imagens copiados em um
  computador ficam disponíveis no outro.
- 🎧 **Áudio bidirecional** de baixa latência: microfone do principal → cliente
  e áudio do sistema do cliente → fone do principal.
- 🔢 **Pareamento por código de 6 dígitos**, como no AnyDesk: o host mostra o
  código, o outro computador o digita uma única vez. Sem chaves para copiar.
- 📡 **Sem configurar IP nem porta**: o cliente encontra o host sozinho na
  rede local e as portas são escolhidas automaticamente.
- 🔒 **Tráfego cifrado e autenticado** (SPAKE2 no pareamento, ChaCha20-Poly1305
  com chave de 256 bits por dispositivo).
- 🪟 **Interface gráfica** com telas de host e cliente, editor de posição dos
  monitores (arrastar e soltar) e visualizador de logs — além da CLI.
- 🌙 **Roda em segundo plano, sem janela**: configure uma vez pela interface;
  depois um duplo clique no `multidesk` (ou o início automático com o
  Windows) sobe o host ou o cliente lembrando tudo — papel, pareamento,
  monitores e áudio.
- 🦀 **Rust**, sem `unsafe`, multiplataforma (Windows e Linux/X11).

> Status: **v0.x — versão de teste**. A base funcional está pronta; veja as
> [limitações conhecidas](#limitações-conhecidas).

## Como funciona

```
        Computador principal (servidor)                Notebook (cliente)
  ┌───────────────────────────────────────┐      ┌───────────────────────────┐
  │ teclado/mouse ─► captura ─► roteador ─┼─TCP─►│ injeção de entrada        │
  │                                       │      │                           │
  │ microfone ────► captura ──────────────┼─UDP─►│ ─► cabo virtual (Discord) │
  │ fone      ◄──── reprodução ◄──────────┼◄─UDP─┤ ◄─ loopback do sistema    │
  └───────────────────────────────────────┘      └───────────────────────────┘
```

- **Busca (UDP 24802):** o cliente pergunta em broadcast quem é host na rede;
  o host responde com nome, identificador e a porta TCP em uso.
- **Controle (TCP, porta preferida 24800):** handshake com a chave do
  pareamento, depois mensagens cifradas com eventos de entrada e sinais de foco.
- **Áudio (UDP, porta automática):** PCM 16 bits, 48 kHz, estéreo, quadros de 5 ms (cada pacote cabe numa MTU),
  cifrados individualmente, com jitter buffer e latência alvo configurável.

## Instalação

### Downloads

Baixe na página de [Releases](https://github.com/arthurjosebona/MultiDesk/releases)
o formato que preferir:

| Sistema | Arquivo | Quando usar |
|---|---|---|
| Windows | `multidesk-<versão>-windows-x64-setup.exe` | Instalador tradicional: atalhos no Menu Iniciar, PATH e regra de firewall |
| Windows | `multidesk-<versão>-windows-x64.msi` | Instalação gerenciada (GPO, Intune, `msiexec /qn`) |
| Windows | `multidesk-<versão>-windows-x64-portable.zip` | Sem instalação; configuração fica na própria pasta (pendrive) |
| Debian / Ubuntu / Mint | `multidesk_<versão>-1_amd64.deb` | `sudo apt install ./multidesk_*.deb` |
| Fedora / RHEL / openSUSE | `multidesk-<versão>-1.x86_64.rpm` | `sudo dnf install ./multidesk-*.rpm` |
| Qualquer Linux | `multidesk-<versão>-x86_64.AppImage` | Arquivo único: `chmod +x` e execute |
| Qualquer Linux | `multidesk-<versão>-linux-x64.tar.gz` | Binário puro para instalar manualmente |

Confira a integridade com `SHA256SUMS.txt`. O executável do Windows não é
assinado digitalmente, então o SmartScreen pode exibir um aviso: clique em
"Mais informações" → "Executar assim mesmo".

Todos os pacotes trazem dois programas: **`multidesk-gui`**, a interface
gráfica (é o atalho "multidesk" do Menu Iniciar/menu de aplicativos), e
**`multidesk`**, a linha de comando. O AppImage abre a interface quando
executado sem argumentos e repassa à CLI quando há argumentos
(`./multidesk-*.AppImage server`).

**Modo portátil (Windows):** se existir `portable.txt` (ou `multidesk.toml`)
ao lado dos executáveis, a configuração é lida e gravada nessa pasta.

### Compilando a partir do código

#### Pré-requisitos

- [Rust](https://rustup.rs) 1.80 ou superior para a CLI; 1.95 ou superior para a
  interface gráfica (exigência do egui/eframe).
- **Windows:** Visual Studio Build Tools com a carga "Desenvolvimento para desktop com C++".
- **Linux (X11):**
  ```bash
  sudo apt install pkg-config libasound2-dev libx11-dev libxtst-dev libxi-dev \
    libxkbcommon-dev libgl1-mesa-dev
  ```

#### Build

```bash
git clone https://github.com/arthurjosebona/MultiDesk.git
cd MultiDesk
cargo build --release
```

Os binários ficam em `target/release/`: `multidesk-gui` (interface) e
`multidesk` (CLI), com `.exe` no Windows. Copie-os para os dois computadores ou
compile em cada um. Para compilar só a CLI: `cargo build --release -p multidesk-cli`.

## Uso rápido

### Pela interface gráfica

Abra o **multidesk** nos dois computadores. A janela abre em tamanho normal
(não em tela cheia) e o topo mostra sempre os IPs deste computador — clique
em um IP para copiá-lo.

1. **No computador principal**, aba **Host**: clique em **Iniciar host**. Um
   **código de 6 dígitos** aparece em destaque.
2. **No notebook**, aba **Cliente**: o host aparece sozinho na lista "Hosts na
   rede". Escolha-o, digite o código e clique em **Parear**. Pronto: o
   notebook conecta e, das próximas vezes, conecta sozinho ao abrir — mesmo
   que o IP do host mude.
3. **No principal**, aba **Monitores**: arraste o cartão do notebook para a
   borda da tela do host onde ele fica fisicamente (esquerda, direita, acima
   ou abaixo). A mudança vale na hora, sem reiniciar o host.
4. A aba **Configurações** tem o nome do computador e o início automático.
   Portas, busca automática, endereço fixo do host e latência do áudio ficam
   escondidos em **Avançado** — normalmente nada ali precisa mudar.
5. A aba **Logs** mostra conexões, foco e áudio em tempo real, com filtro por
   nível e texto, e permite copiar ou salvar as linhas.

As configurações são gravadas no mesmo `multidesk.toml` usado pela CLI.

### Rodar em segundo plano (sem a janela)

A interface só é necessária para **configurar**. Depois de parear e
posicionar os monitores:

1. Na aba **Host** (ou **Cliente**, no notebook), clique em **Rodar host em
   segundo plano e fechar**. A janela fecha e o multidesk continua rodando,
   sem janela e com pouco consumo de memória.
2. Das próximas vezes, basta **abrir o `multidesk` (terminal) com um duplo
   clique** — ou o atalho *multidesk - Iniciar em segundo plano* do menu
   Iniciar. Ele lê o papel lembrado (`role` no `multidesk.toml`), sobe o
   host ou o cliente escondido e a janelinha do terminal fecha sozinha.
3. Para nem precisar disso, marque **Iniciar em segundo plano ao entrar no
   Windows** (aba Configurações → Segundo plano) ou rode
   `multidesk autostart on`.

Para parar: `multidesk stop` (ou o atalho *multidesk - Parar segundo
plano*). `multidesk status` mostra se está rodando, e o log fica em
`multidesk.log`, ao lado do `multidesk.toml`.

Abrir a interface com o serviço rodando é seguro: ela mostra
"Segundo plano · host" no topo, e o que for salvo nela (monitores,
pareados, áudio, rede) é aplicado ao serviço automaticamente — layout e
pareamentos na hora, o resto com um reinício rápido do serviço. Iniciar o
host ou o cliente **na janela** para o serviço em segundo plano antes, para
não rodarem dois ao mesmo tempo (é assim que se pareia um computador novo:
o código aparece na aba Host).

### Pela linha de comando

#### 1. No computador principal (servidor)

```bash
multidesk server
```

Na primeira vez a configuração é criada sozinha. O terminal mostra o
**código de pareamento** (ex.: `509 195`). Declare em que borda o notebook
fica editando o arquivo (`multidesk config-path` mostra onde ele está):

```toml
[[server.neighbors]]
name = "notebook"
edge = "right"
```

#### 2. No computador secundário (cliente)

```bash
multidesk pair      # procura o host na rede e pede o código
multidesk client    # conecta neste terminal
```

`server` e `client` também gravam o papel deste computador; das próximas
vezes, `multidesk start` (ou só `multidesk`) roda em segundo plano.

Se a busca não encontrar o host (redes que bloqueiam broadcast), informe o IP:
`multidesk pair --server 192.168.0.10`.

Mova o cursor pela borda direita do desktop: ele aparece no notebook.
Volte pela borda oposta para retornar. **Scroll Lock** devolve o foco ao
principal a qualquer momento.

## Configurando o áudio para o Discord

O objetivo é: o Discord do notebook ouvir o microfone do headset (ligado ao
desktop) e o som do notebook tocar nesse mesmo headset.

1. **No notebook, instale um cabo de áudio virtual**, por exemplo o
   [VB-Audio Virtual Cable](https://vb-audio.com/Cable/) no Windows. No
   Linux, crie um sink nulo:
   `pactl load-module module-null-sink sink_name=multidesk`.
2. **Pronto do lado do multidesk**: no notebook, a aba **Cliente** já vem com
   "Som enviado ao host" = **Som do sistema** e "Microfone do host toca em" =
   **Automático: cabo virtual**. O microfone do desktop vai para o cabo — e
   não para os alto-falantes do notebook. Sem cabo instalado, ele não é
   reproduzido no notebook (a tela avisa).
3. **No Discord do notebook**, selecione `CABLE Output` como microfone.
   Apps que não deixam escolher o microfone (como o **WhatsApp**) usam o
   microfone padrão do Windows: defina `CABLE Output` como padrão em
   Som → Gravação. A aba Cliente avisa quando ele não é o padrão e tem um
   botão que abre essa tela. Os medidores da aba mostram se o microfone do
   host está chegando.
   Mantenha a saída do Discord no dispositivo padrão do notebook: o som do
   sistema é enviado ao fone do desktop.
4. **No desktop**, aba **Host**: "Microfone" é o microfone do headset e "Fone"
   onde se ouve o notebook (o padrão do sistema costuma bastar).

Host e cliente têm dispositivos próprios na configuração (`capture`/`playback`
para o host, `client_capture`/`client_playback` para o cliente), então o mesmo
computador pode alternar de papel sem reconfigurar o áudio. `"none"` desliga
uma direção.

Dica: o som do sistema enviado ao desktop também toca nos alto-falantes do
notebook. Se incomodar, abaixe o volume deles: em muitos drivers o loopback
continua capturando mesmo com volume baixo (o mudo pode silenciar a captura).

## Referência da CLI

| Comando                                        | Descrição                                    |
|------------------------------------------------|----------------------------------------------|
| `multidesk` (sem argumentos) ou `multidesk start` | Inicia em segundo plano, sem janela, o papel configurado |
| `multidesk stop`                               | Para o multidesk em segundo plano            |
| `multidesk status`                             | Mostra se está rodando, o papel e o log      |
| `multidesk autostart <on\|off\|status>`         | Início automático ao entrar no Windows/Linux |
| `multidesk run`                                | Roda o papel configurado neste terminal      |
| `multidesk server`                             | Roda o host neste terminal e mostra o código de pareamento |
| `multidesk pair [--server ip] [--code 123456]` | Pareia este computador com um host           |
| `multidesk client [--server ip]`               | Conecta ao host pareado neste terminal       |
| `multidesk hosts`                              | Lista os hosts encontrados na rede local     |
| `multidesk devices`                            | Lista dispositivos de áudio                  |
| `multidesk init --role <server\|client>`       | Gera configuração comentada (opcional)       |
| `multidesk config-path`                        | Mostra o caminho padrão da configuração      |

Opções globais: `-c, --config <arquivo>` (ou `MULTIDESK_CONFIG`), `-v`/`-vv`
para logs detalhados. `RUST_LOG` também é respeitada.

Um exemplo completo de configuração está em
[`config/multidesk.example.toml`](config/multidesk.example.toml).

## Área de transferência

Tudo o que for copiado (texto ou imagem) em um computador fica disponível
para colar no outro, nos dois sentidos. Imagens grandes são enviadas aos
poucos para não atrasar o mouse. Desligue em **Configurações** ou com
`[clipboard] enabled = false`. Arquivos copiados no Explorer ainda não são
compartilhados.

## Rede e firewall

Não há portas para configurar: o host prefere a TCP 24800 (ou a próxima livre)
e a anuncia pela busca automática (UDP 24802); o áudio usa portas UDP
automáticas. Os instaladores do Windows já liberam os programas no firewall;
em outros casos, permita o `multidesk`/`multidesk-gui` em redes privadas
quando o sistema perguntar. Para fixar portas, use **Configurações →
Avançado** (ou `[server].listen`, `[audio].port` e `[network]` no arquivo).

### Latência

O host e o cliente medem a ida e volta da rede a cada 2 s e mostram o valor
nas telas Host e Cliente; acima de 250 ms o log registra um aviso. Travadas
curtas com valores altos indicam Wi-Fi instável: prefira 5 GHz ou cabo em pelo
menos um dos computadores.

## Segurança

- O pareamento usa **SPAKE2**: o código de 6 dígitos nunca trafega na rede e
  quem o observar não consegue testá-lo offline. Código errado encerra a
  tentativa; após 3 erros o host gera outro código, e o código também muda
  a cada pareamento concluído.
- Ao parear, o host gera uma **chave aleatória de 256 bits só para aquele
  dispositivo** e a grava dos dois lados. Esquecer um computador revoga só a
  chave dele.
- Em cada conexão as partes trocam nonces e derivam chaves de sessão
  (HKDF-SHA256) separadas por direção e por canal.
- Todo o tráfego após o handshake é cifrado e autenticado com
  ChaCha20-Poly1305; quadros adulterados, reordenados ou repetidos são
  descartados.

Trate o arquivo de configuração como uma senha: ele guarda as chaves de
pareamento.

## Limitações conhecidas

- **Wayland** não é suportado ainda; use uma sessão X11 no Linux.
- **Servidor no Linux** só bloqueia a entrada local quando compilado com
  `--features linux-grab` (requer `libevdev-dev` e acesso a `/dev/input`).
- **Múltiplos monitores no servidor**: a detecção usa a tela principal; use
  `[server.screen]` para ajustar.
- **Loopback** nativo de áudio apenas no Windows; no Linux, aponte `capture`
  para a fonte "Monitor of ..." do PulseAudio/PipeWire.
- Áudio com **um cliente por vez**.

## Desenvolvimento

```bash
cargo run -p multidesk-gui          # interface gráfica
cargo run --bin multidesk -- server  # CLI
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

A arquitetura, as convenções e as invariantes do projeto estão descritas em
[`CLAUDE.md`](CLAUDE.md). O multidesk é desenvolvido de forma orientada pelo
Claude, com revisão humana.

## Licença

Distribuído sob a licença MIT. Veja [`LICENSE`](LICENSE).
