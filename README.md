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
- 🎧 **Áudio bidirecional** de baixa latência: microfone do principal → cliente
  e áudio do sistema do cliente → fone do principal.
- 🔒 **Tráfego cifrado e autenticado** (ChaCha20-Poly1305, chave de 256 bits).
- 🦀 **Rust**, sem `unsafe`, multiplataforma (Windows e Linux/X11).

> Status: **v0.1.0 — primeira versão de teste**. A base funcional está pronta; veja as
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

- **Controle (TCP 24800):** handshake com chave compartilhada, depois
  mensagens cifradas com eventos de entrada e sinais de foco.
- **Áudio (UDP 24801):** PCM 16 bits, 48 kHz, estéreo, quadros de 10 ms,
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

**Modo portátil (Windows):** se existir `portable.txt` (ou `multidesk.toml`)
ao lado do `multidesk.exe`, a configuração é lida e gravada nessa pasta.

### Compilando a partir do código

#### Pré-requisitos

- [Rust](https://rustup.rs) 1.80 ou superior.
- **Windows:** Visual Studio Build Tools com a carga "Desenvolvimento para desktop com C++".
- **Linux (X11):**
  ```bash
  sudo apt install pkg-config libasound2-dev libx11-dev libxtst-dev libxi-dev
  ```

#### Build

```bash
git clone https://github.com/arthurjosebona/MultiDesk.git
cd MultiDesk
cargo build --release
```

O binário fica em `target/release/multidesk` (`multidesk.exe` no Windows).
Copie-o para os dois computadores ou compile em cada um.

## Uso rápido

### 1. No computador principal (servidor)

```bash
multidesk init --role server --name desktop
```

O comando cria o arquivo de configuração e exibe a **chave compartilhada**.
Edite o arquivo (`multidesk config-path` mostra onde ele está) para declarar
em que borda o notebook fica:

```toml
[[server.neighbors]]
name = "notebook"
edge = "right"
```

### 2. No computador secundário (cliente)

```bash
multidesk init --role client --name notebook --secret <chave-do-servidor>
```

Ajuste `[client].server` com o IP do computador principal.

### 3. Inicie

```bash
# no principal
multidesk server

# no notebook
multidesk client
```

Mova o cursor pela borda direita do desktop: ele aparece no notebook.
Volte pela borda oposta para retornar. **Scroll Lock** devolve o foco ao
principal a qualquer momento.

## Configurando o áudio para o Discord

O objetivo é: o Discord do notebook ouvir o microfone do headset (ligado ao
desktop) e o som do notebook tocar nesse mesmo headset.

1. **No notebook, instale um cabo de áudio virtual**, por exemplo o
   VB-Audio Virtual Cable no Windows. No Linux, crie um sink nulo:
   `pactl load-module module-null-sink sink_name=multidesk`.
2. **Liste os dispositivos** com `multidesk devices` em cada computador.
3. **No notebook**, configure:
   ```toml
   [audio]
   capture = "loopback"        # som do notebook → fone do desktop
   playback = "CABLE Input"    # microfone do desktop → cabo virtual
   ```
4. **No Discord do notebook**, selecione `CABLE Output` como microfone.
   Mantenha a saída do Discord no dispositivo padrão do notebook; o
   loopback a enviará para o fone do desktop.
5. **No desktop**, `capture` é o microfone do headset e `playback` o fone
   (o padrão `"default"` costuma bastar).

Dica: se ouvir eco, desative a saída de som local do notebook (mute nos
alto-falantes não afeta o loopback em muitos drivers) ou use fones.

## Referência da CLI

| Comando                                        | Descrição                                    |
|------------------------------------------------|----------------------------------------------|
| `multidesk init --role <server\|client>`       | Gera configuração comentada                  |
| `multidesk server`                             | Inicia o servidor                            |
| `multidesk client [--server host:porta]`       | Inicia o cliente                             |
| `multidesk devices`                            | Lista dispositivos de áudio                  |
| `multidesk keygen`                             | Gera uma nova chave compartilhada            |
| `multidesk config-path`                        | Mostra o caminho padrão da configuração      |

Opções globais: `-c, --config <arquivo>` (ou `MULTIDESK_CONFIG`), `-v`/`-vv`
para logs detalhados. `RUST_LOG` também é respeitada.

Um exemplo completo de configuração está em
[`config/multidesk.example.toml`](config/multidesk.example.toml).

## Rede e firewall

Libere no computador principal:

- TCP **24800** (controle) — entrada.
- UDP **24801** (áudio) — entrada.

No cliente, a porta UDP é escolhida automaticamente; permita o executável
`multidesk` no firewall quando o sistema perguntar.

## Segurança

- Cada instalação usa uma chave aleatória de 256 bits gerada localmente.
- Em cada conexão as partes trocam nonces e derivam chaves de sessão
  (HKDF-SHA256) separadas por direção e por canal.
- Todo o tráfego após o handshake é cifrado e autenticado com
  ChaCha20-Poly1305; quadros adulterados, reordenados ou repetidos são
  descartados.
- Clientes só são aceitos se constarem em `[server.neighbors]`.

Trate o arquivo de configuração como uma senha: quem tiver a chave pode
controlar o teclado do cliente.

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
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

A arquitetura, as convenções e as invariantes do projeto estão descritas em
[`CLAUDE.md`](CLAUDE.md). O multidesk é desenvolvido de forma orientada pelo
Claude, com revisão humana.

## Licença

Distribuído sob a licença MIT. Veja [`LICENSE`](LICENSE).
